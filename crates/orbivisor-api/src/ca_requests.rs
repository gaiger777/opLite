//! CA 키를 잠근 클러스터의 인증서 서명 요청(계획 171 §5). 노드가 노드 간 RPC `SyncCerts`로 바라는 인증서를 올리면 저장소에 두고,
//! 관리자의 CLI가 CA 키를 풀어 서명한 것을 올리면 노드가 같은 RPC로 받아 간다. 서버는 서명하지 못한다.

use std::sync::Arc;

use async_trait::async_trait;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_peer::pki::request::{NodeHosts, answers, check, same_wish};
use orbivisor_peer::{CertDesk, IssuedCert};
use orbivisor_types::ca::{
    CaRequest, CaRequestSpec, CaRequestStatus, CertPurpose, LockedCaKey, SignRequest,
};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::{Resource, ResourceSpec};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{Action, Principal};
use crate::error::ApiError;
use crate::state::AppState;

/// 저장소에 요청을 두는 처리. API 노드마다 노드 간 서버에 넣는다.
pub struct RequestDesk {
    pub cluster: Arc<Cluster>,
}

fn name_of(node: Uuid, purpose: CertPurpose) -> String {
    format!("{node}.{}", purpose.as_str())
}

fn cluster_spec(cluster: &Cluster) -> Result<ClusterSpec, ClusterError> {
    let (_, list) = cluster.list::<ClusterSpec>()?;
    list.into_iter()
        .next()
        .map(|c| c.spec)
        .ok_or_else(|| ClusterError::Raft("the cluster is not initialized".into()))
}

impl RequestDesk {
    async fn put(&self, want: SignRequest, ca_pem: &str) -> Result<Option<IssuedCert>, String> {
        let text = |e: ClusterError| e.to_string();
        let name = name_of(want.node, want.purpose);
        let found = self
            .cluster
            .get_by_name::<CaRequestSpec>(&name)
            .map_err(text)?;
        if let Some(found) = found {
            if same_wish(&found.spec.request, &want) {
                let purpose = want.purpose;
                return Ok(found
                    .status
                    .cert_pem
                    .filter(|cert| answers(cert, &want, ca_pem))
                    .map(|cert_pem| IssuedCert { purpose, cert_pem }));
            }
            // 바라는 것이 바뀌었다. 옛 답이 새 요청에 붙지 않게 지우고 새로 둔다.
            delete(&self.cluster, found.id).await.map_err(text)?;
        }
        let new: CaRequest = Resource::new(
            name,
            CaRequestSpec {
                request: want,
                created_at: crate::backups::now(),
            },
        );
        match self.cluster.create(&new).await {
            // 다른 호출이 먼저 두었다. 다음 호출이 맞춘다.
            Ok(_) | Err(ClusterError::Rejected(Rejection::NameTaken { .. })) => Ok(None),
            Err(e) => Err(text(e)),
        }
    }
}

#[async_trait]
impl CertDesk for RequestDesk {
    async fn sync(&self, node: Uuid, wants: Vec<SignRequest>) -> Result<Vec<IssuedCert>, String> {
        let spec = cluster_spec(&self.cluster).map_err(|e| e.to_string())?;
        // 잠그지 않은 클러스터도 CA를 바꾸는 동안에는 새 CA의 키가 없다.
        let (issuer, key) = spec.issuing_ca();
        if key.is_none() {
            return Err("the cluster CA key is not locked".into());
        }
        for (i, want) in wants.iter().enumerate() {
            if want.node != node || wants[..i].iter().any(|w| w.purpose == want.purpose) {
                return Err("a node asks for its own certificates, one for each purpose".into());
            }
            // 교체하는 동안 노드는 옛 인증서나 새 인증서의 키로 서명한다.
            check(want, &spec.ca_cert_pem)
                .or_else(|_| check(want, issuer))
                .map_err(|e| e.to_string())?;
        }
        for purpose in [CertPurpose::Node, CertPurpose::Api, CertPurpose::S3] {
            if wants.iter().any(|w| w.purpose == purpose) {
                continue;
            }
            let old = self
                .cluster
                .get_by_name::<CaRequestSpec>(&name_of(node, purpose))
                .map_err(|e| e.to_string())?;
            if let Some(old) = old {
                delete(&self.cluster, old.id)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        let mut certs = Vec::new();
        for want in wants {
            certs.extend(self.put(want, issuer).await?);
        }
        Ok(certs)
    }
}

async fn delete(cluster: &Cluster, id: Uuid) -> Result<(), ClusterError> {
    match cluster.delete::<CaRequestSpec>(id, None).await {
        Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => Ok(()),
        Err(e) => Err(e),
    }
}

/// 뺀 노드의 요청을 지운다.
pub(crate) async fn delete_with_node(cluster: &Cluster, node: Uuid) -> Result<(), ClusterError> {
    for request in cluster.list::<CaRequestSpec>()?.1 {
        if request.spec.request.node == node {
            delete(cluster, request.id).await?;
        }
    }
    Ok(())
}

/// 기다리는 요청 하나
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CaRequestView {
    pub id: Uuid,
    pub node_name: String,
    /// 처음 올린 때(unix 초)
    pub created_at: u64,
    /// 서명해 올렸고 노드가 아직 가져가지 않았다.
    pub signed: bool,
    pub request: SignRequest,
}

/// 노드와 그 주소의 호스트들
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodeHostsView {
    pub id: Uuid,
    pub name: String,
    pub hosts: Vec<String>,
}

/// 서명하는 쪽(CLI)이 요청을 스스로 확인하는 데 필요한 것
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CaRequests {
    /// 잠근 키가 묶인 클러스터 정보의 id
    pub cluster: Uuid,
    /// 서명할 CA. 교체에서 인증서를 바꾸는 동안은 새 CA다.
    pub ca_pem: String,
    /// 교체하는 동안의 옛 CA. 노드가 요청에 서명한 키의 인증서는 이것이 냈을 수 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub old_ca_pem: Option<String>,
    /// 없으면 잠그지 않은 클러스터다(요청도 없다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub locked: Option<LockedCaKey>,
    pub requests: Vec<CaRequestView>,
    /// 다른 노드의 주소를 달라는 요청을 가려내는 데 쓴다.
    pub nodes: Vec<NodeHostsView>,
    /// 모든 노드의 API 인증서에 넣는 이름(설정 `api_names`)
    pub api_names: Vec<String>,
    /// S3 게이트웨이의 인증서에 넣는 이름(클러스터 CA가 내는 S3가 없으면 비어 있다)
    pub s3_names: Vec<String>,
}

/// 기다리는 인증서 서명 요청(admin)
#[utoipa::path(get, path = "/cluster/ca/requests", tag = "cluster",
    responses((status = 200, body = CaRequests), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_requests(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<CaRequests>, ApiError> {
    state.authorize(&principal, Action::Read, CaRequestSpec::KIND)?;
    let info = crate::cluster::cluster_info(&state)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let members = state.cluster.members();
    let nodes: Vec<NodeHostsView> = nodes
        .into_iter()
        .map(|n| {
            let mut hosts = Vec::new();
            let links = members.links.get(&NodeId(n.id)).into_iter().flatten();
            for host in std::iter::once(&n.spec.address)
                .chain(links)
                .filter_map(|link| Some(crate::cluster::host_of(link)?.to_string()))
            {
                if !hosts.contains(&host) {
                    hosts.push(host);
                }
            }
            NodeHostsView {
                id: n.id,
                name: n.name,
                hosts,
            }
        })
        .collect();
    let requests = state
        .cluster
        .list::<CaRequestSpec>()?
        .1
        .into_iter()
        .map(|r| CaRequestView {
            id: r.id,
            node_name: nodes
                .iter()
                .find(|n| n.id == r.spec.request.node)
                .map_or_else(|| r.spec.request.node.to_string(), |n| n.name.clone()),
            created_at: r.spec.created_at,
            signed: r.status.cert_pem.is_some(),
            request: r.spec.request,
        })
        .collect();
    let (ca_pem, locked) = info.spec.issuing_ca();
    let (ca_pem, locked) = (ca_pem.to_string(), locked.cloned());
    Ok(Json(CaRequests {
        cluster: info.id,
        old_ca_pem: (ca_pem != info.spec.ca_cert_pem).then_some(info.spec.ca_cert_pem),
        ca_pem,
        locked,
        requests,
        nodes,
        api_names: crate::settings::current(&state.cluster)?.spec.api_names,
        s3_names: crate::s3_agent::ca_names(&state.cluster)?,
    }))
}

impl From<NodeHostsView> for NodeHosts {
    fn from(n: NodeHostsView) -> Self {
        Self {
            id: n.id,
            name: n.name,
            hosts: n.hosts,
        }
    }
}

/// 요청에 답하는 인증서
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CaAnswer {
    pub cert_pem: String,
}

/// 서명한 인증서를 올린다. 클러스터 CA가 그 요청의 키와 이름에 낸 것이 아니면 409 `ca_request_changed`(노드가 그새 다른 것을
/// 바란 때도 그렇다 — 목록부터 다시 읽는다).
#[utoipa::path(post, path = "/cluster/ca/requests/{id}/certificate", tag = "cluster",
    params(("id" = Uuid, Path, description = "요청의 id")),
    request_body = CaAnswer,
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn answer_request(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: crate::audit::AuditNote,
    Path(id): Path<Uuid>,
    Json(answer): Json<CaAnswer>,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, CaRequestSpec::KIND)?;
    let request = state
        .cluster
        .get::<CaRequestSpec>(id)?
        .ok_or_else(|| ApiError::not_found("certificate request not found"))?;
    let info = crate::cluster::cluster_info(&state)?;
    let (ca_pem, _) = info.spec.issuing_ca();
    let wanted = &request.spec.request;
    if !answers(&answer.cert_pem, wanted, ca_pem) {
        return Err(ApiError::conflict(
            "ca_request_changed",
            "the certificate does not answer this request; list the requests and sign again",
        ));
    }
    audit.detail(format!(
        "signed the {} certificate of node {} for {}",
        wanted.purpose.as_str(),
        wanted.node,
        wanted.names.join(", ")
    ));
    let status = CaRequestStatus {
        cert_pem: Some(answer.cert_pem),
    };
    state
        .cluster
        .update_status::<CaRequestSpec>(id, &status)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
