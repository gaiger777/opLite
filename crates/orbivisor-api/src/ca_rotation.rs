//! 클러스터 CA 교체(계획 171 §6)의 서버 쪽: 시작, 다음 단계, 되돌리기. 새 CA와 복구 코드는 관리자의 CLI가 만들고 서버는 새 CA의
//! 인증서와 잠근 키만 받는다. 노드가 하는 일은 [`crate::cert_keeper`]에 있다. 다음 단계로는 모든 구성원이 지금 단계를 마쳤다고
//! 알려야 간다.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_peer::pki::{
    ClusterCa, cluster_identity, cluster_tag, fingerprint, ovn_pin, rotation,
};
use orbivisor_types::ca::{
    CaRequestSpec, CaRotation, CaStep, LockedCaKey, NodeCa, PastCa, SharedKey,
};
use orbivisor_types::cluster::{ClusterInfo, ClusterSpec, JoinTokenSpec};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::task::TaskSpec;
use orbivisor_types::upgrade::ClusterUpgradeSpec;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::cluster_info;
use crate::error::ApiError;
use crate::state::AppState;

/// 도는 교체
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CaRotationState {
    pub step: CaStep,
    pub new_ca_pem: String,
    /// 새 CA의 잠근 키(복구 코드 없이는 풀 수 없다)
    pub new_key: LockedCaKey,
    /// 옛 CA의 서명 없이 시작했다: 노드마다 root가 `orbivisord trust-ca <지문>`을 돌려야 한다.
    pub confirm_on_nodes: bool,
    /// 시작한 때(unix 초)
    pub started_at: u64,
}

/// 교체에서 본 노드 하나
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CaRotationNode {
    pub id: Uuid,
    pub name: String,
    /// API 주소(`host:port`). 위트니스에는 API가 없다.
    pub address: String,
    pub witness: bool,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ca: Option<NodeCa>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CaRotationView {
    /// 잠근 키가 묶인 클러스터 정보의 id
    pub cluster: Uuid,
    pub name: String,
    /// 지금 CA
    pub ca_pem: String,
    /// 지금 CA의 잠근 키. 없으면 아직 잠그지 않은 클러스터다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub locked: Option<LockedCaKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub rotation: Option<CaRotationState>,
    pub nodes: Vec<CaRotationNode>,
    /// 다음으로 가지 못하는 까닭(노드마다 한 줄). 교체가 돌지 않으면 시작하지 못하는 까닭이다.
    pub waiting: Vec<String>,
}

/// 새 CA. 서명이 없고 `confirm_on_nodes`도 아니면 아직 잠그지 않은 클러스터의 서버가 서명한다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewCaRequest {
    pub new_ca_pem: String,
    /// 새 CA의 잠근 키
    pub new_key: LockedCaKey,
    /// 옛 CA가 새 CA에 한 서명(CA 키가 잠긴 클러스터)
    #[serde(default)]
    pub signature: Option<String>,
    /// 서명 대신 노드마다 root가 확인한다(옛 키가 샜거나 복구 코드를 잃었을 때).
    #[serde(default)]
    pub confirm_on_nodes: bool,
}

/// 넘어가려는 단계. 그새 바뀌었으면 409 `ca_rotation_changed`다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CaStepRequest {
    /// 지금 단계
    pub step: CaStep,
    /// 새 CA의 지문
    pub new_ca: String,
}

/// 이 노드의 도는 데몬이 믿는 CA. 복제된 상태가 아니라 이 프로세스가 쓰는 것이다.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CaTrustView {
    pub node: Uuid,
    /// 믿는 CA들의 지문
    pub trusted: Vec<String>,
}

/// 노드 `n`이 새 CA `next`의 단계 `step`을 마쳤다고 알렸는지
pub(crate) fn done(n: &Node, step: CaStep, next: &str) -> bool {
    n.status
        .ca
        .as_ref()
        .is_some_and(|ca| ca.done == Some(step) && ca.next.as_deref() == Some(next))
}

/// 지금 단계를 아직 마치지 않은 노드와 그 까닭
fn waiting(info: &ClusterInfo, r: &CaRotation, next: &str, nodes: &[Node]) -> Vec<String> {
    let step = r.step;
    // 끝낸 뒤 남을 CA: 노드가 올린 OVN 인증서(계획 173)는 모두 그 CA의 노드 인증서로 보증돼 있어야 한다.
    let left = match step {
        CaStep::Trust => None,
        CaStep::Reissue => Some(&r.new_ca_pem),
        CaStep::Abort => Some(&info.spec.ca_cert_pem),
    };
    let unsigned = |n: &Node| {
        let ca = left?;
        let mut pins = n.status.ovn_pins.iter();
        pins.find_map(|p| ovn_pin::check_pin(ca, info.id, n.id, p).err())
    };
    let what = match step {
        CaStep::Trust => "has not trusted the new CA yet",
        CaStep::Reissue => "does not use a certificate of the new CA yet",
        CaStep::Abort => "has not gone back to its old certificate yet",
    };
    nodes
        .iter()
        .filter_map(|n| {
            if !n.status.online {
                return Some(format!("node {} is offline", n.name));
            }
            if done(n, step, next) {
                let why = unsigned(n)?;
                return Some(format!(
                    "node {} has not re-signed its OVN certificate yet: {why}",
                    n.name
                ));
            }
            let why = n.status.ca.as_ref().and_then(|ca| ca.error.as_deref());
            Some(match why {
                Some(why) => format!("node {} {what}: {why}", n.name),
                None => format!("node {} {what}", n.name),
            })
        })
        .collect()
}

/// 교체를 시작하지 못하는 까닭
fn blockers(
    cluster: &Cluster,
    spec: &ClusterSpec,
    nodes: &[Node],
) -> Result<Vec<String>, ApiError> {
    let mut out: Vec<String> = nodes
        .iter()
        .filter(|n| !n.status.online)
        .map(|n| format!("node {} is offline", n.name))
        .collect();
    let members = cluster.members();
    for NodeId(id) in members.links.keys() {
        if !nodes.iter().any(|n| n.id == *id) {
            out.push(format!("member {id} has not finished joining"));
        }
    }
    // 끝낸 뒤에도 앞 끝내기의 노드가 옛 CA를 아직 믿으면 기다린다.
    let current = fingerprint(&spec.ca_cert_pem).map_err(ApiError::internal)?;
    for n in nodes {
        if n.status
            .ca
            .as_ref()
            .is_some_and(|ca| ca.trusted != [current.clone()])
        {
            out.push(format!("node {} still trusts another CA", n.name));
        }
        // OVN을 클러스터 CA로 돌리는 노드가 있으면 CA를 바꾸는 순간 OVN이 끊긴다.
        let ovn = n.status.sdn.as_ref().and_then(|s| s.ovn_tls.as_ref());
        if ovn.is_some_and(|o| o.trusts_cluster_ca || !o.cert_from_ovn_ca && o.cert.is_none()) {
            out.push(format!("node {} still uses the cluster CA for OVN", n.name));
        }
    }
    for u in cluster.list::<ClusterUpgradeSpec>()?.1 {
        if !u.status.state.is_finished() {
            out.push(format!("cluster upgrade {} has not finished", u.name));
        }
    }
    for t in cluster.list::<TaskSpec>()?.1 {
        if (t.spec.op.moves_vm() || t.spec.op.is_node_upgrade()) && !t.status.state.is_finished() {
            out.push(format!(
                "a VM move or node upgrade is running (task {})",
                t.id
            ));
        }
    }
    Ok(out)
}

fn view(state: &AppState) -> Result<CaRotationView, ApiError> {
    let info = cluster_info(state)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let waiting = match &info.spec.ca_rotation {
        Some(r) => {
            let next = fingerprint(&r.new_ca_pem).map_err(ApiError::internal)?;
            waiting(&info, r, &next, &nodes)
        }
        None => blockers(&state.cluster, &info.spec, &nodes)?,
    };
    Ok(CaRotationView {
        cluster: info.id,
        name: info.name,
        ca_pem: info.spec.ca_cert_pem,
        locked: info.spec.ca_key_locked,
        rotation: info.spec.ca_rotation.map(|r| CaRotationState {
            step: r.step,
            new_ca_pem: r.new_ca_pem,
            new_key: r.new_key,
            confirm_on_nodes: r.signature.is_none(),
            started_at: r.started_at,
        }),
        nodes: nodes
            .into_iter()
            .map(|n| CaRotationNode {
                id: n.id,
                name: n.name,
                address: n.spec.address,
                witness: n.spec.witness,
                online: n.status.online,
                ca: n.status.ca,
            })
            .collect(),
        waiting,
    })
}

/// CA 교체의 상태와 기다리는 것
#[utoipa::path(get, path = "/cluster/ca/rotation", tag = "cluster",
    responses((status = 200, body = CaRotationView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_rotation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<CaRotationView>, ApiError> {
    state.authorize(&principal, Action::Read, CaRequestSpec::KIND)?;
    Ok(Json(view(&state)?))
}

fn changed() -> ApiError {
    ApiError::conflict(
        "ca_rotation_changed",
        "the CA replacement changed in the meantime; look at its state again",
    )
}

async fn write(state: &AppState, info: ClusterInfo) -> Result<Json<CaRotationView>, ApiError> {
    match state
        .cluster
        .update_spec(info.id, Some(info.revision), info.labels, &info.spec)
        .await
    {
        Ok(_) => Ok(Json(view(state)?)),
        Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => Err(changed()),
        Err(e) => Err(e.into()),
    }
}

/// 새 CA로 교체를 시작한다. 남은 합류 토큰은 지운다(옛 CA의 것이다). 시작하지 못하면 409 `ca_rotation_blocked`.
#[utoipa::path(post, path = "/cluster/ca/rotation", tag = "cluster",
    request_body = NewCaRequest,
    responses((status = 200, body = CaRotationView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn start_rotation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<NewCaRequest>,
) -> Result<Json<CaRotationView>, ApiError> {
    state.authorize(&principal, Action::Write, CaRequestSpec::KIND)?;
    crate::cluster::require_feature(&state.cluster, orbivisor_types::node::CA_LOCK)?;
    let mut info = cluster_info(&state)?;
    refuse_during_rotation(&info.spec)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let blockers = blockers(&state.cluster, &info.spec, &nodes)?;
    if !blockers.is_empty() {
        return Err(ApiError::conflict(
            "ca_rotation_blocked",
            blockers.join("; "),
        ));
    }
    let spec = &mut info.spec;
    rotation::check_next_ca(&spec.ca_cert_pem, &req.new_ca_pem)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let signature = match req.signature {
        _ if req.confirm_on_nodes => None,
        Some(sig) => Some(sig),
        None if !spec.ca_key_pem.is_empty() => {
            let old = ClusterCa {
                cert_pem: spec.ca_cert_pem.clone(),
                key_pem: spec.ca_key_pem.clone(),
            };
            Some(rotation::cross_sign(&old, &req.new_ca_pem).map_err(ApiError::internal)?)
        }
        None => {
            return Err(ApiError::bad_request(
                "the CA key is locked: sign the new CA with the old one, or confirm it on every node",
            ));
        }
    };
    if let Some(sig) = &signature
        && !rotation::cross_signed(&spec.ca_cert_pem, &req.new_ca_pem, sig)
    {
        return Err(ApiError::bad_request(
            "the signature on the new CA is not from the current cluster CA",
        ));
    }
    let next = fingerprint(&req.new_ca_pem).map_err(ApiError::internal)?;
    // CA에서 뽑던 것을 지금 값으로 굳힌다. 이미 있으면 그대로다.
    spec.identity = Some(cluster_identity(spec).map_err(ApiError::internal)?);
    spec.tag = Some(cluster_tag(spec).map_err(ApiError::internal)?);
    if spec.shared_key.is_none() {
        spec.shared_key = Some(SharedKey::new(crate::auth::random_hex(32)));
    }
    spec.ca_rotation = Some(CaRotation {
        step: CaStep::Trust,
        new_ca_pem: req.new_ca_pem,
        signature,
        new_key: req.new_key,
        started_at: crate::backups::now(),
        node_keys: Vec::new(),
    });
    audit.detail(format!(
        "started replacing the cluster CA; new CA {next}{}",
        if req.confirm_on_nodes {
            " (to be confirmed on every node)"
        } else {
            ""
        }
    ));
    let view = write(&state, info).await?;
    clear::<JoinTokenSpec>(&state.cluster).await?;
    clear::<CaRequestSpec>(&state.cluster).await?;
    Ok(view)
}

async fn clear<S: ResourceSpec>(cluster: &Cluster) -> Result<(), ApiError> {
    for r in cluster.list::<S>()?.1 {
        match cluster.delete::<S>(r.id, None).await {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// 모든 구성원이 지금 단계를 마쳤으면 다음으로 간다: 둘 다 믿기 → 인증서 바꾸기 → 끝, 되돌리기 → 끝. 아직이면 409
/// `ca_rotation_waiting`.
#[utoipa::path(post, path = "/cluster/ca/rotation/advance", tag = "cluster",
    request_body = CaStepRequest,
    responses((status = 200, body = CaRotationView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn advance_rotation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CaStepRequest>,
) -> Result<Json<CaRotationView>, ApiError> {
    state.authorize(&principal, Action::Write, CaRequestSpec::KIND)?;
    let mut info = cluster_info(&state)?;
    let mut r = running(&info.spec, &req.new_ca)?;
    if r.step != req.step {
        return Err(changed());
    }
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let waiting = waiting(&info, &r, &req.new_ca, &nodes);
    if !waiting.is_empty() {
        return Err(ApiError::conflict(
            "ca_rotation_waiting",
            waiting.join("; "),
        ));
    }
    let spec = &mut info.spec;
    let note = match r.step {
        CaStep::Trust => {
            // 노드들이 아직 옛 CA의 인증서를 쓸 때의 키: 끝난 뒤 옛 감사 줄은 이 키의 것만 믿는다.
            r.node_keys = nodes
                .iter()
                .filter_map(|n| Some(n.status.ca.as_ref()?.key.clone()))
                .collect();
            r.step = CaStep::Reissue;
            spec.ca_rotation = Some(r);
            "every node trusts the new CA; replacing the node certificates"
        }
        CaStep::Reissue => {
            spec.ca_history.push(PastCa {
                cert_pem: std::mem::replace(&mut spec.ca_cert_pem, r.new_ca_pem),
                node_certs: r.node_keys,
                until: crate::backups::now(),
            });
            spec.ca_key_pem.clear();
            spec.ca_key_locked = Some(r.new_key);
            spec.ca_rotation = None;
            "finished replacing the cluster CA; its key is locked"
        }
        CaStep::Abort => {
            spec.ca_rotation = None;
            "undid the replacement of the cluster CA"
        }
    };
    audit.detail(format!("{note} (new CA {})", req.new_ca));
    let view = write(&state, info).await?;
    clear::<CaRequestSpec>(&state.cluster).await?;
    Ok(view)
}

/// 교체를 되돌린다. 노드가 모두 옛 인증서로 돌아오면 `advance`로 끝낸다.
#[utoipa::path(post, path = "/cluster/ca/rotation/abort", tag = "cluster",
    request_body = CaStepRequest,
    responses((status = 200, body = CaRotationView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn abort_rotation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CaStepRequest>,
) -> Result<Json<CaRotationView>, ApiError> {
    state.authorize(&principal, Action::Write, CaRequestSpec::KIND)?;
    let mut info = cluster_info(&state)?;
    let mut r = running(&info.spec, &req.new_ca)?;
    if r.step != req.step {
        return Err(changed());
    }
    r.step = CaStep::Abort;
    info.spec.ca_rotation = Some(r);
    audit.detail(format!(
        "started undoing the replacement of the cluster CA (new CA {})",
        req.new_ca
    ));
    let view = write(&state, info).await?;
    clear::<CaRequestSpec>(&state.cluster).await?;
    Ok(view)
}

fn running(spec: &ClusterSpec, new_ca: &str) -> Result<CaRotation, ApiError> {
    let r = spec.ca_rotation.clone().ok_or_else(|| {
        ApiError::conflict(
            "ca_rotation_missing",
            "the cluster CA is not being replaced",
        )
    })?;
    if fingerprint(&r.new_ca_pem).map_err(ApiError::internal)? != new_ca {
        return Err(changed());
    }
    Ok(r)
}

/// CA를 교체하는 동안 하지 않는 일(새 교체, 합류, 업그레이드)이면 409 `ca_rotation_running`
pub(crate) fn refuse_during_rotation(spec: &ClusterSpec) -> Result<(), ApiError> {
    if spec.ca_rotation.is_none() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "ca_rotation_running",
        "the cluster CA is being replaced; finish or undo that first (orbivisorctl cluster ca rotate)",
    ))
}

/// 교체하는 동안의 새 CA 인증서(PEM). `/cluster/ca`는 끝날 때까지 옛 CA다. 교체가 돌지 않으면 404다.
#[utoipa::path(get, path = "/cluster/ca/next", tag = "cluster", security(()),
    responses((status = 200, description = "new CA certificate", content_type = "application/x-pem-file", body = String),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_next_ca(
    State(state): State<Arc<AppState>>,
) -> Result<impl IntoResponse, ApiError> {
    let next = cluster_info(&state)?
        .spec
        .ca_rotation
        .ok_or_else(|| ApiError::not_found("the cluster CA is not being replaced"))?;
    Ok((
        StatusCode::OK,
        [(CONTENT_TYPE, "application/x-pem-file")],
        next.new_ca_pem,
    ))
}

/// 이 노드가 지금 믿는 CA. 교체하는 CLI가 노드마다 직접 물어 자기가 만든 CA인지 본다.
#[utoipa::path(get, path = "/cluster/ca/trust", tag = "cluster",
    responses((status = 200, body = CaTrustView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_ca_trust(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<CaTrustView>, ApiError> {
    state.authorize(&principal, Action::Read, CaRequestSpec::KIND)?;
    let pem = state
        .trusted_ca_pem
        .as_deref()
        .ok_or_else(|| ApiError::internal("this node has no cluster TLS"))?;
    Ok(Json(CaTrustView {
        node: state.node,
        trusted: rotation::fingerprints(pem).map_err(ApiError::internal)?,
    }))
}
