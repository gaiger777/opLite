//! 노드 하드웨어(계획 82 §7): `GET /nodes/{key}/hardware` — 노드 상태의 요약(Raft, 부품별 건강 단계)과 노드에 직접 물은
//! 지금 값(센서 값·SMART 요약·원천 상태, 노드 사이 RPC `ReadHardware` — 이 노드면 직접). 감시 설정(BMC 연결)
//! `/nodes/{key}/hardware-settings`와 연결 시험 `…/test`(admin — 비밀번호는 응답에 넣지 않고 `has_password`만, watch로도
//! 내보내지 않는다, 펜싱과 같다).
//!
//! 계획 93-1: `GET /nodes/{key}/power` — 노드 전력(노드 상태의 요약과 `ReadHardware` 답의 `power` — 원천마다 값·고른
//! 원천·유휴·WoL 포트), 감시 설정의 `power`(원천 고르기·유휴/최대 W·RAPL 덧셈 — 기능 `power-metrics`).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::NodeId;
use orbivisor_types::fence::{FenceKind, FenceMethod, NodeFenceSpec};
use orbivisor_types::hardware::{BmcTest, HardwareLive, HardwareStatus};
use orbivisor_types::node::{HARDWARE_HEALTH, Node, NodeSpec, POWER_METRICS};
use orbivisor_types::node_hardware::{Bmc, BmcConfig, NodeHardware, NodeHardwareSpec};
use orbivisor_types::power::{NodePowerInfo, PowerLive, PowerMeterConfig};
use orbivisor_types::resource::{Resource, ResourceSpec};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::node_fence::{IpmiFenceView, RedfishFenceView};
use crate::resources::{if_match, lookup};
use crate::state::AppState;

/// 노드에 지금 값을 묻는 최대 시간
const LIVE_TIMEOUT: Duration = Duration::from_secs(5);

/// 지금 값을 얻지 못한 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveMissing {
    /// 노드가 오프라인이다.
    Offline,
    /// 그 노드가 하드웨어를 읽지 않는다(옛 노드·macOS·위트니스).
    Unsupported,
    /// 묻지 못했다(시간 넘김·연결 실패·노드의 오류).
    Unreachable,
}

/// `GET /nodes/{key}/hardware`
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodeHardwareInfo {
    /// 노드 이름
    pub node: String,
    /// 노드 상태의 요약(부품별 건강 단계 — 값 없음). 없으면 아직 모른다(옛 노드·macOS·위트니스·읽기 전).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub hardware: Option<HardwareStatus>,
    /// 노드에 직접 물은 지금 값(센서 값·SMART 요약·원천 상태·최근 이벤트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub live: Option<HardwareLive>,
    /// 지금 값이 없는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub live_missing: Option<LiveMissing>,
}

/// 노드 하드웨어: 노드 상태의 요약(부품별 건강 단계 — 바뀔 때만 쓰인다)과 노드에 직접 물은 지금 값(온도·팬 RPM·전압 같은
/// 센서 값, 디스크 SMART 요약, 원천마다 마지막으로 읽은 시각, 최근 하드웨어 이벤트). 지금 값을 묻지 못하면 `live` 대신
/// `live_missing`(`offline`·`unsupported`·`unreachable`)이다.
#[utoipa::path(get, path = "/nodes/{key}/hardware", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = NodeHardwareInfo), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_node_hardware(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<NodeHardwareInfo>, ApiError> {
    let node: Node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let (live, live_missing) = match Box::pin(read_live(&state, &node)).await {
        Ok(live) => (Some(live), None),
        Err(missing) => (None, Some(missing)),
    };
    Ok(Json(NodeHardwareInfo {
        node: node.name.clone(),
        hardware: node.status.hardware.clone(),
        live,
        live_missing,
    }))
}

/// 노드의 지금 값: 이 노드면 직접, 아니면 노드 사이 RPC로.
async fn read_live(state: &AppState, node: &Node) -> Result<HardwareLive, LiveMissing> {
    if node.id == state.node {
        let source = state.hardware.clone().ok_or(LiveMissing::Unsupported)?;
        return match tokio::time::timeout(LIVE_TIMEOUT, source.live()).await {
            Ok(Ok(live)) => Ok(live),
            Ok(Err(e)) => {
                tracing::warn!(node = %node.name, error = %e, "cannot read the live hardware");
                Err(LiveMissing::Unreachable)
            }
            Err(_) => Err(LiveMissing::Unreachable),
        };
    }
    if node.spec.witness {
        return Err(LiveMissing::Unsupported);
    }
    if !node.status.online {
        return Err(LiveMissing::Offline);
    }
    let peers = state.peers.as_ref().ok_or(LiveMissing::Unreachable)?;
    let members = state.cluster.members();
    let addr = members
        .addr(NodeId(node.id))
        .ok_or(LiveMissing::Unreachable)?;
    let read = peers.read_hardware(NodeId(node.id), addr, LIVE_TIMEOUT);
    match tokio::time::timeout(LIVE_TIMEOUT, read).await {
        Ok(Ok(Some(live))) => Ok(live),
        Ok(Ok(None)) => Err(LiveMissing::Unsupported),
        Ok(Err(status)) => {
            tracing::warn!(node = %node.name, error = %status.message(), "cannot read the live hardware");
            Err(LiveMissing::Unreachable)
        }
        Err(_) => Err(LiveMissing::Unreachable),
    }
}

/// `GET /nodes/{key}/power`(계획 93-1)
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodePowerReading {
    /// 노드 이름
    pub node: String,
    /// 노드 상태의 전력 요약(원천·유휴·WoL — 바뀔 때만 쓰인다). 없으면 아직 모른다(옛 노드·원천 없음).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub summary: Option<NodePowerInfo>,
    /// 노드에 직접 물은 지금 W·원천마다 값·유휴·WoL 포트
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub live: Option<PowerLive>,
    /// 지금 값이 없는 까닭(전력을 모르는 옛 노드는 `unsupported`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub live_missing: Option<LiveMissing>,
}

/// 노드 전력: 노드 상태의 요약(원천·값 있는 원천·유휴 W·WoL 포트)과 노드에 직접 물은 지금 값(고른 원천의 W와 나이, BMC·
/// RAPL 같은 원천마다의 값, 유휴 W, WoL 포트). 원천 차례는 BMC Redfish → BMC IPMI → 호스트 안 IPMI → hwmon 전력계 → RAPL →
/// 모델이고, RAPL·모델은 `estimated`다. 지금 값을 묻지 못하면(전력을 모르는 옛 노드 포함) `live_missing`이다.
#[utoipa::path(get, path = "/nodes/{key}/power", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = NodePowerReading), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_node_power(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<NodePowerReading>, ApiError> {
    let node: Node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let (live, live_missing) = match Box::pin(read_live(&state, &node)).await {
        Ok(HardwareLive { power: Some(p), .. }) => (Some(p), None),
        Ok(_) => (None, Some(LiveMissing::Unsupported)),
        Err(missing) => (None, Some(missing)),
    };
    Ok(Json(NodePowerReading {
        node: node.name.clone(),
        summary: node.status.power.clone(),
        live,
        live_missing,
    }))
}

// ---------------------------------------------------------------------------------------------------------------
// 하드웨어 감시 설정(계획 82-5 §7.3) — `/nodes/{key}/hardware-settings`(admin)
// ---------------------------------------------------------------------------------------------------------------

/// 연결 시험의 노드 사이 RPC를 기다리는 시간(롤업 한 번 + 앞선 읽기가 자물쇠를 쥐고 있을 수 있다)
const TEST_TIMEOUT: Duration = Duration::from_secs(70);

/// 응답의 BMC 연결. 비밀번호 대신 있는지만 보인다.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BmcView {
    Redfish(RedfishFenceView),
    Ipmi(IpmiFenceView),
    /// 이 노드 펜싱 설정의 첫 Redfish·IPMI 방법(전원 권한이 있는 계정 — 읽기 전용 계정을 따로 두기를 권한다)
    FromFence {
        /// 지금 가져오는 방법의 종류(펜싱에 Redfish·IPMI 방법이 없으면 없음)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schema(nullable = false)]
        method: Option<FenceKind>,
    },
}

/// 응답의 하드웨어 감시 설정(비밀번호 없이)
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodeHardwareView {
    /// 노드 이름
    pub node: String,
    /// 저장된 설정의 리비전(없으면 둔 적 없음 — 기본값)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub bmc: Option<BmcView>,
    pub inband_ipmi: bool,
    pub smart: bool,
    pub ignore: Vec<String>,
    /// 전력 읽기 설정(계획 93-1 — 없으면 기본: 차례대로, 유휴는 배움)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub power: Option<PowerMeterConfig>,
}

fn settings_view(
    node: &Node,
    stored: Option<&NodeHardware>,
    fence: Option<&NodeFenceSpec>,
) -> NodeHardwareView {
    let default = NodeHardwareSpec::default();
    let spec = stored.map_or(&default, |s| &s.spec);
    let bmc = spec.bmc.as_ref().map(|b| match b {
        BmcConfig::Redfish(r) => BmcView::Redfish(RedfishFenceView::from(r.clone())),
        BmcConfig::Ipmi(i) => BmcView::Ipmi(IpmiFenceView::from(i.clone())),
        BmcConfig::FromFence => BmcView::FromFence {
            method: b.resolve(fence).map(|m| match m {
                Bmc::Redfish(_) => FenceKind::Redfish,
                Bmc::Ipmi(_) => FenceKind::Ipmi,
            }),
        },
    });
    NodeHardwareView {
        node: node.name.clone(),
        revision: stored.map(|s| s.revision),
        bmc,
        inband_ipmi: spec.inband_ipmi,
        smart: spec.smart,
        ignore: spec.ignore.clone(),
        power: spec.power.clone(),
    }
}

fn stored_settings(state: &AppState, node: &Node) -> Result<Option<NodeHardware>, ApiError> {
    Ok(state.cluster.get::<NodeHardwareSpec>(node.id)?)
}

fn stored_fence(state: &AppState, node: &Node) -> Result<Option<NodeFenceSpec>, ApiError> {
    Ok(state.cluster.get::<NodeFenceSpec>(node.id)?.map(|f| f.spec))
}

/// 하드웨어를 감시하는 노드(위트니스는 400)
fn watched(state: &AppState, key: &str) -> Result<Node, ApiError> {
    let node = lookup::<NodeSpec>(&state.cluster, key)?;
    if node.spec.witness {
        return Err(ApiError::bad_request(format!(
            "node {:?} is a witness; it does not watch hardware",
            node.name
        )));
    }
    Ok(node)
}

/// 저장·비교 전에 BMC 설정을 다듬는다(Redfish URL 앞뒤 공백, CA의 CRLF→LF와 앞뒤 공백). 선언형 `NodeHardware`의 정규화도
/// 이것을 쓴다(리뷰 2 — YAML 블록의 끝 줄바꿈이 대상 변경으로 보이지 않게).
pub(crate) fn tidy_bmc(bmc: &mut BmcConfig) {
    if let BmcConfig::Redfish(r) = bmc {
        r.url = r.url.trim().to_string();
        r.ca_pem = r
            .ca_pem
            .take()
            .map(|pem| pem.replace("\r\n", "\n").trim().to_string());
    }
}

/// 요청을 저장할 spec으로: 빈 비밀번호는 지우고, 빠진 비밀번호는 같은 종류·주소·사용자(Redfish는 CA·`insecure`까지)의
/// 저장된 BMC에서 가져온다. 종류·주소·사용자를 바꿨는데 저장된 비밀번호가 있었으면 400 — 저장된 비밀번호를 다른 BMC로
/// 보내지 않는다(펜싱과 같다, 리뷰 2: Redfish→IPMI처럼 종류만 바꿔도).
fn settings_of(
    mut spec: NodeHardwareSpec,
    stored: Option<&NodeHardwareSpec>,
) -> Result<NodeHardwareSpec, ApiError> {
    let as_method = |b: &BmcConfig| match b {
        BmcConfig::Redfish(r) => Some(FenceMethod::Redfish(r.clone())),
        BmcConfig::Ipmi(i) => Some(FenceMethod::Ipmi(i.clone())),
        BmcConfig::FromFence => None,
    };
    let old = stored.and_then(|s| s.bmc.as_ref()).and_then(as_method);
    if let Some(bmc) = spec.bmc.as_mut() {
        tidy_bmc(bmc);
        if let Some(new) = as_method(bmc) {
            let kept = old
                .as_ref()
                .filter(|o| crate::node_fence::same_target(&new, o))
                .map(|o| crate::node_fence::password_of(o).cloned());
            let changed = old
                .as_ref()
                .is_some_and(|o| crate::node_fence::password_of(o).is_some());
            let password = match bmc {
                BmcConfig::Redfish(r) => &mut r.password,
                BmcConfig::Ipmi(i) => &mut i.password,
                BmcConfig::FromFence => unreachable!("as_method gave a method"),
            };
            *password = match password.take() {
                Some(p) if p.is_empty() => None,
                Some(p) => Some(p),
                None => match kept {
                    Some(kept) => kept,
                    None if changed => {
                        return Err(ApiError::bad_request(
                            "bmc: password must be given again when the kind, address, port or user changes (redfish: url, user, ca_pem or insecure)",
                        ));
                    }
                    None => None,
                },
            };
        }
    }
    spec.ignore.sort();
    spec.ignore.dedup();
    spec.validate().map_err(ApiError::bad_request)?;
    Ok(spec)
}

/// 노드의 하드웨어 감시 설정(BMC 연결 — 비밀번호는 있는지만, 호스트 안 IPMI·SMART 켜기, 무시할 부품). 둔 적이 없으면
/// 기본값이다(`revision` 없음). admin만 읽는다.
#[utoipa::path(get, path = "/nodes/{key}/hardware-settings", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = NodeHardwareView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_hardware_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<NodeHardwareView>, ApiError> {
    state.authorize(&principal, Action::Read, NodeHardwareSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let stored = stored_settings(&state, &node)?;
    let fence = stored_fence(&state, &node)?;
    Ok(Json(settings_view(&node, stored.as_ref(), fence.as_ref())))
}

/// 노드의 하드웨어 감시 설정을 통째로 둔다. BMC는 `redfish`(URL·계정 — 읽기 전용 계정을 권한다), `ipmi`(IPMI over LAN),
/// `from_fence`(이 노드 펜싱 설정의 첫 Redfish·IPMI 방법 — 없으면 400)다. 비밀번호를 빼면 같은 종류·주소·사용자의 저장된
/// 값을 두고(바꾸면 다시 줘야 한다 — 400), 빈 글이면 지운다. 위트니스는 400, 모든 노드가 `hardware-health`를 알아야 한다
/// (409 `cluster_upgrading`). `power`(계획 93-1 — 원천 `auto|bmc|ipmi_inband|hwmon|rapl|model|none`, `idle_w`·`max_w`·
/// `rapl_overhead_w` 1~20,000 W, 유휴 < 최대)는 모든 노드가 `power-metrics`를 알아야 한다.
#[utoipa::path(put, path = "/nodes/{key}/hardware-settings", tag = "nodes",
    params(("key" = String, Path, description = "node id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = NodeHardwareSpec,
    responses((status = 200, body = NodeHardwareView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn put_hardware_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<NodeHardwareSpec>,
) -> Result<Json<NodeHardwareView>, ApiError> {
    state.authorize(&principal, Action::Write, NodeHardwareSpec::KIND)?;
    let expected = if_match(&headers)?;
    let node = watched(&state, &key)?;
    let old = stored_settings(&state, &node)?;
    let spec = settings_of(req, old.as_ref().map(|h| &h.spec))?;
    let fence = stored_fence(&state, &node)?;
    if let Some(b @ BmcConfig::FromFence) = &spec.bmc
        && b.resolve(fence.as_ref()).is_none()
    {
        return Err(ApiError::bad_request(format!(
            "bmc: from_fence needs an IPMI or Redfish power fencing method on node {:?}",
            node.name
        )));
    }
    require_feature(&state.cluster, HARDWARE_HEALTH)?;
    // 옛 노드는 `power` 칸이 든 설정을 풀지 못한다(`deny_unknown_fields`).
    if spec.power.is_some() {
        require_feature(&state.cluster, POWER_METRICS)?;
    }
    check_outlets(&state, &node, &spec)?;
    check_fenced_outlets(&state, &node, old.as_ref().map(|h| &h.spec), Some(&spec))?;
    match old {
        Some(old) => {
            if spec != old.spec {
                state
                    .cluster
                    .update_spec(old.id, expected, old.labels, &spec)
                    .await?;
            }
        }
        None => {
            let mut hw: NodeHardware = Resource::new(node.name.clone(), spec);
            hw.id = node.id;
            state.cluster.create(&hw).await?;
        }
    }
    let stored = stored_settings(&state, &node)?;
    Ok(Json(settings_view(&node, stored.as_ref(), fence.as_ref())))
}

/// PDU 콘센트 매핑(계획 123): 옛 노드는 모른다(`pdu-power`), PDU가 있어야 하고(400), 다른 노드의 콘센트면 409
/// `outlet_in_use`.
fn check_outlets(state: &AppState, node: &Node, spec: &NodeHardwareSpec) -> Result<(), ApiError> {
    let Some(power) = &spec.power else {
        return Ok(());
    };
    if power.outlets.is_empty() && power.source != orbivisor_types::power::PowerSourceSetting::Pdu {
        return Ok(());
    }
    require_feature(&state.cluster, orbivisor_types::node::PDU_POWER)?;
    let (_, pdus) = state.cluster.list::<orbivisor_types::pdu::PduSpec>()?;
    let (_, others) = state.cluster.list::<NodeHardwareSpec>()?;
    for o in &power.outlets {
        if !pdus.iter().any(|p| p.name == o.pdu) {
            return Err(ApiError::bad_request(format!(
                "power.outlets: pdu {:?} does not exist",
                o.pdu
            )));
        }
        if let Some(other) = others.iter().find(|h| {
            h.id != node.id && h.spec.power.as_ref().is_some_and(|p| p.outlets.contains(o))
        }) {
            return Err(ApiError::conflict(
                "outlet_in_use",
                format!("outlet {o} already powers node {:?}", other.name),
            ));
        }
    }
    Ok(())
}

/// 강제 차단의 `pdu` 방법이 쓰는 콘센트 매핑은 바꾸지 못한다(409 `outlets_in_fencing`, 계획 154): 바꾸면 방법과 매핑이 달라져
/// 강제 차단이 듣지 않는다.
fn check_fenced_outlets(
    state: &AppState,
    node: &Node,
    old: Option<&NodeHardwareSpec>,
    new: Option<&NodeHardwareSpec>,
) -> Result<(), ApiError> {
    let outlets = |spec: Option<&NodeHardwareSpec>| {
        let mut v = spec
            .and_then(|s| s.power.as_ref())
            .map(|p| p.outlets.clone())
            .unwrap_or_default();
        v.sort();
        v
    };
    if outlets(old) != outlets(new) && crate::node_fence::uses_pdu(state, node.id)? {
        return Err(ApiError::conflict(
            "outlets_in_fencing",
            format!(
                "power fencing of node {:?} switches these outlets; remove its pdu method first, then set it again for the new outlets",
                node.name
            ),
        ));
    }
    Ok(())
}

/// 노드의 하드웨어 감시 설정을 지운다(기본값으로 — BMC를 읽지 않는다). 없으면 404.
#[utoipa::path(delete, path = "/nodes/{key}/hardware-settings", tag = "nodes",
    params(("key" = String, Path, description = "node id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_hardware_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, NodeHardwareSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let Some(old) = stored_settings(&state, &node)? else {
        return Err(ApiError::not_found(format!(
            "node {:?} has no hardware settings",
            node.name
        )));
    };
    check_fenced_outlets(&state, &node, Some(&old.spec), None)?;
    state
        .cluster
        .delete::<NodeHardwareSpec>(node.id, if_match(&headers)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `hardware-settings/test`의 결과
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BmcTestResult {
    /// 노드 이름(읽은 것은 그 노드 자신이다)
    pub node: String,
    #[serde(flatten)]
    pub result: BmcTest,
}

/// 노드의 저장된 BMC 설정으로 한 번 읽는다(Redfish 롤업·전원, IPMI는 센서 목록). 읽는 것은 그 노드 자신이고(자기 BMC를
/// 관리망으로) 읽기 작업과 동시에 하지 않는다. 오류는 일반 이유만이다. 설정에 BMC가 없으면 404, 노드가 오프라인이면 409
/// `node_offline`, 하드웨어를 읽지 않는 노드면 409 `hardware_unsupported`, 노드가 답하지 않으면 502 `bmc_test_failed`.
#[utoipa::path(post, path = "/nodes/{key}/hardware-settings/test", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = BmcTestResult), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn test_hardware_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<BmcTestResult>, ApiError> {
    state.authorize(&principal, Action::Operate, NodeHardwareSpec::KIND)?;
    let node = watched(&state, &key)?;
    if stored_settings(&state, &node)?
        .and_then(|h| h.spec.bmc)
        .is_none()
    {
        return Err(ApiError::not_found(format!(
            "node {:?} has no BMC settings",
            node.name
        )));
    }
    let unsupported = || {
        ApiError::conflict(
            "hardware_unsupported",
            format!("node {:?} does not watch its hardware", node.name),
        )
    };
    let failed = |e: String| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "bmc_test_failed",
            format!("node {:?} could not test its BMC: {e}", node.name),
        )
    };
    let result = if node.id == state.node {
        let source = state.hardware.clone().ok_or_else(unsupported)?;
        tokio::time::timeout(TEST_TIMEOUT, source.test_bmc())
            .await
            .map_err(|_| failed("timed out".into()))?
            .map_err(failed)?
    } else {
        if !node.status.online {
            return Err(ApiError::conflict(
                "node_offline",
                format!("node {:?} is offline", node.name),
            ));
        }
        let addr = state
            .cluster
            .members()
            .addr(NodeId(node.id))
            .map(str::to_string);
        let (Some(peers), Some(addr)) = (&state.peers, addr) else {
            return Err(failed("no link to the node".into()));
        };
        tokio::time::timeout(
            TEST_TIMEOUT,
            peers.test_bmc(NodeId(node.id), &addr, TEST_TIMEOUT),
        )
        .await
        .map_err(|_| failed("timed out".into()))?
        .map_err(|s| failed(s.message().to_string()))?
        .ok_or_else(unsupported)?
    };
    Ok(Json(BmcTestResult {
        node: node.name.clone(),
        result,
    }))
}

/// 노드를 지울 때 그 하드웨어 감시 설정도 지운다(없으면 아무것도 쓰지 않는다 — 옛 노드가 이 종류를 풀지 못한다).
pub(crate) async fn delete_with_node(state: &AppState, node: &Node) -> Result<(), ApiError> {
    if stored_settings(state, node)?.is_some() {
        match state
            .cluster
            .delete::<NodeHardwareSpec>(node.id, None)
            .await
        {
            Ok(_) | Err(orbivisor_cluster::ClusterError::Rejected(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
