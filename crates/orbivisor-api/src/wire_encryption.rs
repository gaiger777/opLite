//! 노드 간 암호화(계획 182 §4): 켜기·끄기 API와, 모든 노드가 지금 단계를 마쳤을 때 단계를 하나씩 옮기는 리더의 고리.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::authz::Action;
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::node::{Node, NodeSpec, WIRE_ENCRYPTION};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::settings::SettingsSpec;
use orbivisor_types::wire::{
    NodeWire, WireBlocked, WireEncryption, WireStage, WireStep, small_mtu_nodes, wire_blocked,
    wire_nodes, wire_step,
};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::ApiError;
use crate::state::AppState;

/// 노드 간 암호화의 상태
#[derive(Debug, Serialize, ToSchema)]
pub struct WireEncryptionView {
    pub enabled: bool,
    /// 노드들이 맞추는 단계. `enabled`이고 `enforced`면 다 켜졌다.
    pub stage: WireStage,
    /// 터널로 VM 통신을 나르는 노드(위트니스와 터널 주소 없는 노드는 빠진다)
    pub nodes: Vec<WireNodeView>,
    /// 지금 단계를 마치지 못했거나 상대와 연결되지 않는 노드. 꺼져 있을 때는 켜기를 막는 노드다.
    pub blocked: Vec<WireBlocked>,
    pub warnings: Vec<WireWarning>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WireNodeView {
    pub id: Uuid,
    pub name: String,
    /// 노드의 보고. 아직 알리지 않았으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub report: Option<NodeWire>,
}

/// 켜기를 막지는 않는 경고
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum WireWarning {
    /// 물리망 MTU가 `recommended`보다 작은 노드가 있어 처리량이 줄어든다.
    SmallMtu { nodes: Vec<Uuid>, recommended: u32 },
    /// 클러스터 CA의 키가 잠기지 않아, 노드 하나를 빼앗으면 다른 노드로 위장해 키를 바꿔치기할 수 있다.
    CaKeyNotLocked,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WireEncryptionRequest {
    pub enabled: bool,
    /// 끌 때 `"disable"`로 확인한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub confirm: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct WireEncryptionQuery {
    /// 바꾸지 않고 막는 노드와 경고만 본다.
    #[serde(default)]
    pub dry_run: bool,
}

pub(crate) fn current(cluster: &Cluster) -> Result<WireEncryption, ClusterError> {
    let settings = crate::settings::current(cluster)?;
    Ok(settings.spec.wire_encryption.unwrap_or_default())
}

fn view(cluster: &Cluster) -> Result<WireEncryptionView, ApiError> {
    let set = current(cluster)?;
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    // 꺼져 있을 때는 켤 수 있는지를 보인다.
    let asked = WireEncryption {
        enabled: set.enabled || set.stage == WireStage::Off,
        ..set
    };
    let blocked = wire_blocked(asked, &nodes);
    let mut warnings = Vec::new();
    let small = small_mtu_nodes(&nodes);
    if !small.is_empty() {
        warnings.push(WireWarning::SmallMtu {
            nodes: small,
            recommended: orbivisor_types::wire::RECOMMENDED_UNDERLAY_MTU,
        });
    }
    let (_, infos) = cluster.list::<ClusterSpec>()?;
    if infos.iter().any(|i| !i.spec.ca_key_pem.is_empty()) {
        warnings.push(WireWarning::CaKeyNotLocked);
    }
    let nodes = wire_nodes(&nodes).map(|n| WireNodeView {
        id: n.id,
        name: n.name.clone(),
        report: n.status.wire.clone(),
    });
    Ok(WireEncryptionView {
        enabled: set.enabled,
        stage: set.stage,
        nodes: nodes.collect(),
        blocked,
        warnings,
    })
}

/// 노드 간 암호화의 상태: 단계, 노드마다의 보고, 막는 노드, 경고
#[utoipa::path(get, path = "/cluster/wire-encryption", tag = "cluster",
    responses((status = 200, body = WireEncryptionView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_wire_encryption(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<WireEncryptionView>, ApiError> {
    state.authorize(&principal, Action::Read, SettingsSpec::KIND)?;
    Ok(Json(view(&state.cluster)?))
}

/// 노드 사이의 VM 네트워크 터널(Geneve·VXLAN)을 WireGuard로 암호화하거나 그만둔다. 리더가 노드들을 한 단계씩 옮기므로 VM 통신은
/// 끊기지 않는다. 켤 수 없는 노드(오프라인, FIPS 모드, WireGuard 없음)가 있으면 409 `wire_not_ready`, 옛 버전 노드가 있으면 409
/// `cluster_upgrading`, 끄면서 `confirm`이 `"disable"`이 아니면 400 `confirmation_required`. `dry_run`이면 바꾸지 않는다.
#[utoipa::path(post, path = "/cluster/wire-encryption", tag = "cluster",
    params(WireEncryptionQuery),
    request_body = WireEncryptionRequest,
    responses((status = 200, body = WireEncryptionView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn set_wire_encryption(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Query(query): Query<WireEncryptionQuery>,
    Json(req): Json<WireEncryptionRequest>,
) -> Result<Json<WireEncryptionView>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    let cluster = &state.cluster;
    if query.dry_run {
        audit.dry_run();
        return Ok(Json(view(cluster)?));
    }
    if req.enabled {
        require_feature(cluster, WIRE_ENCRYPTION)?;
        if current(cluster)?.stage == WireStage::Off {
            check_ready(cluster)?;
        }
    } else if req.confirm.as_deref() != Some("disable") {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "confirmation_required",
            "VM traffic between nodes will no longer be encrypted; confirm it with \"confirm\": \"disable\"",
        ));
    }
    crate::settings::write(cluster, None, |spec| {
        let mut set = spec.wire_encryption.unwrap_or_default();
        set.enabled = req.enabled;
        spec.wire_encryption = keep(set);
        Ok(())
    })
    .await?;
    audit.detail(format!(
        "wire encryption {}",
        if req.enabled { "on" } else { "off" }
    ));
    Ok(Json(view(cluster)?))
}

/// 다 꺼졌으면 설정에 남기지 않는다(옛 버전으로 되돌릴 수 있게).
fn keep(set: WireEncryption) -> Option<WireEncryption> {
    (set != WireEncryption::default()).then_some(set)
}

/// 켤 수 없는 노드가 있으면 409
fn check_ready(cluster: &Cluster) -> Result<(), ApiError> {
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let on = WireEncryption {
        enabled: true,
        stage: WireStage::Off,
    };
    let WireStep::Wait(blocked) = wire_step(on, &nodes) else {
        return Ok(());
    };
    let list: Vec<String> = blocked.iter().map(|b| describe(b, &nodes)).collect();
    Err(ApiError::conflict(
        "wire_not_ready",
        format!(
            "these nodes cannot encrypt tunnel traffic yet: {}",
            list.join("; ")
        ),
    ))
}

/// 막는 노드 하나를 영어 한 줄로(오류 문구·경보의 까닭)
pub(crate) fn describe(blocked: &WireBlocked, nodes: &[Node]) -> String {
    use orbivisor_types::wire::{WireBlockedReason as R, WireUnsupported as U};
    let name = |id: &Uuid| {
        let node = nodes.iter().find(|n| n.id == *id);
        node.map_or_else(|| id.to_string(), |n| n.name.clone())
    };
    let names = |ids: &[Uuid]| ids.iter().map(name).collect::<Vec<_>>().join(", ");
    let why = match &blocked.reason {
        R::Offline => "is offline".to_string(),
        R::NotReported => "has not reported its state yet".into(),
        R::Unsupported { cause: U::Fips } => {
            "runs in FIPS mode, which WireGuard does not support".into()
        }
        R::Unsupported { cause: U::NoModule } => "has no WireGuard kernel module".into(),
        R::Unsupported { cause: U::NoTool } => {
            "has no wg command; install wireguard-tools on it".into()
        }
        R::Behind { error: Some(e) } => format!("is not done: {e}"),
        R::Behind { error: None } => "is not done yet".into(),
        R::MissingPeers { peers } => format!("has no key of {} yet", names(peers)),
        R::Unreachable { peers } => format!(
            "gets no WireGuard answer from {} (UDP 51820 may be blocked)",
            names(peers)
        ),
    };
    format!("{} {why}", name(&blocked.node))
}

/// 단계를 옮기는 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct WireKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// 기본 간격
pub const WIRE_KEEPER_INTERVAL: Duration = Duration::from_secs(2);

impl WireKeeper {
    pub fn spawn(cluster: Arc<Cluster>, every: Duration) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(every);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    _ = interval.tick() => {}
                }
                match advance_wire_encryption(&cluster).await {
                    Ok(Some(stage)) => tracing::info!(?stage, "tunnel encryption moved on"),
                    Ok(None) => {}
                    Err(e) => {
                        tracing::warn!(error = %e.message, "cannot move the tunnel encryption")
                    }
                }
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 리더이고 모든 노드가 지금 단계를 마쳤으면 단계를 하나 옮긴다. 옮긴 단계를 돌려준다.
pub async fn advance_wire_encryption(cluster: &Cluster) -> Result<Option<WireStage>, ApiError> {
    if cluster.members().leader != Some(cluster.id()) {
        return Ok(None);
    }
    let next = |set: WireEncryption| -> Result<Option<WireStage>, ClusterError> {
        let (_, nodes) = cluster.list::<NodeSpec>()?;
        Ok(match wire_step(set, &nodes) {
            WireStep::Move(stage) => Some(stage),
            WireStep::Done | WireStep::Wait(_) => None,
        })
    };
    let Some(set) = crate::settings::current(cluster)?.spec.wire_encryption else {
        return Ok(None);
    };
    if next(set)?.is_none() {
        return Ok(None);
    }
    // 옮기기 직전에 가장 새로운 상태로 다시 본다(막 리더가 된 노드의 저장소는 뒤처졌을 수 있다).
    cluster.read_barrier().await?;
    let set = current(cluster)?;
    let Some(stage) = next(set)? else {
        return Ok(None);
    };
    let moved = std::sync::atomic::AtomicBool::new(false);
    crate::settings::write(cluster, None, |spec| {
        // 그 사이 사용자가 켜거나 껐으면 다음 차례에 다시 정한다.
        let same = spec.wire_encryption == Some(set);
        moved.store(same, std::sync::atomic::Ordering::Relaxed);
        if same {
            spec.wire_encryption = keep(WireEncryption { stage, ..set });
        }
        Ok(())
    })
    .await?;
    Ok(moved.into_inner().then_some(stage))
}
