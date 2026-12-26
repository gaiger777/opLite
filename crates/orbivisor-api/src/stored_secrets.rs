//! 저장된 비밀 잠그기(계획 172)의 켜기와 교체. API는 새 키를 만들어 `next`로 적기만 한다. 나머지는 리더의 되풀이([`tick`])가 저장된
//! 상태만 보고 이어 간다: 위트니스를 뺀 모든 노드가 키를 가지면 `current`로 올리고, 지금 키로 잠기지 않은 기록을 다시 잠그고, 물러난
//! 키를 아무 기록도 쓰지 않으면 지울 것으로 적는다. 노드마다 자기 키 파일을 지운다([`crate::key_ring`]).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::ca::CaRequestSpec;
use orbivisor_types::cluster::{ClusterInfo, SecretKeys};
use orbivisor_types::disk_key::Kek;
use orbivisor_types::node::{NodeCrypto, NodeSpec, SEALED_SECRETS};
use orbivisor_types::resource::ResourceSpec;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::{cluster_info, require_feature};
use crate::error::ApiError;
use crate::state::AppState;

/// 물러난 키를 지우기까지 두는 시간(초): 뒤처진 노드가 그 키로 잠근 쓰기가 늦게 올 수 있다.
const RETIRED_KEEP_SECS: u64 = 3600;

/// 저장된 비밀 잠그기의 상태. 키와 비밀 값은 담지 않는다.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SecretsView {
    /// 새로 쓰는 비밀을 잠그는지
    pub sealed: bool,
    /// 지금 키의 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub current: Option<String>,
    /// 노드들이 나눠 갖는 중인 새 키의 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub next: Option<String>,
    /// 새 키를 어느 온라인 노드도 갖지 않음(만든 노드를 잃음). 켜기나 바꾸기를 다시 하면 다른 새 키로 갈음한다.
    #[serde(default)]
    pub next_lost: bool,
    /// 물러났지만 아직 지우지 않은 키의 id
    pub retired: Vec<String>,
    /// 평문이 남은 기록 수
    pub plain_records: u32,
    /// 지금 키가 아닌 키로 잠긴 기록 수
    pub old_key_records: u32,
    /// 새 키(없으면 지금 키)를 아직 갖지 못한 노드의 이름. 위트니스는 키를 받지 않는다.
    pub nodes_without_key: Vec<String>,
    /// 지금 키의 파일을 TPM으로 봉인하지 않은 노드의 이름(TPM이 없거나, 키가 아직 다른 곳에 없다)
    pub nodes_without_tpm: Vec<String>,
}

/// 저장된 비밀 하나의 자리. 값은 담지 않는다.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct StoredSecret {
    /// 리소스 종류
    pub kind: String,
    /// 리소스 이름
    pub name: String,
    /// 비밀 칸(예: `/spec/password`)
    pub field: String,
}

fn view(state: &AppState) -> Result<SecretsView, ApiError> {
    let keys = cluster_info(state)?.spec.secrets.unwrap_or_default();
    let mut used = state.cluster.secret_key_use()?;
    let plain_records = used.remove("").unwrap_or(0);
    if let Some(current) = &keys.current {
        used.remove(current);
    }
    Ok(SecretsView {
        sealed: keys.current.is_some(),
        plain_records,
        old_key_records: used.values().sum(),
        nodes_without_key: match keys.next.as_ref().or(keys.current.as_ref()) {
            Some(id) => nodes_where(state, |c| !c.ready_keks.contains(id))?,
            None => Vec::new(),
        },
        nodes_without_tpm: match &keys.current {
            Some(id) => nodes_where(state, |c| !c.tpm_keks.contains(id))?,
            None => Vec::new(),
        },
        next_lost: next_lost(state, &keys)?,
        retired: keys.retired.into_keys().collect(),
        current: keys.current,
        next: keys.next,
    })
}

/// 키의 상태가 `lacking`인 노드의 이름. 위트니스는 키를 받지 않으므로 뺀다.
fn nodes_where(
    state: &AppState,
    lacking: impl Fn(&NodeCrypto) -> bool,
) -> Result<Vec<String>, ClusterError> {
    Ok(state
        .cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| !n.spec.witness)
        .filter(|n| lacking(&n.status.crypto.clone().unwrap_or_default()))
        .map(|n| n.name)
        .collect())
}

/// `next`를 이 노드도, 온라인인 다른 노드도 갖지 않는다: 기다려도 나눠 갖지 못한다.
fn next_lost(state: &AppState, keys: &SecretKeys) -> Result<bool, ClusterError> {
    let Some(next) = &keys.next else {
        return Ok(false);
    };
    let held = state.keys.get(next).is_some()
        || state.cluster.list::<NodeSpec>()?.1.iter().any(|n| {
            let crypto = n.status.crypto.as_ref();
            n.status.online && crypto.is_some_and(|c| c.ready_keks.contains(next))
        });
    Ok(!held)
}

/// 저장된 비밀 잠그기의 상태
#[utoipa::path(get, path = "/cluster/secrets", tag = "cluster",
    responses((status = 200, body = SecretsView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_secrets(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<SecretsView>, ApiError> {
    state.authorize(&principal, Action::Read, CaRequestSpec::KIND)?;
    Ok(Json(view(&state)?))
}

/// 저장된 비밀의 이름 목록(값 없음). 위트니스가 아닌 노드는 모두 읽을 수 있으므로, 노드 하나가 뚫렸거나 빠졌을 때 바꿀 비밀번호와
/// 토큰이다.
#[utoipa::path(get, path = "/cluster/secrets/exposure", tag = "cluster",
    responses((status = 200, body = Vec<StoredSecret>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_stored_secrets(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<Vec<StoredSecret>>, ApiError> {
    state.authorize(&principal, Action::Read, CaRequestSpec::KIND)?;
    let list = state.cluster.stored_secrets()?;
    Ok(Json(
        list.into_iter()
            .map(|(kind, name, field)| StoredSecret {
                kind: kind.as_str().into(),
                name,
                field,
            })
            .collect(),
    ))
}

/// 저장된 비밀 잠그기를 켠다. 켠 뒤에는 이 기능이 없는 옛 판으로 되돌릴 수 없다. 이미 켰으면 409 `secrets_sealed`,
/// 클러스터 CA의 키가 평문이면 409 `ca_key_not_locked`.
#[utoipa::path(post, path = "/cluster/secrets/seal", tag = "cluster",
    responses((status = 200, body = SecretsView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn seal_secrets(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<Json<SecretsView>, ApiError> {
    state.authorize(&principal, Action::Write, CaRequestSpec::KIND)?;
    let info = cluster_info(&state)?;
    if let Some(s) = &info.spec.secrets
        && (s.current.is_some() || !next_lost(&state, s)?)
    {
        return Err(ApiError::conflict(
            "secrets_sealed",
            "sealing the stored secrets is already on",
        ));
    }
    // 판이 섞인 동안에는 CA 교체도 할 수 없으므로 그 안내를 먼저 한다.
    require_feature(&state.cluster, SEALED_SECRETS)?;
    // 위트니스도 가진 평문 CA 키로 다른 노드의 인증서를 만들면 비밀의 키를 받아 갈 수 있다.
    if !info.spec.ca_key_pem.is_empty() {
        return Err(ApiError::conflict(
            "ca_key_not_locked",
            "every node, the witness included, has the key of the cluster CA in plain text and could use it to get the \
             key of the stored secrets; replace the CA first (orbivisorctl cluster ca rotate)",
        ));
    }
    let id = add_next(&state, info).await?;
    audit.detail(format!("started sealing the stored secrets with key {id}"));
    Ok(Json(view(&state)?))
}

/// 비밀을 잠그는 키를 새 것으로 바꾼다. 켜지 않았으면 409 `secrets_not_sealed`, 켜기나 앞 교체가 끝나지 않았으면 409
/// `secrets_busy`.
#[utoipa::path(post, path = "/cluster/secrets/rotate", tag = "cluster",
    responses((status = 200, body = SecretsView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn rotate_secrets(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<Json<SecretsView>, ApiError> {
    state.authorize(&principal, Action::Write, CaRequestSpec::KIND)?;
    let info = cluster_info(&state)?;
    match &info.spec.secrets {
        None => {
            return Err(ApiError::conflict(
                "secrets_not_sealed",
                "the stored secrets are not sealed yet; seal them first",
            ));
        }
        Some(s) if s.next.is_some() && !next_lost(&state, s)? => {
            return Err(ApiError::conflict(
                "secrets_busy",
                "the nodes are still getting a new key; wait until it is in use",
            ));
        }
        Some(_) => {}
    }
    let id = add_next(&state, info).await?;
    audit.detail(format!(
        "started replacing the key of the stored secrets; new key {id}"
    ));
    Ok(Json(view(&state)?))
}

/// 새 키를 만들어 이 노드에 두고 `next`로 적는다. 다른 노드는 이 노드에게 받는다.
async fn add_next(state: &AppState, mut info: ClusterInfo) -> Result<String, ApiError> {
    require_feature(&state.cluster, SEALED_SECRETS)?;
    let id = state
        .keys
        .store(&Kek::generate())
        .map_err(|e| ApiError::internal(format!("cannot write the key file: {e}")))?;
    let keys = info.spec.secrets.get_or_insert_with(SecretKeys::default);
    if let Some(lost) = keys.next.replace(id.clone()) {
        // 아무것도 잠그지 않은 키다. 가진 노드가 돌아오면 지운다.
        keys.dropped.insert(lost);
    }
    let done = state
        .cluster
        .update_spec(info.id, Some(info.revision), info.labels, &info.spec)
        .await;
    if let Err(e) = done {
        // 적히지 않은 키다. 결과를 모르는 오류(시간 초과)면 적혔을 수 있으니 남긴다.
        if matches!(e, ClusterError::Rejected(_)) {
            let _ = state.keys.remove(&id);
        }
        return Err(match e {
            ClusterError::Rejected(Rejection::RevisionMismatch { .. }) => ApiError::conflict(
                "cluster_changed",
                "the cluster information changed in the meantime; try again",
            ),
            e => e.into(),
        });
    }
    Ok(id)
}

/// 리더의 한 회차(시험이 직접 부른다). 어디서 끊겨도 다음 회차나 다음 리더가 이어 간다.
pub async fn tick(state: &AppState, now: u64) -> Result<(), ClusterError> {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        return Ok(());
    }
    let Some(mut info) = cluster
        .list::<orbivisor_types::cluster::ClusterSpec>()?
        .1
        .into_iter()
        .next()
    else {
        return Ok(());
    };
    let Some(keys) = info.spec.secrets.as_mut() else {
        return Ok(());
    };
    cluster.read_barrier().await?;
    let mut changed = false;
    if let Some(next) = &keys.next
        && nodes_where(state, |c| !c.ready_keks.contains(next))?.is_empty()
    {
        if let Some(old) = std::mem::replace(&mut keys.current, keys.next.take()) {
            keys.retired.insert(old, now);
        }
        changed = true;
    }
    let used = cluster.secret_key_use()?;
    let gone: Vec<String> = keys
        .retired
        .iter()
        .filter(|(id, at)| now.saturating_sub(**at) >= RETIRED_KEEP_SECS && !used.contains_key(*id))
        .map(|(id, _)| id.clone())
        .collect();
    for id in gone {
        keys.retired.remove(&id);
        keys.dropped.insert(id);
        changed = true;
    }
    if changed {
        match cluster
            .update_spec(info.id, Some(info.revision), info.labels, &info.spec)
            .await
        {
            Ok(_) => {}
            // 그새 다른 쓰기가 있었다: 다음 회차에 다시 본다.
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    let count = cluster.reseal().await?;
    if count > 0 {
        tracing::info!(
            records = count,
            "sealed stored secrets with the current key"
        );
    }
    Ok(())
}
