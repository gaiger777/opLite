//! 스마트 랙 PDU(계획 123): SNMP(v3 authPriv, 레거시 v2c)·Redfish 클라이언트, 제조사 프로필, 리더 폴러([`poller`]), 깨우기·대기의
//! 콘센트 켜기·끄기([`switch_node`]). API는 `crate::pdus`.
//!
//! PDU마다 자물쇠 하나([`PduMemory::lock`])로 폴러·시험·제어가 한 번에 하나씩 묻는다(PDU 부하). 시험·지문은 주소마다 5초에 한
//! 번([`PduMemory::allow`]).

pub mod fence;
pub mod poller;
pub mod redfish;
pub mod snmp;
pub mod vendors;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orbivisor_types::dpm::NodePowerSpec;
use orbivisor_types::node::Node;
use orbivisor_types::node_hardware::NodeHardwareSpec;
use orbivisor_types::pdu::{Pdu, PduProtocol, PduSpec, PduVendor, SnmpVersion};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use self::snmp::{Credentials, SnmpClient, Value, oid};
use crate::audit::system_entry;
use crate::state::AppState;

/// PDU 한 회차(또는 시험) 전체의 시간 제한
pub const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// 시험·지문을 다시 받기까지
pub const TEST_SPACING: Duration = Duration::from_secs(5);
/// 대기·깨우기 잠금 확인의 아래 한계(W)
pub const INTERLOCK_MIN_W: f64 = 40.0;
/// 잠금 확인의 위 한계(W) — 대기 W를 크게 적어도 가볍게 도는 서버를 끄지 않게
pub const INTERLOCK_MAX_W: f64 = 100.0;
/// PDU 잠금(다른 회차·켜고 끄기)을 기다리는 한계
const LOCK_WAIT: Duration = Duration::from_secs(60);

/// 콘센트 하나를 읽은 것
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct OutletReading {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub name: Option<String>,
    /// 실효 전력(W)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub watts: Option<f64>,
    /// 누적 전력량(Wh — PDU 카운터 그대로)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub energy_wh: Option<f64>,
    /// 켜짐(모르면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub on: Option<bool>,
}

/// PDU 한 번 읽은 것
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct PduReading {
    /// 쓴 프로필(`auto`가 찾은 것, Redfish면 `redfish`)
    pub vendor: PduVendor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub model: Option<String>,
    pub outlets: Vec<OutletReading>,
    /// 입력 합 W(참고 — 노드에 나누지 않는다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub inlet_w: Option<f64>,
    /// 에너지 카운터가 감기는 값(Wh)
    #[serde(skip)]
    pub energy_wrap_wh: Option<f64>,
    /// 에너지 카운터 한 눈금(Wh)
    #[serde(skip)]
    pub energy_resolution_wh: f64,
}

/// SNMP PDU 하나(프로필·Raritan 소수 자리·APC 제어 표 행을 기억)
pub struct SnmpPdu {
    client: SnmpClient,
    vendor: PduVendor,
    extra: Option<Vec<i64>>,
}

/// PDU 하나로 가는 클라이언트
pub enum PduClient {
    Snmp(Box<SnmpPdu>),
    Redfish(redfish::RedfishPdu),
}

impl std::fmt::Debug for PduClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PduClient::Snmp(s) => f.debug_tuple("Snmp").field(&s.vendor).finish(),
            PduClient::Redfish(r) => f.debug_tuple("Redfish").field(r).finish(),
        }
    }
}

fn snmp_credentials(spec: &PduSpec, control: bool) -> Result<Credentials, String> {
    let c = if control {
        spec.control
            .as_ref()
            .ok_or("the PDU has no control credential")?
    } else {
        &spec.read
    };
    let password = c.password.clone().ok_or("the PDU password is missing")?;
    Ok(match spec.snmp_version {
        SnmpVersion::V2c => Credentials::V2c {
            community: password,
        },
        SnmpVersion::V3 => Credentials::V3 {
            user: c.user.clone(),
            auth: spec.auth,
            auth_password: password,
            priv_password: c
                .priv_password
                .clone()
                .ok_or("the PDU privacy password is missing")?,
        },
    })
}

impl PduClient {
    /// 저장한 설정으로(`control`이면 쓰기 자격 증명으로)
    pub fn new(spec: &PduSpec, control: bool) -> Result<Self, String> {
        let (host, port) = spec.host_port()?;
        Ok(match spec.protocol {
            PduProtocol::Snmp => PduClient::Snmp(Box::new(SnmpPdu {
                client: SnmpClient::new(&host, port, snmp_credentials(spec, control)?),
                vendor: spec.vendor,
                extra: None,
            })),
            PduProtocol::Redfish => {
                let c = if control {
                    spec.control
                        .as_ref()
                        .ok_or("the PDU has no control credential")?
                } else {
                    &spec.read
                };
                PduClient::Redfish(redfish::RedfishPdu::new(
                    &host,
                    port,
                    spec.fingerprint.as_deref().unwrap_or_default(),
                    &c.user,
                    c.password.as_deref().unwrap_or_default(),
                    spec.rack_pdu.as_deref(),
                ))
            }
        })
    }

    /// 시험이 SNMP 기다림을 줄인다.
    pub fn with_snmp_timeout(self, timeout: Duration) -> Self {
        match self {
            PduClient::Snmp(mut s) => {
                s.client = s.client.with_timeout(timeout);
                PduClient::Snmp(s)
            }
            other => other,
        }
    }

    /// 모든 콘센트를 한 회차로 읽는다(`wanted`는 Redfish가 확장을 모를 때만 쓴다).
    pub async fn read(&mut self, wanted: &[String]) -> Result<PduReading, String> {
        match tokio::time::timeout(READ_TIMEOUT, self.read_inner(wanted)).await {
            Ok(r) => r,
            Err(_) => Err("timed out".into()),
        }
    }

    async fn read_inner(&mut self, wanted: &[String]) -> Result<PduReading, String> {
        match self {
            PduClient::Redfish(r) => {
                let got = r.read(wanted).await?;
                Ok(PduReading {
                    vendor: PduVendor::Redfish,
                    model: got.model,
                    outlets: got.outlets,
                    inlet_w: got.inlet_w,
                    energy_wrap_wh: None,
                    energy_resolution_wh: 1.0,
                })
            }
            PduClient::Snmp(s) => {
                let sys = s
                    .client
                    .get(&[oid(vendors::SYS_DESCR), oid(vendors::SYS_OBJECT_ID)])
                    .await
                    .map_err(|e| e.0)?;
                let model = sys
                    .first()
                    .and_then(|(_, v)| v.as_text())
                    .map(|t| t.chars().take(64).collect::<String>())
                    .filter(|t| !t.is_empty());
                let vendor = match s.vendor {
                    PduVendor::Auto => {
                        let found = sys.get(1).and_then(|(_, v)| match v {
                            Value::Oid(o) => Some(o.clone()),
                            _ => None,
                        });
                        found
                            .as_deref()
                            .and_then(vendors::detect)
                            .ok_or_else(|| match found {
                                Some(o) => format!(
                                    "unknown vendor (sysObjectID {}); set the vendor",
                                    snmp::oid_text(&o)
                                ),
                                None => "unknown vendor; set the vendor".into(),
                            })?
                    }
                    v => v,
                };
                let gets = vendors::extra_gets(vendor);
                if s.extra.is_none() {
                    let values = if gets.is_empty() {
                        Vec::new()
                    } else {
                        s.client
                            .get(&gets)
                            .await
                            .map_err(|e| e.0)?
                            .into_iter()
                            .map(|(_, v)| v.as_i64().unwrap_or(0))
                            .collect()
                    };
                    s.extra = Some(values);
                }
                let extra = s.extra.clone().unwrap_or_default();
                let rows = s
                    .client
                    .walk(&vendors::columns(vendor))
                    .await
                    .map_err(|e| e.0)?;
                let (outlets, inlet_w) = vendors::parse(vendor, &rows, &extra);
                let digits: Vec<u32> = extra.iter().map(|d| (*d).clamp(0, 6) as u32).collect();
                Ok(PduReading {
                    vendor,
                    model,
                    outlets,
                    inlet_w,
                    energy_wrap_wh: vendors::energy_wrap_wh(vendor),
                    energy_resolution_wh: vendors::energy_resolution_wh(vendor, &digits),
                })
            }
        }
    }

    /// 콘센트 하나를 켜거나 끈다(쓰기 자격 증명으로 만든 클라이언트).
    pub async fn switch(&mut self, outlet: &str, on: bool) -> Result<(), String> {
        tokio::time::timeout(READ_TIMEOUT, self.switch_inner(outlet, on))
            .await
            .unwrap_or_else(|_| Err("timed out".into()))
    }

    async fn switch_inner(&mut self, outlet: &str, on: bool) -> Result<(), String> {
        match self {
            PduClient::Redfish(r) => r.switch(outlet, on).await,
            PduClient::Snmp(s) => {
                let vendor = match s.vendor {
                    PduVendor::Auto => {
                        let sys = s
                            .client
                            .get(&[oid(vendors::SYS_OBJECT_ID)])
                            .await
                            .map_err(|e| e.0)?;
                        sys.first()
                            .and_then(|(_, v)| match v {
                                Value::Oid(o) => vendors::detect(o),
                                _ => None,
                            })
                            .ok_or("unknown vendor; set the vendor")?
                    }
                    v => v,
                };
                let apc_row = if vendor == PduVendor::Apc {
                    let rows = s
                        .client
                        .walk(&[vendors::apc_control_numbers()])
                        .await
                        .map_err(|e| e.0)?;
                    rows.first().and_then(|col| {
                        col.iter()
                            .find(|(_, v)| {
                                v.as_i64().map(|n| n.to_string()).as_deref() == Some(outlet)
                            })
                            .map(|(s, _)| s.clone())
                    })
                } else {
                    None
                };
                let (o, v) = vendors::switch_target(vendor, outlet, on, apc_row.as_deref())?;
                s.client.set(&o, v).await.map_err(|e| e.0)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 노드 메모리(AppState)

/// 리더의 마지막 읽기(API 보기·Prometheus)
#[derive(Debug, Clone, Default)]
pub struct Board {
    /// PDU id → (이름, 읽은 것, 읽은 때 유닉스 초)
    pub readings: BTreeMap<Uuid, (String, PduReading, u64)>,
    /// PDU id → 마지막 회차 성공
    pub up: BTreeMap<Uuid, (String, bool)>,
    /// 노드 이름 → 카운터로 센 kWh(이 리더가 센 것부터)
    pub energy_kwh: BTreeMap<String, f64>,
}

/// PDU 자물쇠·시험 속도 제한·리더 게시판
pub struct PduMemory {
    locks: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
    limits: Mutex<HashMap<String, Instant>>,
    pub board: Mutex<Board>,
    /// 깨우기에서 끄고 켜기 사이(기본 5초 — 시험이 줄인다)
    pub cycle_wait: Duration,
    /// SNMP 요청 하나의 시간(기본 3초 — 시험이 줄인다)
    pub snmp_timeout: Duration,
}

impl Default for PduMemory {
    fn default() -> Self {
        Self {
            locks: Mutex::default(),
            limits: Mutex::default(),
            board: Mutex::default(),
            cycle_wait: Duration::from_secs(5),
            snmp_timeout: snmp::REQUEST_TIMEOUT,
        }
    }
}

impl PduMemory {
    /// PDU 하나의 자물쇠
    pub fn lock(&self, pdu: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        self.locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(pdu)
            .or_default()
            .clone()
    }

    /// `key`(PDU id·주소)를 지금 다시 해도 되나(5초에 한 번)
    pub fn allow(&self, key: &str) -> bool {
        let mut limits = self.limits.lock().unwrap_or_else(|e| e.into_inner());
        limits.retain(|_, at| at.elapsed() < TEST_SPACING);
        if limits.contains_key(key) {
            return false;
        }
        limits.insert(key.to_string(), Instant::now());
        true
    }

    pub fn client(&self, spec: &PduSpec, control: bool) -> Result<PduClient, String> {
        Ok(PduClient::new(spec, control)?.with_snmp_timeout(self.snmp_timeout))
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 콘센트 켜기·끄기(깨우기 방법 `pdu`, 설계 §8)

/// 대기·깨우기에서 할 일
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutletAction {
    /// 대기에 들어갈 때 끈다
    Cut,
    /// 깨운다: 끄고 기다린 뒤 켠다(이미 꺼졌으면 끄기는 아무 일도 하지 않는다 — AC 복구로 켜짐)
    Wake,
}

/// 노드에 매핑한 콘센트를 PDU별로
pub fn node_outlets(state: &AppState, node: Uuid) -> Result<Vec<(Pdu, Vec<String>)>, String> {
    let hw = state
        .cluster
        .get::<NodeHardwareSpec>(node)
        .map_err(|e| e.to_string())?;
    let outlets = hw
        .and_then(|h| h.spec.power)
        .map(|p| p.outlets)
        .unwrap_or_default();
    if outlets.is_empty() {
        return Err("the node has no PDU outlets".into());
    }
    let mut groups: Vec<(Pdu, Vec<String>)> = Vec::new();
    for o in outlets {
        let pdu = state
            .cluster
            .get_by_name::<PduSpec>(&o.pdu)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("PDU {} does not exist", o.pdu))?;
        match groups.iter_mut().find(|(p, _)| p.id == pdu.id) {
            Some((_, ids)) => ids.push(o.outlet),
            None => groups.push((pdu, vec![o.outlet])),
        }
    }
    // 잠금을 늘 같은 차례로 잡게(이중 전원 노드 둘이 PDU 둘을 거꾸로 매핑해도 서로 기다리지 않음)
    groups.sort_by_key(|(p, _)| p.id);
    Ok(groups)
}

/// 깨우기 방법 `pdu`를 쓸 수 있나(콘센트가 있고 그 PDU 모두에 제어 자격 증명이 있다)
pub fn can_switch(state: &AppState, node: Uuid) -> Result<(), String> {
    for (pdu, _) in node_outlets(state, node)? {
        if pdu.spec.control.is_none() {
            return Err(format!(
                "PDU {} has no control credential; give it a write account first",
                pdu.name
            ));
        }
    }
    Ok(())
}

/// 대기·깨우기의 콘센트 일(설계 §8): 잠금 확인(노드가 오프라인이고, 매핑한 콘센트 W 합이 `max(2 × 대기 W, 40 W)`(100 W까지)
/// 아래 — 서버가 정말 꺼졌다) 뒤 끄기(`Cut`) 또는 끄고 기다린 뒤 켜기(`Wake`). 모든 켜기·끄기 시도는 성공·실패 모두 감사
/// `pdu.outlet`. `by`는 감사 글의 `dpm`·`manual`.
pub async fn switch_node(
    state: &AppState,
    node: &Node,
    action: OutletAction,
    by: &str,
) -> Result<(), String> {
    let groups = node_outlets(state, node.id)?;
    // 늘 새로 읽은 노드 상태로: 온라인 노드(깨우기 실패로 남았지만 실제로 켜진 노드 등)의 전원은 끊지 않는다.
    let online = state
        .cluster
        .get::<orbivisor_types::node::NodeSpec>(node.id)
        .ok()
        .flatten()
        .is_none_or(|n| n.status.online);
    if online {
        return Err(format!(
            "node {} is online — not switching its outlets",
            node.name
        ));
    }
    let standby_w = state
        .cluster
        .get::<NodePowerSpec>(node.id)
        .ok()
        .flatten()
        .and_then(|p| p.spec.standby_w)
        .unwrap_or(0.0);
    let limit = (2.0 * f64::from(standby_w)).clamp(INTERLOCK_MIN_W, INTERLOCK_MAX_W);
    // 잠금 확인: 읽기 자격 증명으로 한 번 읽는다.
    let mut total = 0.0;
    let mut locks = Vec::new();
    for (pdu, ids) in &groups {
        if pdu.spec.control.is_none() {
            return Err(format!("PDU {} has no control credential", pdu.name));
        }
        let lock = state.pdu.lock(pdu.id);
        let guard = tokio::time::timeout(LOCK_WAIT, lock.clone().lock_owned())
            .await
            .map_err(|_| format!("PDU {} is busy", pdu.name))?;
        locks.push(guard);
        let reading = state
            .pdu
            .client(&pdu.spec, false)?
            .read(ids)
            .await
            .map_err(|e| format!("cannot read PDU {} before switching: {e}", pdu.name))?;
        for id in ids {
            let w = reading
                .outlets
                .iter()
                .find(|o| &o.id == id)
                .and_then(|o| o.watts)
                .ok_or_else(|| format!("PDU {} has no reading for outlet {id}", pdu.name))?;
            total += w;
        }
    }
    if total > limit {
        return Err(format!(
            "the outlets draw {total:.0} W (more than {limit:.0} W) — not switching them; is the node still on, or is the outlet mapping wrong?"
        ));
    }
    let audit = |pdu: &str, outlet: &str, what: &str| {
        state.audit.record(system_entry(
            "pdu.outlet",
            orbivisor_types::audit::AuditTarget {
                kind: "nodes".into(),
                key: node.name.clone(),
            },
            format!("{by}: {pdu}/{outlet} {what} (node {})", node.name),
        ));
    };
    for (pdu, ids) in &groups {
        let mut client = state.pdu.client(&pdu.spec, true)?;
        for id in ids {
            if let Err(e) = client.switch(id, false).await {
                audit(&pdu.name, id, &format!("off failed ({e})"));
                return Err(format!("cannot switch off {}/{id}: {e}", pdu.name));
            }
            audit(&pdu.name, id, "off");
        }
    }
    if action == OutletAction::Wake {
        tokio::time::sleep(state.pdu.cycle_wait).await;
        for (pdu, ids) in &groups {
            let mut client = state.pdu.client(&pdu.spec, true)?;
            for id in ids {
                if let Err(e) = client.switch(id, true).await {
                    audit(&pdu.name, id, &format!("on failed ({e})"));
                    return Err(format!("cannot switch on {}/{id}: {e}", pdu.name));
                }
                audit(&pdu.name, id, "on");
            }
        }
    }
    drop(locks);
    Ok(())
}
