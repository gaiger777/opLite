//! 원격 클러스터 `/api/v1/remotes`와 리더가 원격의 상태를 모으는 [`RemotePoller`](계획 90-2부터 fleet 수집 —
//! [`crate::fleet_collector`]). 원격은 누구나 읽고 admin만 바꾼다. 원격은 64개까지 등록한다(409 `remote_limit`). 저장한 API 토큰은 응답에 넣지 않고 토큰의 id(`token_id`)만 보인다. 원격은
//! watch로도 내보내지 않는다(토큰을 담고 있다).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::remote::{Remote, RemoteSpec, RemoteStatus, normalize_url, token_id};
use orbivisor_types::resource::{Resource, ResourceSpec};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{Action, Principal};
use crate::backups::now;
use crate::error::{ApiError, Json};
use crate::fleet_collector::{Prev, RemotePollerConfig};
use crate::remote_client::{RemoteClient, RemoteError, fetch_ca, fetch_next_ca};
use crate::resources::{List, check_name, if_match, lookup};
use crate::state::AppState;

/// 등록할 수 있는 원격 수(설계 §5.5 — 허브 캐시 예산)
pub(crate) const MAX_REMOTES: usize = 64;
/// 만들기·바꾸기 전에 원격을 확인하는 시간 제한(전체)
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);

/// 원격 만들기·바꾸기 본문. 바꾸기는 통째로 바꾸되, `token`을 빼면 저장된 토큰을 그대로 둔다
/// (`url`·`ca_fingerprint`가 모두 그대로일 때만 — 하나라도 바뀌면 400). 저장하기 전에 원격에 연결해
/// CA 지문과 토큰을 확인한다(30초 제한). 확인한 CA 인증서는 저장해 두고 연결할 때 다시 받지 않으며,
/// `url`이나 `ca_fingerprint`가 바뀔 때만 다시 받는다.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoteRequest {
    /// 만들 때 필요하다. 바꿀 때 주면 지금 이름과 같아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub name: Option<String>,
    /// `https://<호스트>[:포트]`
    pub url: String,
    /// 원격 클러스터 CA의 지문(`sha256:<16진수>` — 대문자·`:` 구분도 받는다)
    pub ca_fingerprint: String,
    /// 원격이 CA를 교체하는 동안의 새 CA 지문. 둘 다 믿는다. 바꿀 때 빼면 그대로 두고 빈 글이면 지운다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub next_ca_fingerprint: Option<String>,
    /// 원격 클러스터에서 만든 API 토큰. 만들 때 필요하다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub token: Option<String>,
}

// 토큰이 로그에 나가지 않게 가린다.
impl std::fmt::Debug for RemoteRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteRequest")
            .field("name", &self.name)
            .field("url", &self.url)
            .field("ca_fingerprint", &self.ca_fingerprint)
            .field("token", &"***")
            .finish()
    }
}

/// 응답의 원격. 토큰 대신 토큰의 id만 보인다(원격에서 어느 토큰인지 알아보게).
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct RemoteView {
    pub id: Uuid,
    pub name: String,
    pub revision: u64,
    pub url: String,
    pub ca_fingerprint: String,
    /// 원격이 CA를 교체하는 동안 함께 믿는 새 CA의 지문
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub next_ca_fingerprint: Option<String>,
    /// 원격 클러스터의 id. CA를 교체한 클러스터만 지문과 다르고, 같으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub cluster_identity: Option<String>,
    /// 저장한 API 토큰의 id
    #[schema(required = true)]
    pub token_id: Option<Uuid>,
    pub status: RemoteStatus,
}

impl From<Remote> for RemoteView {
    fn from(r: Remote) -> Self {
        Self {
            id: r.id,
            name: r.name,
            revision: r.revision,
            token_id: token_id(&r.spec.token),
            url: r.spec.url,
            ca_fingerprint: r.spec.ca_fingerprint,
            next_ca_fingerprint: r.spec.next_ca_fingerprint,
            cluster_identity: r.spec.cluster_identity,
            status: r.status,
        }
    }
}

pub(crate) fn remote_unreachable(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, "remote_unreachable", e.to_string())
}

/// 저장하기 전에 원격을 확인한다(전체 30초, 넘으면 502 `remote_unreachable`). `spec.ca_pem`이 비었으면
/// CA를 받아(실패 502 `remote_unreachable`) 지문을 비교하고(다르면 400 `remote_fingerprint_mismatch`),
/// 이 클러스터 자신이 아닌지 보고(400 `remote_is_local`), `spec.ca_pem`에 둔다. 그 CA로 토큰을 써
/// `GET /auth/whoami`를 읽는다(401이면 400 `remote_unauthorized`, 그 밖의 실패는 502).
async fn verify(
    state: &AppState,
    spec: &mut RemoteSpec,
    this: Option<Uuid>,
) -> Result<(), ApiError> {
    tokio::time::timeout(VERIFY_TIMEOUT, verify_now(state, spec, this))
        .await
        .unwrap_or_else(|_| Err(remote_unreachable("timed out checking the remote cluster")))
}

async fn verify_now(
    state: &AppState,
    spec: &mut RemoteSpec,
    this: Option<Uuid>,
) -> Result<(), ApiError> {
    if spec.ca_pem.is_empty() {
        let mut pem = fetch_ca(&spec.url).await.map_err(remote_unreachable)?;
        let actual = orbivisor_peer::pki::fingerprint(&pem).map_err(remote_unreachable)?;
        if !spec.pins().any(|p| *p == actual) {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "remote_fingerprint_mismatch",
                format!(
                    "the remote CA fingerprint is {actual}, not {}; if the remote replaced its CA, check \
                     the new fingerprint and register it",
                    spec.ca_fingerprint
                ),
            ));
        }
        // 원격이 CA를 교체하는 중이면 새 CA도 받아 둔다.
        if spec.next_ca_fingerprint.is_some()
            && let Ok(next) = fetch_next_ca(&spec.url).await
        {
            let next_fp = orbivisor_peer::pki::fingerprint(&next).map_err(remote_unreachable)?;
            if next_fp != actual && spec.pins().any(|p| *p == next_fp) {
                pem = format!("{}\n{next}", pem.trim_end());
            }
        }
        let local = crate::cluster::cluster_info(state)?;
        let local = orbivisor_peer::pki::fingerprint(&local.spec.ca_cert_pem)
            .map_err(ApiError::internal)?;
        if actual == local {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "remote_is_local",
                "the remote is this cluster",
            ));
        }
        spec.ca_pem = pem;
    }
    let client =
        RemoteClient::new(&spec.url, &spec.ca_pem, &spec.token).map_err(remote_unreachable)?;
    match client.get_json::<serde_json::Value>("/auth/whoami").await {
        Ok(me) => set_identity(state, spec, me["cluster_id"].as_str(), this),
        Err(RemoteError::Status(401, message)) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "remote_unauthorized",
            format!("the remote cluster rejected the token: {message}"),
        )),
        Err(e) => Err(remote_unreachable(e)),
    }
}

/// 원격이 알려 준 클러스터 id(`whoami`의 `cluster_id`)를 `spec.cluster_identity`에 둔다. 지문과 같거나 원격이 알려 주지 않으면
/// (옛 판) 비운다. id는 백업의 출처를 가르는 값이라, 이 클러스터나 이미 등록한 다른 원격의 것을 대는 원격은 거절한다.
fn set_identity(
    state: &AppState,
    spec: &mut RemoteSpec,
    told: Option<&str>,
    this: Option<Uuid>,
) -> Result<(), ApiError> {
    let told = match told {
        Some(id) => Some(
            orbivisor_types::remote::normalize_ca_fingerprint(&format!("sha256:{id}"))
                .ok_or_else(|| remote_unreachable("the remote sent a malformed cluster ID"))?,
        ),
        None => None,
    };
    spec.cluster_identity = told.filter(|id| *id != spec.ca_fingerprint);
    let Some(id) = &spec.cluster_identity else {
        return Ok(());
    };
    crate::cluster::require_feature(&state.cluster, orbivisor_types::node::CA_LOCK)?;
    if crate::cluster::identities(&crate::cluster::cluster_info(state)?)?.contains(id) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "remote_is_local",
            "the remote says it is this cluster",
        ));
    }
    let taken = state.cluster.list::<RemoteSpec>()?.1.into_iter().find(|r| {
        Some(r.id) != this
            && r.spec.ca_fingerprint != spec.ca_fingerprint
            && r.spec.identity() == id
    });
    if let Some(other) = taken {
        return Err(ApiError::conflict(
            "remote_identity_taken",
            format!(
                "the remote reports the cluster ID of remote {:?}; one of them is not what it says",
                other.name
            ),
        ));
    }
    Ok(())
}

/// 옛 노드는 `next_ca_fingerprint`를 모른다.
fn check_next_ca(state: &AppState, spec: &RemoteSpec) -> Result<(), ApiError> {
    match spec.next_ca_fingerprint {
        Some(_) => crate::cluster::require_feature(&state.cluster, orbivisor_types::node::CA_LOCK),
        None => Ok(()),
    }
}

/// 요청을 저장할 spec으로. `stored`는 바꿀 때의 지금 값이다(빠진 토큰을 채운다). 연결 대상(`url`·
/// `ca_fingerprint`)이 그대로면 확인한 CA도 그대로 두고, 아니면 비워 [`verify`]가 다시 받게 한다.
fn spec_of(req: &RemoteRequest, stored: Option<&RemoteSpec>) -> Result<RemoteSpec, ApiError> {
    let bad = |e: orbivisor_types::remote::RemoteSpecError| ApiError::bad_request(e.to_string());
    let url = normalize_url(&req.url).map_err(bad)?;
    let ca_fingerprint = orbivisor_types::remote::normalize_ca_fingerprint(&req.ca_fingerprint)
        .ok_or(orbivisor_types::remote::RemoteSpecError::Fingerprint)
        .map_err(bad)?;
    let next_ca_fingerprint = match req.next_ca_fingerprint.as_deref() {
        Some("") => None,
        Some(next) => Some(
            orbivisor_types::remote::normalize_ca_fingerprint(next)
                .ok_or(orbivisor_types::remote::RemoteSpecError::Fingerprint)
                .map_err(bad)?,
        ),
        None => stored
            .filter(|old| old.ca_fingerprint == ca_fingerprint)
            .and_then(|old| old.next_ca_fingerprint.clone()),
    };
    // 이미 믿던 CA만 남기는 것은(교체가 끝난 뒤 옛 지문을 지움) 연결 대상이 바뀐 것이 아니다.
    let known = |old: &RemoteSpec, fp: &String| old.pins().any(|p| p == fp);
    let trusted = stored.filter(|old| {
        old.url == url
            && known(old, &ca_fingerprint)
            && next_ca_fingerprint.iter().all(|next| known(old, next))
    });
    let same = trusted.filter(|old| {
        old.ca_fingerprint == ca_fingerprint && old.next_ca_fingerprint == next_ca_fingerprint
    });
    let token = match (&req.token, stored) {
        (Some(token), _) => token.clone(),
        // 저장된 토큰을 다른 곳으로 보내지 않는다.
        (None, Some(old)) if trusted.is_some() => old.token.clone(),
        (None, Some(_)) => {
            return Err(ApiError::bad_request(
                "token must be given again when url or ca_fingerprint changes",
            ));
        }
        (None, None) => return Err(ApiError::bad_request("token is required")),
    };
    let mut spec = RemoteSpec {
        url,
        ca_fingerprint,
        next_ca_fingerprint,
        token,
        ca_pem: same.map(|old| old.ca_pem.clone()).unwrap_or_default(),
        cluster_identity: same.and_then(|old| old.cluster_identity.clone()),
    };
    spec.normalize().map_err(bad)?;
    Ok(spec)
}

#[utoipa::path(get, path = "/remotes", tag = "remotes",
    responses((status = 200, body = List<RemoteView>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_remotes(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<RemoteView>>, ApiError> {
    state.authorize(&principal, Action::Read, RemoteSpec::KIND)?;
    let (revision, remotes) = state.cluster.list::<RemoteSpec>()?;
    Ok(Json(List {
        revision,
        items: remotes.into_iter().map(RemoteView::from).collect(),
    }))
}

/// 원격을 확인하고([`verify`]) 저장한 뒤 곧 상태를 한 번 모은다. 나쁜 값은 400 `invalid_request`.
#[utoipa::path(post, path = "/remotes", tag = "remotes",
    request_body = RemoteRequest,
    responses((status = 201, body = RemoteView), (status = "4XX", body = crate::error::ErrorBody),
              (status = 502, body = crate::error::ErrorBody)))]
pub async fn create_remote(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<RemoteRequest>,
) -> Result<(StatusCode, Json<RemoteView>), ApiError> {
    state.authorize(&principal, Action::Write, RemoteSpec::KIND)?;
    let name = req
        .name
        .clone()
        .ok_or_else(|| ApiError::bad_request("name is required"))?;
    check_name(&name)?;
    // `/remotes/probe`는 경로가 따로 있어 이 이름으로는 읽을 수 없다.
    if name == "probe" || name == "token" {
        return Err(ApiError::bad_request(format!(
            "a remote cannot be named {name:?}"
        )));
    }
    let mut spec = spec_of(&req, None)?;
    check_next_ca(&state, &spec)?;
    // 옛 노드는 새 종류를 풀지 못한다.
    crate::cluster::require_current(&state.cluster)?;
    check_remote_limit(&state.cluster)?;
    verify(&state, &mut spec, None).await?;
    let mut remote: Remote = Resource::new(name, spec);
    remote.revision = state.cluster.create(&remote).await?;
    let remote = refresh(&state, remote).await;
    Ok((StatusCode::CREATED, Json(remote.into())))
}

/// 원격이 이미 [`MAX_REMOTES`]개면 409 `remote_limit`
fn check_remote_limit(cluster: &Cluster) -> Result<(), ApiError> {
    if cluster.list::<RemoteSpec>()?.1.len() >= MAX_REMOTES {
        return Err(ApiError::conflict(
            "remote_limit",
            format!("at most {MAX_REMOTES} remote clusters can be registered"),
        ));
    }
    Ok(())
}

#[utoipa::path(get, path = "/remotes/{key}", tag = "remotes",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = RemoteView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_remote(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<RemoteView>, ApiError> {
    state.authorize(&principal, Action::Read, RemoteSpec::KIND)?;
    Ok(Json(lookup::<RemoteSpec>(&state.cluster, &key)?.into()))
}

/// 원격을 통째로 바꾼다(`token` 규칙은 [`RemoteRequest`]). 바뀌면 다시 확인하고 상태를 곧 모은다.
/// 확인하는 사이에 상태만 바뀌었으면(수집기 따위) 다시 확인하지 않고 새 revision에 쓴다(`If-Match`도
/// 그대로 통과). spec이 바뀌었으면 `If-Match`가 있으면 412, 없으면 다시 읽어 바꾼다.
#[utoipa::path(put, path = "/remotes/{key}", tag = "remotes",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = RemoteRequest,
    responses((status = 200, body = RemoteView), (status = "4XX", body = crate::error::ErrorBody),
              (status = 502, body = crate::error::ErrorBody)))]
pub async fn update_remote(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<RemoteRequest>,
) -> Result<Json<RemoteView>, ApiError> {
    state.authorize(&principal, Action::Write, RemoteSpec::KIND)?;
    let expected = if_match(&headers)?;
    // 확인하기 전에 읽은 spec과 확인한 spec(쓰지 못했을 때)
    let mut verified: Option<(RemoteSpec, RemoteSpec)> = None;
    for _ in 0..10 {
        let remote = lookup::<RemoteSpec>(&state.cluster, &key)?;
        let spec = match verified.take() {
            Some((read, spec)) if read == remote.spec => spec,
            _ => {
                if let Some(name) = &req.name
                    && *name != remote.name
                {
                    return Err(ApiError::bad_request(
                        "the name of a remote cannot be changed",
                    ));
                }
                if let Some(expected) = expected
                    && expected != remote.revision
                {
                    return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
                        expected,
                        actual: remote.revision,
                    })
                    .into());
                }
                let mut spec = spec_of(&req, Some(&remote.spec))?;
                check_next_ca(&state, &spec)?;
                if spec == remote.spec {
                    return Ok(Json(remote.into()));
                }
                crate::cluster::require_current(&state.cluster)?;
                verify(&state, &mut spec, Some(remote.id)).await?;
                spec
            }
        };
        let revision = match state
            .cluster
            .update_spec(
                remote.id,
                Some(remote.revision),
                remote.labels.clone(),
                &spec,
            )
            .await
        {
            Ok(revision) => revision,
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
                verified = Some((remote.spec, spec));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let updated = Remote {
            revision,
            spec,
            ..remote
        };
        return Ok(Json(refresh(&state, updated).await.into()));
    }
    Err(ApiError::conflict(
        "busy",
        "the remote kept changing while being updated; try again",
    ))
}

#[utoipa::path(delete, path = "/remotes/{key}", tag = "remotes",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_remote(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, RemoteSpec::KIND)?;
    let remote = lookup::<RemoteSpec>(&state.cluster, &key)?;
    crate::cluster::require_current(&state.cluster)?;
    check_not_in_use(&state, &remote)?;
    state
        .cluster
        .delete::<RemoteSpec>(remote.id, if_match(&headers)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 진행 중인 클러스터 사이 옮기기(계획 90 §8.10)가 이 원격을 쓰면 409 `remote_in_use`: VM의 `fleet_move`가 가리키거나
/// 끝나지 않은 옮기기 Task가 있다. 지우면 옮기기가 대상에 닿지 못해 확정을 확인할 수 없다.
fn check_not_in_use(state: &AppState, remote: &Remote) -> Result<(), ApiError> {
    use orbivisor_types::task::{TaskOp, TaskSpec};
    use orbivisor_types::vm::VmSpec;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    let moving = vms.iter().find(|v| {
        v.status
            .fleet_move
            .as_ref()
            .is_some_and(|m| m.remote == remote.name)
    });
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let task = tasks.iter().any(|t| {
        !t.status.state.is_finished()
            && matches!(&t.spec.op,
                TaskOp::VmFleetMigrate { remote: r, .. } | TaskOp::VmFleetMove { remote: r, .. } if *r == remote.id)
    });
    if moving.is_some() || task {
        return Err(ApiError::conflict(
            "remote_in_use",
            format!(
                "remote {:?} is used by a VM move between clusters{}; wait for it to finish",
                remote.name,
                moving
                    .map(|v| format!(" (VM {:?})", v.name))
                    .unwrap_or_default()
            ),
        ));
    }
    Ok(())
}

/// 원격 상태를 곧 다시 모아 적고 돌려준다.
#[utoipa::path(post, path = "/remotes/{key}/actions/refresh", tag = "remotes",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = RemoteView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn refresh_remote(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<RemoteView>, ApiError> {
    state.authorize(&principal, Action::Write, RemoteSpec::KIND)?;
    let remote = lookup::<RemoteSpec>(&state.cluster, &key)?;
    crate::cluster::require_current(&state.cluster)?;
    Ok(Json(refresh(&state, remote).await.into()))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoteProbeRequest {
    /// `https://<호스트>[:포트]`
    pub url: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct RemoteProbe {
    /// 정규화한 URL
    pub url: String,
    /// 받은 CA 인증서의 지문. 원격 클러스터에서 보이는 지문과 같은지 사람이 확인해야 한다.
    pub ca_fingerprint: String,
}

/// 원격의 CA를 인증서를 검증하지 않고 받아 지문을 돌려준다(웹이 등록 전에 보여 주고 확인받는다).
/// 30초 안에 받지 못하면 502 `remote_unreachable`.
#[utoipa::path(post, path = "/remotes/probe", tag = "remotes",
    request_body = RemoteProbeRequest,
    responses((status = 200, body = RemoteProbe), (status = "4XX", body = crate::error::ErrorBody),
              (status = 502, body = crate::error::ErrorBody)))]
pub async fn probe_remote(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<RemoteProbeRequest>,
) -> Result<Json<RemoteProbe>, ApiError> {
    state.authorize(&principal, Action::Write, RemoteSpec::KIND)?;
    let url = normalize_url(&req.url).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let pem = tokio::time::timeout(VERIFY_TIMEOUT, fetch_ca(&url))
        .await
        .map_err(|_| remote_unreachable("timed out checking the remote cluster"))?
        .map_err(remote_unreachable)?;
    let ca_fingerprint = orbivisor_peer::pki::fingerprint(&pem).map_err(remote_unreachable)?;
    Ok(Json(RemoteProbe {
        url,
        ca_fingerprint,
    }))
}

/// 원격을 곧 읽어(10초 제한 — 수집기와 같은 길, 인벤토리까지) 이 노드의 fleet 캐시에 넣고 상태가 바뀌었으면 적은 뒤
/// 원격을 돌려준다.
async fn refresh(state: &AppState, remote: Remote) -> Remote {
    let outcome = crate::fleet_collector::poll_remote(&remote, &Prev::default()).await;
    let mut collected = crate::fleet_collector::outcome_status(&outcome);
    collected.token = remote.status.token.clone();
    state.fleet.apply(
        remote.id,
        &remote.name,
        outcome,
        tokio::time::Instant::now(),
        &RemotePollerConfig::default(),
    );
    recorded(&state.cluster, remote, collected).await
}

/// 모은 상태를 [`record`]하고 원격을 돌려준다. 적지 않았으면(같거나 그 사이 다른 쓰기가 있었으면) 저장된
/// 것을 다시 읽어 돌려준다(지워졌으면 가진 것). 적지 못하면 로그만 남긴다.
async fn recorded(cluster: &Cluster, mut remote: Remote, collected: RemoteStatus) -> Remote {
    match record(cluster, &remote, collected).await {
        Ok(Some((revision, status))) => {
            remote.revision = revision;
            remote.status = status;
            remote
        }
        Ok(None) => cluster
            .get::<RemoteSpec>(remote.id)
            .ok()
            .flatten()
            .unwrap_or(remote),
        Err(e) => {
            tracing::warn!(remote = %remote.name, error = %e, "cannot record the remote status");
            remote
        }
    }
}

/// 모은 상태가 저장된 것과 다르면 `checked_at`을 지금으로 해 적는다(같으면 쓰지 않는다 — Raft 부하).
/// 그 사이 원격이 바뀌었으면 쓰지 않는다. 적었으면 새 revision과 상태.
pub(crate) async fn record(
    cluster: &Cluster,
    remote: &Remote,
    mut status: RemoteStatus,
) -> Result<Option<(u64, RemoteStatus)>, ClusterError> {
    status.checked_at = remote.status.checked_at;
    if status == remote.status {
        return Ok(None);
    }
    status.checked_at = Some(now());
    match cluster
        .update_status_checked::<RemoteSpec>(remote.id, remote.revision, &status)
        .await
    {
        Ok(revision) => Ok(Some((revision, status))),
        Err(ClusterError::Rejected(
            Rejection::RevisionMismatch { .. } | Rejection::NotFound { .. },
        )) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
fn unreachable_status(e: &dyn std::fmt::Display) -> RemoteStatus {
    RemoteStatus {
        reachable: false,
        error: Some(e.to_string()),
        ..RemoteStatus::default()
    }
}

/// 원격 상태 수집 반복 작업(fleet 수집기 — [`crate::fleet_collector`]). 모든 노드에서 띄우고, 리더인 노드에서만 모은다.
pub struct RemotePoller {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl RemotePoller {
    pub fn spawn(state: Arc<AppState>, config: RemotePollerConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(crate::fleet_collector::run(state, config, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_kept_only_for_the_same_url_and_ca() {
        let fp = format!("sha256:{}", "ab".repeat(32));
        let stored = RemoteSpec {
            url: "https://dr:8443".into(),
            ca_fingerprint: fp.clone(),
            token: "opl_0192f0c15d2e70008000000000000000_secret".into(),
            ca_pem: "pem".into(),
            cluster_identity: None,
            next_ca_fingerprint: None,
        };
        let req = |url: &str, ca: &str, token: Option<&str>| RemoteRequest {
            name: None,
            url: url.into(),
            ca_fingerprint: ca.into(),
            next_ca_fingerprint: None,
            token: token.map(str::to_string),
        };
        // 정규화한 뒤 비교한다. 확인한 CA도 그대로 둔다.
        let same = spec_of(
            &req("https://dr:8443/", &fp.to_uppercase(), None),
            Some(&stored),
        )
        .unwrap();
        assert_eq!(same, stored);
        // 연결 대상이 바뀌면 CA를 비워 다시 받게 한다.
        let new_token = "opl_0192f0c15d2e70008000000000000000_other";
        let moved = spec_of(&req("https://dr2", &fp, Some(new_token)), Some(&stored)).unwrap();
        assert_eq!(moved.ca_pem, "");
        let token_only = spec_of(&req("https://dr:8443", &fp, Some(new_token)), Some(&stored));
        assert_eq!(token_only.unwrap().ca_pem, "pem");
        for changed in [
            req("https://other:8443", &fp, None),
            req(
                "https://dr:8443",
                &format!("sha256:{}", "cd".repeat(32)),
                None,
            ),
        ] {
            let e = spec_of(&changed, Some(&stored)).unwrap_err();
            assert!(
                e.message.contains("token must be given again"),
                "{}",
                e.message
            );
        }
        assert!(spec_of(&req("https://dr", &fp, None), None).is_err());
        // 새 CA를 더하려면 토큰을 다시 준다. 믿던 것 가운데 하나만 남길 때는 그대로 쓴다.
        let next = format!("sha256:{}", "ef".repeat(32));
        let add = |ca: &str, next: Option<&str>, token: Option<&str>| RemoteRequest {
            next_ca_fingerprint: next.map(str::to_string),
            ..req("https://dr:8443", ca, token)
        };
        assert!(spec_of(&add(&fp, Some(&next), None), Some(&stored)).is_err());
        let both = spec_of(&add(&fp, Some(&next), Some(new_token)), Some(&stored)).unwrap();
        assert_eq!(
            (both.next_ca_fingerprint.as_ref(), both.ca_pem.as_str()),
            (Some(&next), "")
        );
        let both = RemoteSpec {
            ca_pem: "pem".into(),
            ..both
        };
        // 새 칸을 모르는 화면이 저장해도 지워지지 않는다.
        assert_eq!(spec_of(&add(&fp, None, None), Some(&both)).unwrap(), both);
        for (ca, kept) in [(&fp, Some("")), (&next, None)] {
            let one = spec_of(&add(ca, kept, None), Some(&both)).unwrap();
            assert_eq!((&one.ca_fingerprint, &one.next_ca_fingerprint), (ca, &None));
            assert_eq!((one.token.as_str(), one.ca_pem.as_str()), (new_token, ""));
        }
        let debug = format!("{:?}", req("https://dr", &fp, Some("opl_x_s3cret")));
        assert!(!debug.contains("s3cret"), "{debug}");
    }

    /// 노드 하나짜리 클러스터
    async fn one_node_cluster(dir: &std::path::Path) -> Cluster {
        use orbivisor_cluster::ClusterConfig;
        use orbivisor_cluster::memnet::MemRouter;
        use orbivisor_cluster::types::{NodeId, OrbNode};

        let router = MemRouter::default();
        let id = NodeId(Uuid::now_v7());
        let cluster = Cluster::open(ClusterConfig::new(id, dir), router.network(id))
            .await
            .unwrap();
        router.register(id, &cluster);
        cluster
            .initialize(std::collections::BTreeMap::from([(
                id,
                OrbNode::single(id.to_string()),
            )]))
            .await
            .unwrap();
        cluster
            .raft()
            .unwrap()
            .wait(Some(Duration::from_secs(10)))
            .metrics(|m| m.state == openraft::ServerState::Leader, "leader")
            .await
            .unwrap();
        cluster
    }

    /// 모으는 사이 다른 쓰기가 있어 적지 못하면 모은 것이 아니라 저장된 것을 돌려준다.
    #[tokio::test]
    async fn a_lost_status_write_returns_the_stored_remote() {
        let dir = tempfile::TempDir::new().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let mut remote: Remote = Resource::new(
            "dr",
            RemoteSpec {
                url: "https://dr".into(),
                ca_fingerprint: format!("sha256:{}", "ab".repeat(32)),
                token: "opl_0192f0c15d2e70008000000000000000_secret".into(),
                ca_pem: "pem".into(),
                cluster_identity: None,
                next_ca_fingerprint: None,
            },
        );
        remote.revision = cluster.create(&remote).await.unwrap();
        // 모으는 사이 수집기가 다른 상태를 적었다.
        let meanwhile = RemoteStatus {
            reachable: true,
            checked_at: Some(1),
            cluster_name: Some("dr".into()),
            ..RemoteStatus::default()
        };
        let revision = cluster
            .update_status::<RemoteSpec>(remote.id, &meanwhile)
            .await
            .unwrap();
        let got = recorded(&cluster, remote.clone(), unreachable_status(&"down")).await;
        assert_eq!((got.revision, &got.status), (revision, &meanwhile));

        // 그대로 적을 수 있으면 모은 것을 적는다.
        let got = recorded(&cluster, got, unreachable_status(&"down")).await;
        assert!(got.revision > revision);
        assert_eq!(got.status.error.as_deref(), Some("down"));
        let stored = cluster.get::<RemoteSpec>(remote.id).unwrap().unwrap();
        assert_eq!((stored.revision, stored.status), (got.revision, got.status));
    }
}
