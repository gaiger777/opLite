//! 클러스터 정보, 노드 합류(조인 토큰, CSR 서명), 노드 제거.
//!
//! 새 노드는 조인 URL을 받아 이 노드의 `POST /cluster/join`을 부른다. 토큰을 지워 한 번만 쓰게 하고,
//! 노드의 CSR에 클러스터 CA로 서명하고, Node 리소스를 만들고, 노드를 learner로 더한다. 새 노드는
//! 받은 인증서로 노드 간 서버를 띄우고 로그를 따라잡은 뒤 스스로 투표 멤버 승격을 요청한다(모든 노드가
//! `voter-limit`를 알면 위트니스만 요청하고, 다른 노드는 리더의 `VoterKeeper`가 상한까지 올린다).

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;
use orbivisor_cluster::types::{LeaderRequest, NodeId, Rejection};
use orbivisor_cluster::{ClusterError, MULTI_LINK};
use orbivisor_peer::pki::bundle::TOKEN_PREFIX;
use orbivisor_peer::pki::{ClusterCa, fingerprint};
use orbivisor_types::ca::{LockedCaKey, SignedJoin, WrappedBundle};
use orbivisor_types::cluster::{ClusterInfo, ClusterSpec, JoinToken, JoinTokenSpec};
use orbivisor_types::host::{same_link, valid_host};
use orbivisor_types::node::{CLUSTER_RENAME, Fencing, Node, NodeSpec, NodeStatus};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::upgrade::ClusterUpgradeSpec;
use orbivisor_types::version;
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal, constant_time_eq, random_hex, sha256_hex};
use crate::error::{ApiError, Json};
use crate::resources::{check_name, lookup};
use crate::state::AppState;

/// 조인 토큰의 기본 유효 시간
pub const DEFAULT_JOIN_TTL: Duration = Duration::from_secs(3600);
/// 조인 토큰의 최대 유효 시간
const MAX_JOIN_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
const JOIN_TOKEN_PREFIX: &str = "oplj_";
const JOIN_SCHEME: &str = "opl-join://";
/// 감싼 노드 묶음(base64)의 최대 크기. 이름이 많은 노드도 들어간다.
const MAX_BUNDLE: usize = 64 * 1024;

/// `opl-join://<API 주소>?token=<토큰>&ca=<CA 지문>`. `orbivisorctl cluster join`에 그대로 넘긴다. 미리 서명한 토큰
/// (`oplk_` — 계획 171)이면 끝에 `&v=2`가 붙는다: 옛 판의 노드는 모르는 칸을 보고 그 자리에서 거절하므로, 서버가 몰라야
/// 하는 토큰의 비밀을 통째로 보내지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinUrl {
    /// 합류 요청을 받을 노드의 API 주소(`host:port`)
    pub address: String,
    pub token: String,
    /// 클러스터 CA 인증서의 지문(`sha256:<16진수>`). 새 노드는 이것으로 상대를 확인한다.
    pub ca_fingerprint: String,
}

impl fmt::Display for JoinUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{JOIN_SCHEME}{}?token={}&ca={}{}",
            self.address,
            self.token,
            self.ca_fingerprint,
            if self.signed() { "&v=2" } else { "" }
        )
    }
}

impl JoinUrl {
    /// 미리 서명한 토큰인지
    pub fn signed(&self) -> bool {
        self.token.starts_with(TOKEN_PREFIX)
    }
}

impl FromStr for JoinUrl {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || {
            // 토큰이 들어 있으므로 받은 글은 되풀이하지 않는다.
            format!("invalid join URL: expected {JOIN_SCHEME}<host:port>?token=...&ca=sha256:...")
        };
        let rest = s.trim().strip_prefix(JOIN_SCHEME).ok_or_else(bad)?;
        let (address, query) = rest.split_once('?').ok_or_else(bad)?;
        let (mut token, mut ca) = (None, None);
        for pair in query.split('&') {
            match pair.split_once('=') {
                Some(("token", v)) => token = Some(v.to_string()),
                Some(("ca", v)) => ca = Some(v.to_string()),
                Some(("v", "2")) => {}
                _ => return Err(bad()),
            }
        }
        if host_of(address).is_none() {
            return Err(bad());
        }
        Ok(JoinUrl {
            address: address.to_string(),
            token: token.ok_or_else(bad)?,
            ca_fingerprint: ca.filter(|c| c.starts_with("sha256:")).ok_or_else(bad)?,
        })
    }
}

/// `host:port`나 `[v6]:port`의 호스트. 포트가 숫자가 아니면 `None`이다.
pub fn host_of(address: &str) -> Option<&str> {
    let (host, port) = address.rsplit_once(':')?;
    port.parse::<u16>().ok()?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    (!host.is_empty()).then_some(host)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 클러스터 정보 리소스. 클러스터를 만들 때 하나 생긴다.
pub(crate) fn cluster_info(state: &AppState) -> Result<ClusterInfo, ApiError> {
    state
        .cluster
        .list::<ClusterSpec>()?
        .1
        .into_iter()
        .next()
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "cluster_not_initialized",
                "the cluster has not been initialized",
            )
        })
}

/// 노드들이 함께 쓰는 HMAC 재료([`ClusterSpec::shared_secret`]). 없으면 500 — 빈 비밀로 서명하지 않는다.
pub(crate) fn shared_secret(info: &ClusterInfo) -> Result<&[u8], ApiError> {
    info.spec
        .shared_secret()
        .ok_or_else(|| ApiError::internal("the cluster has no shared secret"))
}

/// 이 클러스터를 가리키는 값들: 굳힌 id와 지금 CA의 지문(교체 전에는 같다)
pub(crate) fn identities(info: &ClusterInfo) -> Result<Vec<String>, ApiError> {
    let mut ids =
        vec![orbivisor_peer::pki::cluster_identity(&info.spec).map_err(ApiError::internal)?];
    let ca = ca_fingerprint(info)?;
    if ids[0] != ca {
        ids.push(ca);
    }
    Ok(ids)
}

fn ca_fingerprint(info: &ClusterInfo) -> Result<String, ApiError> {
    fingerprint(&info.spec.ca_cert_pem).map_err(ApiError::internal)
}

/// 노드가 클러스터에 무엇으로 참여하는지
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    /// Raft 투표 멤버
    Voter,
    /// Raft learner(투표하지 않음, 대기·따라잡는 중)
    Learner,
    /// Raft 밖에서 투표 멤버 하나를 따르는 관찰 노드
    Observer,
}

/// 클러스터 멤버 한 노드
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct MemberView {
    pub id: Uuid,
    /// Node 리소스 이름. 아직 없으면(합류 중) 비어 있다.
    pub name: Option<String>,
    /// API 주소
    pub address: Option<String>,
    /// 노드 간 통신 주소(우선 링크)
    pub cluster_address: String,
    /// 노드 간 통신 링크 모두(앞이 우선, 첫 것이 `cluster_address`)
    pub cluster_addresses: Vec<String>,
    /// 투표 멤버인지(`role`이 `voter`)
    pub voter: bool,
    pub role: MemberRole,
    pub online: bool,
    /// 위트니스 노드인지(VM을 돌리지 않는 투표 멤버)
    pub witness: bool,
    /// 노드의 HA 펜싱. 펜싱이 꺼졌거나 Node가 아직 없으면 null이다.
    pub fencing: Option<Fencing>,
    /// 노드의 orbivisord 빌드 버전. 옛 버전 노드이거나 Node가 아직 없으면 null이다.
    pub version: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClusterView {
    pub name: String,
    /// 클러스터 CA 인증서의 지문. `orbivisorctl login --ca-fingerprint`에 쓴다.
    pub ca_fingerprint: String,
    /// OVN 전용 CA 인증서의 지문(계획 79 리뷰 2). 모든 노드가 기능 `ovn-ca`를 알려 리더가 만들기 전에는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ovn_ca_fingerprint: Option<String>,
    pub leader: Option<Uuid>,
    /// 이 응답을 보낸 노드의 id. 볼륨 업로드처럼 받은 노드에서 처리하는 요청에 쓴다.
    pub node: Uuid,
    pub members: Vec<MemberView>,
    /// 복구 보류(계획 143-3): 상태 백업에서 되살린 클러스터다. 관리자가 확인(`POST /cluster/restore-confirm`)하기 전에는
    /// HA·자동 시작·배치·예약 작업이 돌지 않는다. 없으면 보류가 아니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub restore_hold: Option<orbivisor_types::cluster::RestoreHold>,
}

/// 클러스터 이름, CA 지문, 멤버(이 노드가 아는 Raft 멤버십과 관찰 노드)
#[utoipa::path(get, path = "/cluster", tag = "cluster",
    responses((status = 200, body = ClusterView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_cluster(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<ClusterView>, ApiError> {
    state.authorize(&principal, Action::Read, ClusterSpec::KIND)?;
    let info = cluster_info(&state)?;
    let members = state.cluster.members();
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let view = |id: NodeId, addr: &String, role: MemberRole| {
        let node = nodes.iter().find(|n| n.id == id.0);
        MemberView {
            id: id.0,
            name: node.map(|n| n.name.clone()),
            address: node.map(|n| n.spec.address.clone()),
            cluster_address: addr.clone(),
            cluster_addresses: members
                .links
                .get(&id)
                .cloned()
                .unwrap_or_else(|| vec![addr.clone()]),
            voter: role == MemberRole::Voter,
            role,
            online: node.is_some_and(|n| n.status.online),
            witness: node.is_some_and(|n| n.spec.witness),
            fencing: node.and_then(|n| n.status.ha).map(|ha| ha.fencing),
            version: node.and_then(|n| n.status.version.clone()),
        }
    };
    let mut list: Vec<MemberView> = members
        .voters
        .iter()
        .map(|(id, addr)| view(*id, addr, MemberRole::Voter))
        .collect();
    list.extend(
        members
            .learners
            .iter()
            .map(|(id, addr)| view(*id, addr, MemberRole::Learner)),
    );
    list.extend(
        members
            .observers
            .iter()
            .map(|(id, addr)| view(*id, addr, MemberRole::Observer)),
    );
    Ok(Json(ClusterView {
        name: info.shown_name().to_string(),
        ca_fingerprint: ca_fingerprint(&info)?,
        ovn_ca_fingerprint: match &info.spec.ovn_ca {
            Some(c) => Some(fingerprint(&c.cert_pem).map_err(ApiError::internal)?),
            None => None,
        },
        leader: members.leader.map(|id| id.0),
        node: state.node,
        members: list,
        restore_hold: info.spec.restore_hold.clone(),
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameClusterRequest {
    /// 새 이름(영문 소문자·숫자·`-`, 63자까지)
    pub name: String,
}

/// 화면·알림·다른 클러스터에 보이는 클러스터 이름을 바꾼다. `GET /cluster/features`의 이름(쿠버네티스 region)은 그대로다.
#[utoipa::path(put, path = "/cluster/name", tag = "cluster",
    request_body = RenameClusterRequest,
    responses((status = 204, description = "The cluster has the new name"),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn rename_cluster(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<RenameClusterRequest>,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, ClusterSpec::KIND)?;
    require_feature(&state.cluster, CLUSTER_RENAME)?;
    check_name(&req.name)?;
    let mut info = cluster_info(&state)?;
    let before = info.shown_name().to_string();
    if before == req.name {
        return Ok(StatusCode::NO_CONTENT);
    }
    info.spec.display_name = (req.name != info.name).then(|| req.name.clone());
    match state
        .cluster
        .update_spec(info.id, Some(info.revision), info.labels, &info.spec)
        .await
    {
        Ok(_) => {}
        Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
            return Err(ApiError::conflict(
                "cluster_changed",
                "the cluster information changed in the meantime; try again",
            ));
        }
        Err(e) => return Err(e.into()),
    }
    audit.detail(format!("renamed the cluster from {before} to {}", req.name));
    Ok(StatusCode::NO_CONTENT)
}

/// 앞단(로드 밸런서)이 부를 API 노드 하나
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ApiEndpoint {
    /// Node 리소스 이름
    pub name: String,
    /// API 주소(`host:port`)
    pub address: String,
    /// 장애 영역(노드 레이블 `zone`). 없으면 null이다.
    pub zone: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ApiEndpoints {
    /// 이름 순
    pub items: Vec<ApiEndpoint>,
}

/// `api` 역할 노드(기본: 위트니스가 아닌 노드)의 API 주소. 앞단은 이 노드들을 부르고
/// `GET /health`로 준비되지 않은 노드를 뺀다.
#[utoipa::path(get, path = "/cluster/api-endpoints", tag = "cluster",
    responses((status = 200, body = ApiEndpoints), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_api_endpoints(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<ApiEndpoints>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let mut items: Vec<ApiEndpoint> = state
        .cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| n.spec.is_api())
        .map(|n| ApiEndpoint {
            zone: n.labels.get("zone").cloned(),
            name: n.name,
            address: n.spec.address,
        })
        .collect();
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(ApiEndpoints { items }))
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct VersionInfo {
    /// 이 노드의 orbivisord 빌드 버전
    pub version: String,
}

/// 이 노드의 빌드 버전. 인증 없이 읽는다(로그인 화면과 orbivisorctl이 서버 버전을 본다).
#[utoipa::path(get, path = "/version", tag = "cluster", security(()),
    responses((status = 200, body = VersionInfo)))]
pub async fn get_version() -> Json<VersionInfo> {
    Json(VersionInfo {
        version: version::BUILD.to_string(),
    })
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ClusterFeatures {
    /// 클러스터를 만들 때의 이름(쿠버네티스 region). 이름을 바꿔도 그대로다 — 이미 만든 볼륨이 이 region에 묶여 있다.
    pub name: String,
    /// 이 응답을 보낸 노드의 orbivisord 빌드 버전
    pub version: String,
    /// 모든 노드(위트니스 포함)가 알리는 기능(이름 순). 여기 없는 기능의 끝점은 409 `cluster_upgrading`이다.
    pub features: Vec<String>,
}

/// 클러스터 이름·버전과 클러스터 전체가 쓸 수 있는 기능(계획 88-5). 로그인한 누구나 읽는다 — 루트 `cluster.read`가
/// 없는 범위 토큰(쿠버네티스 구성 요소)이 시작할 때 서버가 필요한 기능을 갖췄는지 본다. 멤버·주소는 내지 않는다.
#[utoipa::path(get, path = "/cluster/features", tag = "cluster",
    responses((status = 200, body = ClusterFeatures), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_cluster_features(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
) -> Result<Json<ClusterFeatures>, ApiError> {
    let info = cluster_info(&state)?;
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let features = shared_features(&state.cluster, &nodes)?;
    Ok(Json(ClusterFeatures {
        name: info.name,
        version: version::BUILD.to_string(),
        features,
    }))
}

/// 클러스터 CA 인증서(PEM). 인증 없이 읽는다. 받는 쪽은 반드시 지문을 확인해야 한다.
#[utoipa::path(get, path = "/cluster/ca", tag = "cluster", security(()),
    responses((status = 200, description = "CA certificate", content_type = "application/x-pem-file", body = String),
              (status = "5XX", body = crate::error::ErrorBody)))]
pub async fn get_ca(State(state): State<Arc<AppState>>) -> Result<impl IntoResponse, ApiError> {
    let info = cluster_info(&state)?;
    Ok((
        [(CONTENT_TYPE, "application/x-pem-file")],
        info.spec.ca_cert_pem,
    ))
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JoinTokenRequest {
    /// 유효 시간(초). 기본 1시간, 최대 7일
    #[serde(default)]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CreatedJoinToken {
    /// 새 노드에서 `orbivisorctl cluster join`에 넘길 URL. 다시 볼 수 없다.
    pub url: String,
    /// 만료 시각(유닉스 초)
    pub expires_at: u64,
}

/// 새 토큰과 그 조인 URL(이 노드의 API 주소). 토큰은 한 번만 쓸 수 있다.
pub async fn issue_join_token(
    state: &AppState,
    ttl: Duration,
) -> Result<CreatedJoinToken, ApiError> {
    let info = cluster_info(state)?;
    crate::ca_rotation::refuse_during_rotation(&info.spec)?;
    if info.spec.ca_key_pem.is_empty() {
        return Err(ApiError::conflict(
            "ca_locked",
            "the cluster CA key is locked; create the join token with `orbivisorctl cluster join-token --name <node> --address <address>` and the recovery code",
        ));
    }
    let me = state
        .cluster
        .get::<NodeSpec>(state.node)?
        .ok_or_else(|| ApiError::internal("this node has no Node resource"))?;
    let secret = random_hex(32);
    let expires_at = now_secs() + ttl.as_secs();
    let mut token: JoinToken = Resource::new(
        "",
        JoinTokenSpec {
            secret_hash: sha256_hex(&secret),
            expires_at,
            signed: None,
        },
    );
    token.name = token.id.to_string();
    state.cluster.create(&token).await?;
    let url = JoinUrl {
        address: me.spec.address,
        token: format!("{JOIN_TOKEN_PREFIX}{}_{secret}", token.id.simple()),
        ca_fingerprint: ca_fingerprint(&info)?,
    };
    Ok(CreatedJoinToken {
        url: url.to_string(),
        expires_at,
    })
}

#[utoipa::path(post, path = "/cluster/join-tokens", tag = "cluster",
    request_body = JoinTokenRequest,
    responses((status = 201, body = CreatedJoinToken), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_join_token(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<JoinTokenRequest>,
) -> Result<(StatusCode, Json<CreatedJoinToken>), ApiError> {
    state.authorize(&principal, Action::Write, JoinTokenSpec::KIND)?;
    let ttl = join_ttl(req.ttl_secs)?;
    Ok((
        StatusCode::CREATED,
        Json(issue_join_token(&state, ttl).await?),
    ))
}

/// CLI·브라우저가 CA 키를 풀어 토큰을 만들 때 읽는 것(계획 171). 잠근 키는 복구 코드 없이 풀 수 없다.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CaLockView {
    /// 잠근 키가 묶인 클러스터 정보의 id
    pub cluster: Uuid,
    pub name: String,
    pub ca_pem: String,
    /// 없으면 아직 잠그지 않은 클러스터다(옛 토큰을 쓴다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub locked: Option<LockedCaKey>,
    /// 새 노드의 묶음에 넣을 클러스터 태그
    pub tag: String,
    /// API 인증서에 더할 이름(설정 `api_names`)
    pub api_names: Vec<String>,
    /// 조인 URL에 넣을 이 노드의 API 주소
    pub address: String,
}

/// 잠근 CA 키와 새 노드의 인증서를 만드는 데 필요한 값(admin)
#[utoipa::path(get, path = "/cluster/ca/lock", tag = "cluster",
    responses((status = 200, body = CaLockView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_ca_lock(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<CaLockView>, ApiError> {
    state.authorize(&principal, Action::Write, JoinTokenSpec::KIND)?;
    let info = cluster_info(&state)?;
    let me = state
        .cluster
        .get::<NodeSpec>(state.node)?
        .ok_or_else(|| ApiError::internal("this node has no Node resource"))?;
    Ok(Json(CaLockView {
        cluster: info.id,
        tag: orbivisor_peer::pki::cluster_tag(&info.spec).map_err(ApiError::internal)?,
        name: info.name,
        ca_pem: info.spec.ca_cert_pem,
        locked: info.spec.ca_key_locked,
        api_names: crate::settings::current(&state.cluster)?.spec.api_names,
        address: me.spec.address,
    }))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JoinNodeIdQuery {
    /// 새 노드의 이름
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct JoinNodeId {
    pub node: Uuid,
}

/// 토큰을 만들 노드의 id: 합류하다 멈춘 같은 이름의 오프라인 노드면 그 노드의 것, 아니면 새 id. 그 이름의 노드가 이미
/// 구성원이면 409 `name_taken`.
#[utoipa::path(get, path = "/cluster/join-tokens/node-id", tag = "cluster",
    params(JoinNodeIdQuery),
    responses((status = 200, body = JoinNodeId), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn join_node_id(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<JoinNodeIdQuery>,
) -> Result<Json<JoinNodeId>, ApiError> {
    state.authorize(&principal, Action::Write, JoinTokenSpec::KIND)?;
    check_name(&q.name)?;
    let node = match state.cluster.get_by_name::<NodeSpec>(&q.name)? {
        Some(n) => {
            check_rejoin(&state, n.id, &q.name)?;
            n.id
        }
        None => Uuid::now_v7(),
    };
    Ok(Json(JoinNodeId { node }))
}

/// 이름 `name`의 노드가 이미 있을 때 그 id로 다시 합류할 수 있는지: 투표 멤버가 아니고 오프라인이어야 한다.
fn check_rejoin(state: &AppState, node: Uuid, name: &str) -> Result<(), ApiError> {
    let known = state.cluster.get_by_name::<NodeSpec>(name)?;
    let free = known.is_none_or(|n| n.id == node && !n.status.online)
        && !state.cluster.members().voters.contains_key(&NodeId(node));
    if free {
        return Ok(());
    }
    Err(ApiError::conflict(
        "name_taken",
        format!("node name {name:?} is already taken by a cluster member"),
    ))
}

/// 미리 서명한 합류 토큰(계획 171 §4). 서버는 비밀도 새 노드의 키도 받지 않는다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SignedTokenRequest {
    /// 토큰의 id(묶음이 여기에 묶여 있어 만드는 쪽이 정한다)
    pub token: Uuid,
    /// 확인 값의 SHA-256(16진수)
    pub check_hash: String,
    pub join: SignedJoin,
    /// 유효 시간(초). 기본 1시간, 최대 7일
    #[serde(default)]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SignedTokenCreated {
    /// 만료 시각(유닉스 초)
    pub expires_at: u64,
}

fn join_ttl(secs: Option<u64>) -> Result<Duration, ApiError> {
    let ttl = secs.map_or(DEFAULT_JOIN_TTL, Duration::from_secs);
    if ttl.is_zero() || ttl > MAX_JOIN_TTL {
        return Err(ApiError::bad_request(
            "ttl_secs must be between 1 and 604800",
        ));
    }
    Ok(ttl)
}

/// CA 키를 잠근 클러스터의 합류 토큰을 올린다. 잠그지 않은 클러스터면 409 `ca_not_locked`.
#[utoipa::path(post, path = "/cluster/join-tokens/signed", tag = "cluster",
    request_body = SignedTokenRequest,
    responses((status = 201, body = SignedTokenCreated), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_signed_token(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: crate::audit::AuditNote,
    Json(req): Json<SignedTokenRequest>,
) -> Result<(StatusCode, Json<SignedTokenCreated>), ApiError> {
    state.authorize(&principal, Action::Write, JoinTokenSpec::KIND)?;
    let ttl = join_ttl(req.ttl_secs)?;
    // 잠근 클러스터의 노드는 모두 이것을 안다(기능 `ca-lock`). 다시 보면 합류하다 멈춘 노드의 토큰을 만들지 못한다.
    let spec = cluster_info(&state)?.spec;
    crate::ca_rotation::refuse_during_rotation(&spec)?;
    if spec.ca_key_locked.is_none() {
        return Err(ApiError::conflict(
            "ca_not_locked",
            "the cluster CA key is not locked; use an ordinary join token",
        ));
    }
    let join = &req.join;
    check_name(&join.name)?;
    let hosts_ok = !join.cluster_addresses.is_empty()
        && std::iter::once(&join.address)
            .chain(&join.cluster_addresses)
            .all(|a| host_of(a).is_some_and(valid_host));
    if !hosts_ok || join.node.is_nil() || req.token.is_nil() {
        return Err(ApiError::bad_request(
            "node and token must be ids, and address and cluster_addresses must be host:port with an IP address or a host name",
        ));
    }
    if req.check_hash.len() != 64 || !req.check_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::bad_request(
            "check_hash must be 64 hexadecimal digits",
        ));
    }
    if join.bundle.sealed.len() > MAX_BUNDLE {
        return Err(ApiError::bad_request("the node bundle is too large"));
    }
    check_rejoin(&state, join.node, &join.name)?;
    let expires_at = now_secs() + ttl.as_secs();
    let mut token: JoinToken = Resource::new(
        req.token.to_string(),
        JoinTokenSpec {
            secret_hash: req.check_hash.to_ascii_lowercase(),
            expires_at,
            signed: Some(req.join),
        },
    );
    token.id = req.token;
    state.cluster.create(&token).await?;
    if let Some(join) = &token.spec.signed {
        audit.detail(format!(
            "signed join token for node {} ({}) at {}",
            join.name, join.node, join.address
        ));
    }
    Ok((StatusCode::CREATED, Json(SignedTokenCreated { expires_at })))
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JoinRequest {
    /// 조인 URL의 토큰. 미리 서명한 토큰이면 비밀 대신 확인 값을 넣은 `oplk_<id>_<확인 값>`이다.
    pub token: String,
    /// 새 노드의 id(Raft 노드 id, Node 리소스 id). 미리 서명한 토큰이면 토큰이 정하므로 보지 않는다.
    pub node: Uuid,
    /// 새 노드의 이름
    pub name: String,
    /// 새 노드의 API 주소(`host:port`)
    pub address: String,
    /// 새 노드의 노드 간 통신 주소(`host:port`, 첫 링크)
    pub cluster_address: String,
    /// 새 노드의 모든 노드 간 통신 링크(`host:port`, 앞이 우선, 첫 것이 `cluster_address`). 링크가 둘 이상일
    /// 때만 보낸다(옛 노드는 이 필드를 모른다).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cluster_addresses: Vec<String>,
    /// 새 노드가 만든 키의 CSR(PEM). 미리 서명한 토큰이면 비운다.
    pub csr_pem: String,
    /// 새 노드가 위트니스(투표만 하고 VM을 돌리지 않는 노드)인지
    #[serde(default)]
    pub witness: bool,
    /// 새 노드의 orbivisord 빌드 버전. 옛 버전 노드는 보내지 않는다.
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct JoinResponse {
    pub cluster: String,
    pub ca_pem: String,
    /// 새 노드의 인증서(PEM). 미리 서명한 토큰이면 비고 `bundle`에 들어 있다.
    pub cert_pem: String,
    /// 토큰의 비밀로 감싼 노드 묶음(미리 서명한 토큰만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub bundle: Option<WrappedBundle>,
    /// 투표 멤버의 노드 간 통신 주소(이 노드가 투표 멤버면 이 노드, 아니면 리더나 다른 투표 멤버). 새 노드는
    /// 여기로 승격을 요청한다.
    pub via: String,
    /// 지금 Raft 멤버(투표 멤버와 learner — 합류 도중 승격되어 리더가 될 수 있다)의 id. 새 노드는 멤버십을 받기 전까지
    /// 이 노드들의 노드 간 호출만 받는다(옛 노드는 보내지 않는다 — 그때는 클러스터 CA가 서명한 인증서면 받는다).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Uuid>,
}

/// 합류하는 노드가 클러스터의 가장 낮은 노드 버전(위트니스 포함, 버전을 적은 노드만, 합류하는 노드
/// 자신의 옛 기록은 빼고)보다 낮으면 거절한다. 버전을 보내지 않는 옛 노드도 버전을 적은 노드가
/// 있으면 거절한다. 새 노드가 옛 노드가 모르는 상태를 쓰지 않게 한다.
fn check_version(state: &AppState, joining: Uuid, version: Option<&str>) -> Result<(), ApiError> {
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let oldest = nodes
        .iter()
        .filter(|n| n.id != joining)
        .filter_map(|n| n.status.version.as_deref())
        .min_by(|a, b| version::compare(a, b));
    let Some(oldest) = oldest else {
        return Ok(());
    };
    let runs = match version {
        Some(version) if version::compare(version, oldest).is_lt() => version,
        Some(_) => return Ok(()),
        None => "an unknown version",
    };
    Err(ApiError::conflict(
        "version_too_old",
        format!("this node runs {runs}; the cluster runs {oldest} or newer; upgrade it first"),
    ))
}

/// 버전을 적지 않은 옛 노드(위트니스 포함)가 남아 있으면 새 종류의 상태를 쓰지 않고 409
/// `cluster_upgrading`으로 거절한다. 버전을 적지 않는 옛 opld는 새 종류의 상태를 풀지 못한다.
pub(crate) fn require_upgraded(cluster: &orbivisor_cluster::Cluster) -> Result<(), ApiError> {
    let mut old: Vec<String> = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| n.status.version.is_none())
        .map(|n| n.name)
        .collect();
    upgrading(&mut old)
}

/// 이 빌드보다 낮은 노드나 버전을 적지 않은 노드(위트니스 포함)가 남아 있으면 409
/// `cluster_upgrading`으로 거절한다. 설정의 새 필드(구독 등)를 기본값이 아닌 값으로 쓰기 전에 부른다.
/// 옛 노드는 모르는 필드가 든 설정을 풀지 못한다.
pub(crate) fn require_current(cluster: &orbivisor_cluster::Cluster) -> Result<(), ApiError> {
    let mut old: Vec<String> = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| {
            n.status
                .version
                .as_deref()
                .is_none_or(|v| version::compare(v, version::BUILD).is_lt())
        })
        .map(|n| n.name)
        .collect();
    upgrading(&mut old)
}

/// 기능 `feature`([`orbivisor_types::node::FEATURES`])를 적지 않은 노드(위트니스 포함)가 남아 있으면 409
/// `cluster_upgrading`으로 거절한다. 버전을 비교하지 않으므로 롤링 업그레이드 중(버전이 섞여도)
/// 모든 노드가 그 기능을 알면 통과한다.
pub(crate) fn require_feature(
    cluster: &orbivisor_cluster::Cluster,
    feature: &str,
) -> Result<(), ApiError> {
    lacking_feature(feature, &missing_feature(cluster, feature)?)
}

/// `old`(기능 `feature`를 적지 않은 노드 이름)가 있으면 409 `cluster_upgrading`
fn lacking_feature(feature: &str, old: &[String]) -> Result<(), ApiError> {
    if old.is_empty() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "cluster_upgrading",
        format!(
            "some nodes do not support {} yet ({}); upgrade them first",
            feature.replace('-', " "),
            old.join(", ")
        ),
    ))
}

/// 도는 롤백(계획 179)이 내려갈 판이 아는 기능. 끝날 때까지 이 밖의 기능은 아무 노드도 모르는 것으로 본다: 앞 판이 읽지 못할 기록이
/// 새로 생기지 않게 한다.
fn rollback_features(
    cluster: &orbivisor_cluster::Cluster,
) -> Result<Option<Vec<String>>, ClusterError> {
    Ok(cluster
        .list::<ClusterUpgradeSpec>()?
        .1
        .into_iter()
        .filter(|u| !u.status.state.is_finished())
        .find_map(|u| u.spec.rollback)
        .map(|r| r.features))
}

/// 모든 노드(`nodes`)가 알리고 도는 롤백이 막지 않는 기능(이름 순)
pub(crate) fn shared_features(
    cluster: &orbivisor_cluster::Cluster,
    nodes: &[Node],
) -> Result<Vec<String>, ClusterError> {
    let limit = rollback_features(cluster)?;
    let mut features: Vec<String> = nodes
        .first()
        .map(|n| n.status.features.clone())
        .unwrap_or_default();
    features.retain(|f| {
        nodes.iter().all(|n| n.status.features.contains(f))
            && limit.as_ref().is_none_or(|l| l.contains(f))
    });
    features.sort();
    features.dedup();
    Ok(features)
}

/// 기능 `feature`를 적지 않은 노드(위트니스 포함)의 이름(이름 순). 도는 롤백이 막는 기능이면 모든 노드다.
/// [`require_feature`]와 같은 판단을 Task처럼 API 오류가 아닌 곳에서 쓴다.
pub fn missing_feature(
    cluster: &orbivisor_cluster::Cluster,
    feature: &str,
) -> Result<Vec<String>, ClusterError> {
    let refused = rollback_features(cluster)?.is_some_and(|l| !l.iter().any(|f| f == feature));
    let mut old: Vec<String> = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| refused || !n.status.features.iter().any(|f| f == feature))
        .map(|n| n.name)
        .collect();
    old.sort();
    Ok(old)
}

/// 옛 노드 이름들(이름 순)로 `cluster_upgrading`을 만든다. 없으면 통과.
fn upgrading(old: &mut [String]) -> Result<(), ApiError> {
    if old.is_empty() {
        return Ok(());
    }
    old.sort();
    Err(ApiError::conflict(
        "cluster_upgrading",
        format!(
            "some nodes run an older Orbivisor ({}); finish the upgrade on every node first",
            old.join(", ")
        ),
    ))
}

fn invalid_token() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_token",
        "invalid or expired join token",
    )
}

/// 합류하는 노드의 이름·역할·주소가 토큰에 적힌 것과 같은지. 다르면 409 — 토큰은 쓰지 않으므로 고쳐서 다시 할 수 있다.
fn check_signed(join: &SignedJoin, req: &JoinRequest, links: &[String]) -> Result<(), ApiError> {
    if join.name != req.name || join.witness != req.witness {
        let role = |witness: bool| if witness { "witness" } else { "node" };
        return Err(ApiError::conflict(
            "join_token_mismatch",
            format!(
                "the join token is for {} {:?}, but this is {} {:?}",
                role(join.witness),
                join.name,
                role(req.witness),
                req.name
            ),
        ));
    }
    let same = same_link(&join.address, &req.address)
        && join.cluster_addresses.len() == links.len()
        && join
            .cluster_addresses
            .iter()
            .zip(links)
            .all(|(a, b)| same_link(a, b));
    if same {
        return Ok(());
    }
    let shown = |api: &str, links: &[String]| format!("{api} (cluster {})", links.join(", "));
    Err(ApiError::conflict(
        "join_address_mismatch",
        format!(
            "the join token was made for address {}, but this node is set up with {}; fix the node's configuration or create a token with these addresses",
            shown(&join.address, &join.cluster_addresses),
            shown(&req.address, links)
        ),
    ))
}

/// 새 노드의 합류 요청. 조인 토큰으로 인증한다(사용자 인증 없음).
#[utoipa::path(post, path = "/cluster/join", tag = "cluster", security(()),
    request_body = JoinRequest,
    responses((status = 200, body = JoinResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn join(
    State(state): State<Arc<AppState>>,
    audit: crate::audit::AuditNote,
    Json(mut req): Json<JoinRequest>,
) -> Result<Json<JoinResponse>, ApiError> {
    // 토큰부터 확인해, 토큰 없는 요청에는 클러스터에 대해 아무것도 알려 주지 않는다.
    let presigned = req.token.starts_with(TOKEN_PREFIX);
    let (id, secret) = req
        .token
        .strip_prefix(if presigned {
            TOKEN_PREFIX
        } else {
            JOIN_TOKEN_PREFIX
        })
        .and_then(|rest| rest.split_once('_'))
        .and_then(|(id, secret)| Some((Uuid::try_parse(id).ok()?, secret)))
        .ok_or_else(invalid_token)?;
    let token = state
        .cluster
        .get::<JoinTokenSpec>(id)?
        .ok_or_else(invalid_token)?;
    if !constant_time_eq(&sha256_hex(secret), &token.spec.secret_hash)
        || token.spec.expires_at <= now_secs()
        || token.spec.signed.is_some() != presigned
    {
        return Err(invalid_token());
    }
    if let Some(join) = &token.spec.signed {
        req.node = join.node;
    }

    check_version(&state, req.node, req.version.as_deref())?;
    check_name(&req.name)?;
    // 유예가 지난 라이선스 초과면 새 노드(위트니스 아님)를 받지 않는다(계획 119). 돌던 VM은 건드리지 않는다.
    crate::subscription::check_join(&state.cluster, req.node, req.witness)?;
    // 링크 목록: 보낸 것, 없으면(링크 하나, 옛 노드) `cluster_address` 하나
    let links = if req.cluster_addresses.is_empty() {
        vec![req.cluster_address.clone()]
    } else {
        req.cluster_addresses.clone()
    };
    let cluster_hosts: Option<Vec<&str>> = links
        .iter()
        .map(|link| host_of(link).filter(|h| valid_host(h)))
        .collect();
    let (Some(api_host), Some(cluster_hosts)) = (
        host_of(&req.address).filter(|h| valid_host(h)),
        cluster_hosts,
    ) else {
        return Err(ApiError::bad_request(
            "address, cluster_address and cluster_addresses must be host:port with an IP address or a host name",
        ));
    };
    if links[0] != req.cluster_address {
        return Err(ApiError::bad_request(
            "the first of cluster_addresses must be cluster_address",
        ));
    }
    if links
        .iter()
        .enumerate()
        .any(|(i, l)| links[..i].iter().any(|o| same_link(o, l)))
    {
        return Err(ApiError::bad_request(
            "cluster_addresses must not repeat an address",
        ));
    }
    if let Some(join) = &token.spec.signed {
        check_signed(join, &req, &links)?;
    }
    // 옛 노드는 여러 링크의 멤버십을 첫 링크 하나로 읽으므로 모든 노드가 링크를 알 때만 받는다. 다시 합류하는
    // 노드 자신의 옛 기록(등록 전이면 기능이 비어 있다)은 세지 않는다.
    if links.len() > 1 {
        let mut old = missing_feature(&state.cluster, MULTI_LINK)?;
        old.retain(|name| *name != req.name);
        lacking_feature(MULTI_LINK, &old)?;
    }
    if req.node.is_nil() {
        return Err(ApiError::bad_request("node id must not be nil"));
    }
    // learner이면 합류하다 멈춘 노드다. 같은 이름의 오프라인 노드만 새 토큰으로 다시 합류할 수 있다.
    // 그래야 토큰을 가진 쪽이 승격을 기다리는 살아 있는 노드의 id를 가로채지 못한다.
    let members = state.cluster.members();
    // 관찰 노드도 learner처럼 본다(같은 이름의 오프라인 노드만 다시 합류하고, 주소가 바뀌었으면 먼저 뺀다).
    let learner_addr = members
        .learners
        .get(&NodeId(req.node))
        .or_else(|| members.observers.get(&NodeId(req.node)))
        .cloned();
    // 그 learner·관찰 노드의 지금 링크 목록
    let learner_links = learner_addr.as_ref().map(|addr| {
        members
            .links
            .get(&NodeId(req.node))
            .cloned()
            .unwrap_or_else(|| vec![addr.clone()])
    });
    let rejoin_ok = || -> Result<bool, ApiError> {
        Ok(state
            .cluster
            .get::<NodeSpec>(req.node)?
            .is_some_and(|n| n.name == req.name && !n.status.online))
    };
    if members.voters.contains_key(&NodeId(req.node)) || (learner_addr.is_some() && !rejoin_ok()?) {
        return Err(ApiError::conflict(
            "already_member",
            format!("node {} is already a cluster member", req.node),
        ));
    }
    if let Some(other) = state.cluster.get_by_name::<NodeSpec>(&req.name)?
        && other.id != req.node
    {
        return Err(ApiError::conflict(
            "name_taken",
            format!("node name {:?} is already taken", req.name),
        ));
    }
    // 다른 노드(구성원·관찰 노드)의 링크는 받지 않는다(오타, 다시 쓴 IP): 그 노드에 갈 Raft RPC·리더 요청을 이
    // 노드가 받게 된다. 다른 노드가 원하는(Node 기록의, 링크 맞추기가 아직 멤버십에 넣지 않은) 링크도 본다.
    let (_, records) = state.cluster.list::<NodeSpec>()?;
    let wanted = records
        .into_iter()
        .map(|n| (NodeId(n.id), n.status.cluster_addresses));
    if let Some((other, link)) = members
        .links
        .clone()
        .into_iter()
        .chain(wanted)
        .filter(|(id, _)| *id != NodeId(req.node))
        .find_map(|(id, theirs)| {
            let link = links
                .iter()
                .find(|l| theirs.iter().any(|t| same_link(t, l)))?;
            Some((id, link))
        })
    {
        return Err(ApiError::bad_request(format!(
            "cluster link {link} is already a link of node {other}"
        )));
    }
    let info = cluster_info(&state)?;
    let via = via_voter(&state.cluster.members(), NodeId(state.node))
        .ok_or_else(|| ApiError::internal("this node knows no voter"))?;

    let cert_pem = if presigned {
        String::new()
    } else if info.spec.ca_key_pem.is_empty() {
        // 잠그기 전에 만든 옛 토큰
        return Err(ApiError::conflict(
            "ca_locked",
            "the cluster CA key is locked; ask for a new join token",
        ));
    } else {
        let mut hosts = vec![api_host];
        hosts.extend(cluster_hosts);
        let ca = ClusterCa {
            cert_pem: info.spec.ca_cert_pem.clone(),
            key_pem: info.spec.ca_key_pem.clone(),
        };
        ca.sign_node(
            &req.csr_pem,
            req.node,
            &orbivisor_peer::pki::node_names(&hosts),
        )
        .map_err(|e| ApiError::bad_request(format!("cannot sign the CSR: {e}")))?
    };

    // 토큰을 지운다. 동시에 같은 토큰을 쓴 요청은 하나만 성공한다.
    match state
        .cluster
        .delete::<JoinTokenSpec>(token.id, Some(token.revision))
        .await
    {
        Ok(_) => {}
        Err(ClusterError::Rejected(_)) => return Err(invalid_token()),
        Err(e) => return Err(e.into()),
    }

    // 앞서 합류하다 실패한 같은 노드면 Node 리소스를 다시 쓴다.
    // 온라인으로 기록해 첫 핑 전에 노드가 제거되지 않게 한다. 핑이 계속 실패하면 리더가 오프라인으로 바꾼다.
    // 버전은 보낸 값으로 적어, 등록 전에도 버전 검사가 이 노드를 센다.
    let spec = NodeSpec {
        folder: None,
        sdn: None,
        host_resources: None,
        address: req.address.clone(),
        maintenance: false,
        witness: req.witness,
        roles: None,
        gpu: None,
    };
    // 합류한 시각(계획 79 — 리더가 `node_joined` 경보를 이것으로 울린다). 라벨이라 옛 노드도 그대로 둔다.
    let joined_at = (
        orbivisor_types::alert::JOINED_AT_LABEL.to_string(),
        (now_secs() as i64 * 1000).to_string(),
    );
    audit.detail(format!(
        "node join {} ({}){}",
        req.name,
        req.node,
        if req.witness { " witness" } else { "" }
    ));
    match state.cluster.get::<NodeSpec>(req.node)? {
        Some(node) => {
            let mut labels = node.labels;
            labels.insert(joined_at.0, joined_at.1);
            state
                .cluster
                .update_spec(node.id, None, labels, &spec)
                .await?;
            // 링크는 이번 합류의 것으로 둔다. 옛 값이 남으면 리더의 링크 맞추기가 멤버십을 옛 링크로 되돌린다.
            let status = NodeStatus {
                online: true,
                version: req.version.clone(),
                cluster_addresses: links.clone(),
                ..node.status
            };
            state
                .cluster
                .update_status::<NodeSpec>(node.id, &status)
                .await?;
        }
        None => {
            let mut node: Resource<NodeSpec, NodeStatus> = Resource::new(req.name.clone(), spec);
            node.id = req.node;
            node.labels.insert(joined_at.0, joined_at.1);
            node.status.online = true;
            node.status.version = req.version.clone();
            state.cluster.create(&node).await?;
        }
    }
    // add_learner는 이미 있는 노드의 주소를 바꾸지 않으므로, 링크가 바뀐 learner는 먼저 뺀다.
    if learner_links.is_some_and(|old| old != links) {
        state
            .cluster
            .request(LeaderRequest::Remove {
                id: NodeId(req.node),
            })
            .await?;
    }
    state
        .cluster
        .request(LeaderRequest::AddLearner {
            id: NodeId(req.node),
            addr: req.cluster_address.clone(),
            // 링크 하나면 옛 형식 그대로 보낸다.
            addrs: if links.len() > 1 { links } else { Vec::new() },
        })
        .await?;
    tracing::info!(node = %req.name, id = %req.node, "node joined as learner");
    let members = state.cluster.members();
    let members = members
        .voters
        .keys()
        .chain(members.learners.keys())
        .filter(|id| id.0 != req.node)
        .map(|id| id.0)
        .collect();
    Ok(Json(JoinResponse {
        cluster: info.shown_name().to_string(),
        ca_pem: info.spec.ca_cert_pem,
        cert_pem,
        bundle: token.spec.signed.map(|join| join.bundle),
        via,
        members,
    }))
}

/// 새 노드가 승격을 요청할 투표 멤버의 주소: 이 노드가 투표 멤버면 이 노드, 아니면(learner·관찰 노드) 아는 리더,
/// 모르면 아무 투표 멤버
fn via_voter(members: &orbivisor_cluster::Members, me: NodeId) -> Option<String> {
    let leader = members.leader.and_then(|l| members.voters.get(&l));
    members
        .voters
        .get(&me)
        .or(leader)
        .or_else(|| members.voters.values().next())
        .cloned()
}

/// 노드를 뺐지만 손으로 할 일이 남았을 때의 `DELETE /nodes/{key}` 응답
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodeRemoved {
    pub warnings: Vec<String>,
}

/// 죽은 노드를 클러스터에서 뺀다. 살아 있는 노드는 그 노드에서 `orbivisorctl cluster leave`로 뺀다.
/// 그 노드에 배정된 VM은 그대로 남는다. VM들의 복제 대상(계획 55)에서는 그 노드를 뺀다. Ceph 데몬(mon·mgr·OSD)
/// 노드였으면 Orbivisor의 Ceph 기록에서도 빼고(Ceph는 바꾸지 않는다) 손으로 치울 명령을 경고로 돌려준다(200). OVN 중앙
/// 목록의 노드는 먼저 `sdn central remove`로 빼야 하고(409 `sdn_central_on_node`), 목록 밖의 OVN DB를 가졌던 노드는 지운
/// 뒤 살아 있는 중앙이 OVN Raft에서 내쫓는다(경고에 그 Task).
#[utoipa::path(delete, path = "/nodes/{key}", tag = "nodes",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 204, description = "Removed"),
        (status = 200, description = "Removed; something is left to do by hand", body = NodeRemoved),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_node(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<axum::response::Response, ApiError> {
    state.authorize(&principal, Action::Write, NodeSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    if node.id == state.node || node.status.online {
        return Err(ApiError::conflict(
            "node_online",
            format!(
                "node {:?} is online; run `orbivisorctl cluster leave` on it instead",
                node.name
            ),
        ));
    }
    // OVN 중앙은 먼저 중앙에서 빼야 한다(계획 65 §7.1). 목록 밖의 반쯤 합류한 멤버는 지운 뒤 다른 중앙이 내쫓는다.
    let stray = crate::sdn::check_node_removal(&state.cluster, &node)?;
    // Ceph 기록에서 먼저 뺀다(노드를 지운 뒤 실패하면 다시 부를 노드가 없다).
    let mut warnings = crate::ceph::forget_node(&state, &node).await?;
    state
        .cluster
        .request(LeaderRequest::Remove {
            id: NodeId(node.id),
        })
        .await?;
    match state.cluster.delete::<NodeSpec>(node.id, None).await {
        Ok(_) | Err(ClusterError::Rejected(_)) => {}
        Err(e) => return Err(e.into()),
    }
    // 노드의 전원 끄기 펜싱 설정(BMC 비밀번호)도 남기지 않는다.
    crate::node_fence::delete_with_node(&state, &node).await?;
    crate::node_hardware::delete_with_node(&state, &node).await?;
    crate::node_power::delete_with_node(&state, &node).await?;
    crate::host_trust::delete_with_node(&state, &node).await?;
    crate::ca_requests::delete_with_node(&state.cluster, node.id).await?;
    drop_replication_target(&state, node.id).await?;
    crate::settings::forget_overcommit_node(&state.cluster, node.id).await?;
    crate::sdn::forget_auto_node(&state.cluster, node.id).await;
    if let Some(departed) = stray {
        warnings.extend(crate::sdn::kick_departed(&state, departed).await);
    }
    // 옮기기 다리 노드였으면 그 옮기기를 멈춘다(계획 67 §13 — 다른 다리 노드로 이어 간다).
    warnings.extend(
        crate::tasks::network_migrate::drop_bridge_node(&state.cluster, node.id, &node.name).await,
    );
    warnings.extend(crate::usb::left_with_node(&state.cluster, &node)?);
    tracing::info!(node = %node.name, "node removed from the cluster");
    if warnings.is_empty() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok(Json(NodeRemoved { warnings }).into_response())
}

/// 지운 노드 `node`를 모든 VM의 복제 대상(`spec.replication`)과 복제 상태(`status.replication`)에서 뺀다. 남겨 두면
/// 없는 노드가 대상이라 그 VM의 수정이 모두 400이 된다. 읽은 revision을 확인한다.
async fn drop_replication_target(state: &AppState, node: Uuid) -> Result<(), ApiError> {
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    for vm in vms {
        if !vm.spec.replication.iter().any(|t| t.node == node)
            && !vm.status.replication.iter().any(|r| r.node == node)
        {
            continue;
        }
        loop {
            let Some(current) = state.cluster.get::<VmSpec>(vm.id)? else {
                break;
            };
            let mut spec = current.spec.clone();
            spec.replication.retain(|t| t.node != node);
            let written = if spec != current.spec {
                state
                    .cluster
                    .update_spec(vm.id, Some(current.revision), current.labels.clone(), &spec)
                    .await
            } else {
                let mut status = current.status.clone();
                status.replication.retain(|r| r.node != node);
                if status == current.status {
                    break;
                }
                state
                    .cluster
                    .update_status_checked::<VmSpec>(vm.id, current.revision, &status)
                    .await
            };
            match written {
                Ok(_) => {}
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
                Err(e) => return Err(e.into()),
            }
        }
        tracing::info!(vm = %vm.name, node = %node, "removed a deleted node from the replication targets");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_via_is_a_voter() {
        let id = |n: u64| NodeId::from(n);
        let addrs = |ids: &[u64]| -> std::collections::BTreeMap<NodeId, String> {
            ids.iter().map(|n| (id(*n), format!("node-{n}"))).collect()
        };
        let members = orbivisor_cluster::Members {
            leader: Some(id(2)),
            voters: addrs(&[1, 2, 3]),
            learners: addrs(&[4]),
            observers: addrs(&[5]),
            links: Default::default(),
        };
        assert_eq!(via_voter(&members, id(3)).as_deref(), Some("node-3"));
        assert_eq!(via_voter(&members, id(4)).as_deref(), Some("node-2"));
        assert_eq!(via_voter(&members, id(5)).as_deref(), Some("node-2"));
        let leaderless = orbivisor_cluster::Members {
            leader: None,
            ..members
        };
        assert_eq!(via_voter(&leaderless, id(5)).as_deref(), Some("node-1"));
        // 멤버십을 읽지 못한 관찰 노드(빈 멤버십, 리더만 앎)는 투표 멤버를 모른다 → 합류는 토큰을 쓰기 전에 거절된다.
        // 그래서 합류 응답의 `members`는 비지 않는다(빈 목록이면 새 노드가 누구든 받게 된다).
        let unreadable = orbivisor_cluster::Members {
            leader: Some(id(2)),
            voters: Default::default(),
            learners: Default::default(),
            observers: Default::default(),
            links: Default::default(),
        };
        assert_eq!(via_voter(&unreadable, id(5)), None);
    }

    #[test]
    fn join_url_round_trips() {
        let url = JoinUrl {
            address: "[::1]:8006".into(),
            token: "oplj_abc_def".into(),
            ca_fingerprint: "sha256:00ff".into(),
        };
        let s = url.to_string();
        assert_eq!(s, "opl-join://[::1]:8006?token=oplj_abc_def&ca=sha256:00ff");
        assert_eq!(s.parse::<JoinUrl>().unwrap(), url);
        for bad in [
            "https://h:1?token=a&ca=sha256:00",
            "opl-join://h?token=a&ca=sha256:00",
            "opl-join://h:1?token=a",
            "opl-join://h:1?token=a&ca=md5:00",
            "opl-join://h:1?token=a&ca=sha256:00&x=1",
        ] {
            assert!(bad.parse::<JoinUrl>().is_err(), "{bad}");
        }
    }

    /// 옛 노드가 보내는 합류 요청(`cluster_addresses` 없음)을 읽고, 링크가 하나면 그 필드 없이 쓴다(옛 API 노드는
    /// 모르는 필드를 거절한다).
    #[test]
    fn join_request_without_links_is_the_old_shape() {
        let node = Uuid::now_v7();
        let old = serde_json::json!({
            "token": "t", "node": node, "name": "n2", "address": "10.0.0.7:8006",
            "cluster_address": "10.0.0.7:8007", "csr_pem": "csr", "witness": false,
            "version": "1.0.0"
        });
        let req: JoinRequest = serde_json::from_value(old.clone()).unwrap();
        assert!(req.cluster_addresses.is_empty());
        assert_eq!(serde_json::to_value(&req).unwrap(), old);
        let two = JoinRequest {
            cluster_addresses: vec!["10.0.0.7:8007".into(), "10.1.0.7:8007".into()],
            ..req
        };
        let value = serde_json::to_value(&two).unwrap();
        assert_eq!(
            value["cluster_addresses"],
            serde_json::json!(["10.0.0.7:8007", "10.1.0.7:8007"])
        );
    }

    #[test]
    fn host_of_handles_v6_and_names() {
        assert_eq!(host_of("10.0.0.5:8006"), Some("10.0.0.5"));
        assert_eq!(host_of("[::1]:8006"), Some("::1"));
        assert_eq!(host_of("node1.lan:8007"), Some("node1.lan"));
        assert_eq!(host_of("node1.lan"), None);
        assert_eq!(host_of(":8006"), None);
        assert_eq!(host_of("h:port"), None);
        assert_eq!(host_of("[::1]:8006").filter(|h| valid_host(h)), Some("::1"));
    }
}
