//! DPM — 한가할 때 노드를 비워 끄고(대기) 필요하면 깨우기(계획 93 §8~§11). 이 파일은 순수한 몫만 둔다:
//!
//! - 종류 `NodePower`(노드마다 하나, id·이름 = 노드 — `NodeSpec`이 `deny_unknown_fields`라 `NodeFence`·`NodeHardware`처럼 따로
//!   둔다): spec은 관리자가 쓰는 깨우기 방법·DPM 넣기/빼기·대기 전력, status는 리더의 전원 관리자만 쓰는 단계(§8.2).
//! - 설정 `SettingsSpec.energy.dpm`([`DpmSettings`], §9.4) — 기본값과 같은 칸은 쓰지 않는다.
//! - 판단 [`plan`](§9·§10): 리더의 `PowerManager`(93-6)가 모은 입력([`DpmInputs`])만 보고 끄기 하나·깨우기 여럿·단계 옮김과
//!   노드마다 후보가 아닌 까닭을 고른다. 같은 입력이면 같은 계획·같은 거절 코드다(결정적). 값싼 규칙을 먼저 보고, 지난 후보만
//!   시뮬레이션 닫힘(`simulate_off`)을 부른다.
//! - 단계 옮김 [`advance`](시간 넘김 10분·15분·방법마다 5분, 손 유지보수 섞임).
//! - Wake-on-LAN 매직 패킷 [`magic_packet`]과 보낼 노드 고르기 [`wake_sender`](§11.2).
//!
//! 안전 규칙 표(설계 §10)는 [`DpmRefusal`]이 그대로 옮긴다 — 규칙 번호는 [`DpmRefusal::rule`].

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::backup_job::Weekday;
use crate::fence::Power;
use crate::node::NodeInterface;
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::simulate::ReadinessLevel;

pub type NodePower = Resource<NodePowerSpec, NodePowerStatus>;

/// 깨우기 방법 수의 상한
pub const MAX_WAKE_METHODS: usize = 3;
/// `status.cycles`에 남기는 최근 대기 수
pub const MAX_CYCLES: usize = 50;
/// 명령 방법 한 줄의 최대 길이(바이트)
pub const MAX_COMMAND_LEN: usize = 1024;
/// 인터페이스 이름의 최대 길이(리눅스 `IFNAMSIZ` − 1)
pub const MAX_IFACE_LEN: usize = 15;
/// 대기 전력 설정의 상한(W)
pub const MAX_STANDBY_W: f32 = 200.0;
/// `powering_off`에서 꺼지기를 기다리는 시간(초)
pub const POWER_OFF_TIMEOUT_SECS: u64 = 600;
/// 깨우기 전체를 기다리는 시간(초) — 넘으면 `wake_failed`
pub const WAKE_TIMEOUT_SECS: u64 = 900;
/// 깨우기 방법 하나를 기다리는 시간(초) — 넘으면 다음 방법
pub const WAKE_METHOD_SECS: u64 = 300;
/// 깨우기 실패를 "최근"으로 보는 시간(초, 규칙 7)
pub const RECENT_WAKE_FAILURE_SECS: u64 = 86_400;
/// 대기 노드를 끈 뒤에도 남아야 하는 살아 있는 비투표 구성원 수(규칙 3). 설계 §10 글은 `STANDBY_LEARNERS`(2)이지만 §9.2-8
/// ("투표 멤버 수 + 1")·93-8 `dpm-it`(opld 다섯·투표 셋에서 learner 하나를 끔)와 맞추어 1로 둔다 — 죽은 투표 멤버를 바꿀 후보
/// 하나는 늘 남는다(나머지는 `VoterKeeper`가 관찰 노드에서 올린다).
pub const MIN_SPARE_MEMBERS: usize = 1;

// ---------------------------------------------------------------------------------------------------------------------
// 종류 NodePower

/// 노드 하나의 전원 관리 설정(설계 §8.1)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodePowerSpec {
    /// 깨우기 방법(1~3, 앞에서부터 차례로)
    pub wake: Vec<WakeMethod>,
    /// `auto`면 조건이 맞을 때 끄기 후보, `exclude`면 DPM이 끄지 않는다.
    #[serde(default, skip_serializing_if = "is_default")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub dpm: DpmMembership,
    /// 대기 중 전력(W, 0~200). 없으면 0으로 본다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub standby_w: Option<f32>,
}

impl ResourceSpec for NodePowerSpec {
    const KIND: Kind = Kind::NodePower;
    type Status = NodePowerStatus;
}

/// 깨우기 방법 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WakeMethod {
    /// Wake-on-LAN: 같은 브로드캐스트 영역의 켜진 노드가 매직 패킷을 보낸다(§11.2).
    Wol {
        /// `aa:bb:cc:dd:ee:ff`(`-`도 받음)
        mac: String,
        /// 대기에 들어갈 때 WoL을 켤 이 노드의 포트(없으면 MAC으로 찾음)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        iface: Option<String>,
    },
    /// `NodeHardware.bmc`(또는 펜싱 첫 방법)로 power on
    Bmc,
    /// 리더 노드에서 `/bin/sh -c`(펜싱 명령 방법과 같은 환경 변수)
    Command {
        /// 켜기. 0이 아닌 종료는 실패다.
        on: String,
        /// 첫 줄에 `on`이나 `off`를 찍는다.
        status: String,
    },
    /// 이 노드의 스마트 PDU 콘센트를 켠다(계획 123 — 대기에 들어갈 때 끈다). 매핑한 PDU 모두에 제어 자격 증명이 있어야 한다.
    Pdu,
}

impl WakeMethod {
    pub fn kind(&self) -> WakeKind {
        match self {
            WakeMethod::Wol { .. } => WakeKind::Wol,
            WakeMethod::Bmc => WakeKind::Bmc,
            WakeMethod::Command { .. } => WakeKind::Command,
            WakeMethod::Pdu => WakeKind::Pdu,
        }
    }
}

/// 깨우기 방법의 종류(기록·계획에 쓴다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WakeKind {
    Wol,
    Bmc,
    Command,
    /// 스마트 PDU 콘센트(계획 123)
    Pdu,
}

/// DPM 넣기/빼기
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DpmMembership {
    /// 조건이 맞으면 끄기 후보
    #[default]
    Auto,
    /// 절대 끄지 않음(대기 중이면 깨움)
    Exclude,
}

/// `NodePowerSpec` 검사 오류
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NodePowerError {
    #[error("wake: give 1-{MAX_WAKE_METHODS} methods")]
    Methods,
    #[error(
        "wake method {0}: mac must be six hex pairs like 3c:ec:ef:12:34:56 (not all zero or broadcast)"
    )]
    Mac(usize),
    #[error(
        "wake method {0}: iface must be 1-{MAX_IFACE_LEN} characters without spaces, '/' or control characters"
    )]
    Iface(usize),
    #[error("wake method {0}: {1} must be 1-{MAX_COMMAND_LEN} bytes without control characters")]
    Command(usize, &'static str),
    #[error("wake method {0} repeats method {1}")]
    Duplicate(usize, usize),
    #[error("standby_w must be between 0 and {MAX_STANDBY_W}")]
    StandbyW,
}

impl NodePowerSpec {
    /// 형식만 본다(노드·BMC 설정이 있는지는 API가 본다). 방법 번호는 1부터다.
    pub fn validate(&self) -> Result<(), NodePowerError> {
        if self.wake.is_empty() || self.wake.len() > MAX_WAKE_METHODS {
            return Err(NodePowerError::Methods);
        }
        for (i, m) in self.wake.iter().enumerate() {
            let n = i + 1;
            match m {
                WakeMethod::Wol { mac, iface } => {
                    parse_mac(mac).ok_or(NodePowerError::Mac(n))?;
                    if let Some(iface) = iface {
                        let ok = (1..=MAX_IFACE_LEN).contains(&iface.len())
                            && !iface
                                .chars()
                                .any(|c| c.is_whitespace() || c.is_control() || c == '/');
                        if !ok {
                            return Err(NodePowerError::Iface(n));
                        }
                    }
                }
                WakeMethod::Bmc | WakeMethod::Pdu => {}
                WakeMethod::Command { on, status } => {
                    command(n, "on", on)?;
                    command(n, "status", status)?;
                }
            }
            if let Some(j) = self.wake[..i].iter().position(|o| same_method(o, m)) {
                return Err(NodePowerError::Duplicate(n, j + 1));
            }
        }
        if let Some(w) = self.standby_w
            && !(w.is_finite() && (0.0..=MAX_STANDBY_W).contains(&w))
        {
            return Err(NodePowerError::StandbyW);
        }
        Ok(())
    }
}

fn command(n: usize, field: &'static str, value: &str) -> Result<(), NodePowerError> {
    let ok = !value.trim().is_empty()
        && value.len() <= MAX_COMMAND_LEN
        && !value.chars().any(char::is_control);
    ok.then_some(()).ok_or(NodePowerError::Command(n, field))
}

/// 같은 길을 두 번 적었나: BMC 둘, 같은 MAC의 WoL 둘, 같은 켜기 명령 둘
fn same_method(a: &WakeMethod, b: &WakeMethod) -> bool {
    match (a, b) {
        (WakeMethod::Bmc, WakeMethod::Bmc) | (WakeMethod::Pdu, WakeMethod::Pdu) => true,
        (WakeMethod::Wol { mac: x, .. }, WakeMethod::Wol { mac: y, .. }) => {
            parse_mac(x).is_some() && parse_mac(x) == parse_mac(y)
        }
        (WakeMethod::Command { on: x, .. }, WakeMethod::Command { on: y, .. }) => {
            x.trim() == y.trim()
        }
        _ => false,
    }
}

/// MAC `aa:bb:cc:dd:ee:ff`(또는 `-`, 대소문자 무관)을 바이트로. 모두 0·모두 FF·멀티캐스트 비트는 받지 않는다.
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let sep = if text.contains('-') { '-' } else { ':' };
    let parts: Vec<&str> = text.split(sep).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut mac = [0u8; 6];
    for (b, p) in mac.iter_mut().zip(&parts) {
        if p.len() != 2 || !p.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        *b = u8::from_str_radix(p, 16).ok()?;
    }
    let ok = mac != [0; 6] && mac != [0xff; 6] && mac[0] & 1 == 0;
    ok.then_some(mac)
}

/// 노드 하나의 전원 단계와 기록(설계 §8.1 — 리더의 전원 관리자만 쓴다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodePowerStatus {
    pub phase: PowerPhase,
    /// 이 단계에 들어온 때(유닉스 초, 처음이면 0)
    #[serde(skip_serializing_if = "is_default")]
    pub since: u64,
    /// 이 단계로 보낸 쪽
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub by: Option<PowerBy>,
    /// 이 단계의 Task(`node-drain`·`node-standby`·`node-wake`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub task: Option<Uuid>,
    /// 유지보수를 전원 관리가 켰다(깨어나면 푼다). 이미 유지보수였으면 false.
    #[serde(skip_serializing_if = "is_default")]
    pub maintenance_by_power: bool,
    /// 깨우기 시험을 지난 기록(§11.4). 깨우기 방법을 바꾸면 지운다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub wake_verified: Option<WakeVerified>,
    /// `waking`에서 지금 쓰는 방법(`spec.wake`의 0부터 번호)과 그 방법을 시작한 때
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub wake_try: Option<WakeTry>,
    /// 마지막으로 깨우기에 실패한 때(규칙 7 — 하루 안이면 끄지 않음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub wake_failed_at: Option<u64>,
    /// 최근 대기(오래된 것부터, [`MAX_CYCLES`]개까지)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cycles: Vec<PowerCycle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_error: Option<String>,
    /// 깨우기 시험(`power-test`, §11.4) 중: 대기에 들어간 뒤 이만큼(초) 지나면 깨운다. 깨어나거나 실패하거나 되돌아가면 지운다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub test_wake_after_secs: Option<u32>,
}

/// 단계(설계 §8.2)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PowerPhase {
    #[default]
    Active,
    /// 유지보수 + `node-drain`
    Evacuating,
    /// `node-standby`(OS 정상 종료)를 기다림
    PoweringOff,
    Standby,
    Waking,
    /// 15분 넘게 깨어나지 않음(손으로 풀 때까지 다시 고르지 않음)
    WakeFailed,
}

impl PowerPhase {
    /// 끄기·깨우기가 진행 중(클러스터에 바뀜은 한 번에 하나)
    pub fn in_transition(self) -> bool {
        matches!(self, Self::Evacuating | Self::PoweringOff | Self::Waking)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PowerBy {
    Dpm,
    Manual,
}

/// 깨우기 시험을 지난 기록
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WakeVerified {
    pub method: WakeKind,
    /// 깨어난 때(유닉스 초)
    pub at: u64,
    /// 깨우기 시작부터 깨어나기까지(초)
    pub secs: u32,
}

/// `waking`에서 쓰는 방법
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WakeTry {
    /// `spec.wake`의 번호(0부터)
    pub index: u8,
    /// 이 방법을 시작한 때(유닉스 초)
    pub at: u64,
}

/// 대기 한 번
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PowerCycle {
    /// 대기에 들어간 때(유닉스 초)
    pub off_at: u64,
    /// 깨어난 때(아직 대기면 없다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub on_at: Option<u64>,
    /// 깨운 방법
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub method: Option<WakeKind>,
    /// 아낀 Wh(대기 시간 × (유휴 W − 대기 W), 93-6이 셈)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub saved_wh: Option<u64>,
}

impl NodePowerStatus {
    /// 마지막으로 깨어난 때
    pub fn last_on_at(&self) -> Option<u64> {
        self.cycles.iter().rev().find_map(|c| c.on_at)
    }

    /// `now` 앞 24시간 안에 대기에 들어간 수
    pub fn cycles_since(&self, since: u64) -> usize {
        self.cycles.iter().filter(|c| c.off_at >= since).count()
    }

    fn push_cycle(&mut self, cycle: PowerCycle) {
        self.cycles.push(cycle);
        let over = self.cycles.len().saturating_sub(MAX_CYCLES);
        self.cycles.drain(..over);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 설정

/// DPM 모드(최적 배치 `placement.mode`와 같은 이름)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DpmMode {
    /// 끄지 않는다(대기 노드는 모두 깨움 — 주인 물음 10)
    #[default]
    Off,
    /// 계획을 게시판에 올리고 사람이 적용(HA 대비 깨우기는 `auto_wake_for_ha`면 스스로)
    Recommend,
    /// 스스로 한다
    Auto,
}

pub const DEFAULT_TARGET_LOW_PCT: u8 = 45;
pub const DEFAULT_TARGET_HIGH_PCT: u8 = 81;
pub const DEFAULT_OFF_WINDOW_MINS: u16 = 40;
pub const DEFAULT_ON_WINDOW_MINS: u16 = 5;
pub const DEFAULT_LOOKAHEAD_HOURS: u8 = 2;
pub const DEFAULT_MIN_ON_HOSTS: u8 = 3;
pub const DEFAULT_OFF_COOLDOWN_MINS: u16 = 30;
pub const DEFAULT_MIN_ON_MINS: u16 = 60;
pub const DEFAULT_MAX_CYCLES_PER_DAY: u8 = 2;
/// 끄기 허용 창 수의 상한
pub const MAX_WINDOWS: usize = 16;

/// `SettingsSpec.energy.dpm`(설계 §9.4). 기본값과 같은 칸은 쓰지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DpmSettings {
    #[serde(default, skip_serializing_if = "is_default")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mode: DpmMode,
    /// 낮음 문턱(%, 20~95) — 모든 켜진 노드가 이 아래로 `off_window_mins` 이어지면 끄기를 본다.
    #[serde(default = "d_low", skip_serializing_if = "is_d_low")]
    #[cfg_attr(feature = "openapi", schema(default = 45, minimum = 20, maximum = 95))]
    pub target_low_pct: u8,
    /// 높음 문턱(%, 20~95, 낮음 + 10 이상) — 넘는 노드가 `on_window_mins` 이어지면 깨움
    #[serde(default = "d_high", skip_serializing_if = "is_d_high")]
    #[cfg_attr(feature = "openapi", schema(default = 81, minimum = 20, maximum = 95))]
    pub target_high_pct: u8,
    /// 끄기 창(분, 20~240)
    #[serde(default = "d_off_window", skip_serializing_if = "is_d_off_window")]
    #[cfg_attr(feature = "openapi", schema(default = 40, minimum = 20, maximum = 240))]
    pub off_window_mins: u16,
    /// 켜기 창(분, 2~30)
    #[serde(default = "d_on_window", skip_serializing_if = "is_d_on_window")]
    #[cfg_attr(feature = "openapi", schema(default = 5, minimum = 2, maximum = 30))]
    pub on_window_mins: u16,
    /// 어제·지난주 같은 시각부터 내다볼 시간(1~12)
    #[serde(default = "d_lookahead", skip_serializing_if = "is_d_lookahead")]
    #[cfg_attr(feature = "openapi", schema(default = 2, minimum = 1, maximum = 12))]
    pub lookahead_hours: u8,
    /// 내다볼 기록이 없으면 끄지 않는다(새 클러스터의 첫 1주).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub require_history: bool,
    /// 늘 켜 둘 노드 수(2~64, 위트니스 빼고)
    #[serde(default = "d_min_on_hosts", skip_serializing_if = "is_d_min_on_hosts")]
    #[cfg_attr(feature = "openapi", schema(default = 3, minimum = 2, maximum = 64))]
    pub min_on_hosts: u8,
    /// 끄기와 끄기 사이(분, 5~1440)
    #[serde(default = "d_cooldown", skip_serializing_if = "is_d_cooldown")]
    #[cfg_attr(feature = "openapi", schema(default = 30, minimum = 5, maximum = 1440))]
    pub off_cooldown_mins: u16,
    /// 깨어난 노드를 다시 끄기까지(분, 10~1440)
    #[serde(default = "d_min_on", skip_serializing_if = "is_d_min_on")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 60, minimum = 10, maximum = 1440)
    )]
    pub min_on_mins: u16,
    /// 노드마다 24시간 안 끄기 수(1~10)
    #[serde(default = "d_max_cycles", skip_serializing_if = "is_d_max_cycles")]
    #[cfg_attr(feature = "openapi", schema(default = 2, minimum = 1, maximum = 10))]
    pub max_cycles_per_day: u8,
    /// `recommend`에서도 HA 대비·노드 장애 깨우기는 스스로 한다.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub auto_wake_for_ha: bool,
    /// 끄기 허용 창(비면 아무 때나 — 내다보기가 막음). 시간대는 탄소 일정과 같다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub windows: Vec<DpmWindow>,
}

impl Default for DpmSettings {
    fn default() -> Self {
        Self {
            mode: DpmMode::Off,
            target_low_pct: DEFAULT_TARGET_LOW_PCT,
            target_high_pct: DEFAULT_TARGET_HIGH_PCT,
            off_window_mins: DEFAULT_OFF_WINDOW_MINS,
            on_window_mins: DEFAULT_ON_WINDOW_MINS,
            lookahead_hours: DEFAULT_LOOKAHEAD_HOURS,
            require_history: true,
            min_on_hosts: DEFAULT_MIN_ON_HOSTS,
            off_cooldown_mins: DEFAULT_OFF_COOLDOWN_MINS,
            min_on_mins: DEFAULT_MIN_ON_MINS,
            max_cycles_per_day: DEFAULT_MAX_CYCLES_PER_DAY,
            auto_wake_for_ha: true,
            windows: Vec::new(),
        }
    }
}

/// 끄기 허용 창 하나: `days`에 시작하는 `from`~`until`(`until`이 `from`보다 이르면 자정을 넘김, `24:00` 받음)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DpmWindow {
    pub days: Vec<Weekday>,
    /// `HH:MM`
    #[cfg_attr(feature = "openapi", schema(example = "20:00"))]
    pub from: String,
    /// `HH:MM` 또는 `24:00`
    #[cfg_attr(feature = "openapi", schema(example = "07:00"))]
    pub until: String,
}

/// `DpmSettings` 검사 오류
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DpmSettingsError {
    #[error("{0} must be between {1} and {2}")]
    Range(&'static str, u32, u32),
    #[error("target_high_pct must be at least target_low_pct + 10")]
    Gap,
    #[error("windows: give at most {MAX_WINDOWS}")]
    Windows,
    #[error("window {0}: days must be 1-7 different days")]
    Days(usize),
    #[error("window {0}: from and until must be HH:MM (until may be 24:00) and differ")]
    Time(usize),
}

impl DpmSettings {
    pub fn validate(&self) -> Result<(), DpmSettingsError> {
        let range = |name, v: u32, lo: u32, hi: u32| {
            (lo..=hi)
                .contains(&v)
                .then_some(())
                .ok_or(DpmSettingsError::Range(name, lo, hi))
        };
        range("target_low_pct", self.target_low_pct.into(), 20, 95)?;
        range("target_high_pct", self.target_high_pct.into(), 20, 95)?;
        if u32::from(self.target_low_pct) + 10 > u32::from(self.target_high_pct) {
            return Err(DpmSettingsError::Gap);
        }
        range("off_window_mins", self.off_window_mins.into(), 20, 240)?;
        range("on_window_mins", self.on_window_mins.into(), 2, 30)?;
        range("lookahead_hours", self.lookahead_hours.into(), 1, 12)?;
        range("min_on_hosts", self.min_on_hosts.into(), 2, 64)?;
        range("off_cooldown_mins", self.off_cooldown_mins.into(), 5, 1440)?;
        range("min_on_mins", self.min_on_mins.into(), 10, 1440)?;
        range("max_cycles_per_day", self.max_cycles_per_day.into(), 1, 10)?;
        if self.windows.len() > MAX_WINDOWS {
            return Err(DpmSettingsError::Windows);
        }
        for (i, w) in self.windows.iter().enumerate() {
            let n = i + 1;
            let days: BTreeSet<_> = w.days.iter().collect();
            if w.days.is_empty() || days.len() != w.days.len() {
                return Err(DpmSettingsError::Days(n));
            }
            match (hhmm(&w.from, false), hhmm(&w.until, true)) {
                (Some(a), Some(b)) if a != b => {}
                _ => return Err(DpmSettingsError::Time(n)),
            }
        }
        Ok(())
    }

    /// 모두 기본값 — `energy.dpm`을 쓰지 않는다.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn mid_pct(&self) -> f32 {
        (f32::from(self.target_low_pct) + f32::from(self.target_high_pct)) / 2.0
    }
}

/// `HH:MM`을 하루 안의 분으로(`allow_end`면 `24:00` = 1440도)
pub(crate) fn hhmm(text: &str, allow_end: bool) -> Option<u32> {
    let (h, m) = text.split_once(':')?;
    let two = |s: &str| {
        (s.len() == 2 && s.bytes().all(|c| c.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let (h, m) = (two(h)?, two(m)?);
    if allow_end && h == 24 && m == 0 {
        return Some(1440);
    }
    (h < 24 && m < 60).then_some(h * 60 + m)
}

pub(crate) fn weekday_of(w: jiff::civil::Weekday) -> Weekday {
    use jiff::civil::Weekday as J;
    match w {
        J::Monday => Weekday::Mon,
        J::Tuesday => Weekday::Tue,
        J::Wednesday => Weekday::Wed,
        J::Thursday => Weekday::Thu,
        J::Friday => Weekday::Fri,
        J::Saturday => Weekday::Sat,
        J::Sunday => Weekday::Sun,
    }
}

/// `now`(유닉스 초)가 허용 창 안인가(창이 없으면 언제나). 시간대는 IANA 이름(빈 값·`UTC`는 UTC, 모르는 이름도 UTC).
pub fn in_windows(windows: &[DpmWindow], timezone: &str, now: u64) -> bool {
    if windows.is_empty() {
        return true;
    }
    let tz = match timezone {
        "" | "UTC" => jiff::tz::TimeZone::UTC,
        name => jiff::tz::TimeZone::get(name).unwrap_or(jiff::tz::TimeZone::UTC),
    };
    let Ok(ts) = jiff::Timestamp::from_second(i64::try_from(now).unwrap_or(i64::MAX)) else {
        return false;
    };
    let z = ts.to_zoned_datetime(tz);
    let minute = u32::from(z.hour().unsigned_abs()) * 60 + u32::from(z.minute().unsigned_abs());
    let today = weekday_of(z.weekday());
    let yesterday = weekday_of(z.weekday().wrapping_sub(1));
    windows.iter().any(|w| {
        let (Some(from), Some(until)) = (hhmm(&w.from, false), hhmm(&w.until, true)) else {
            return false;
        };
        if from < until {
            w.days.contains(&today) && (from..until).contains(&minute)
        } else {
            // 자정을 넘김: 시작한 날의 `from`부터 다음 날 `until`까지
            (w.days.contains(&today) && minute >= from)
                || (w.days.contains(&yesterday) && minute < until)
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// 판단 입력과 결과

/// 끄기 후보가 아닌 까닭 — 설계 §10 표 그대로(규칙 번호는 [`DpmRefusal::rule`])
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DpmRefusal {
    Voter,
    Leader,
    Witness,
    ClusterDegraded,
    StandbyLearner,
    SdnCentral,
    SdnGateway,
    Ceph,
    Excluded,
    Maintenance,
    Busy,
    NoWake,
    WakeUnverified,
    BmcUnreachable,
    Hardware,
    WakeFailed,
    UnmovableVm,
    LocalDisks,
    /// GPU VM이 돈다(계획 94-5 — 라이브로 옮길 수 없다)
    GpuVms,
    ReplicaTarget,
    Backup,
    HaReadiness,
    HaReserve,
    Overcommit,
    Load,
    MinHosts,
    Cooldown,
    Window,
}

impl DpmRefusal {
    /// 모든 코드(규칙 차례)
    pub const ALL: [DpmRefusal; 28] = [
        Self::Voter,
        Self::Leader,
        Self::Witness,
        Self::ClusterDegraded,
        Self::StandbyLearner,
        Self::SdnCentral,
        Self::SdnGateway,
        Self::Ceph,
        Self::Excluded,
        Self::Maintenance,
        Self::Busy,
        Self::NoWake,
        Self::WakeUnverified,
        Self::BmcUnreachable,
        Self::Hardware,
        Self::WakeFailed,
        Self::UnmovableVm,
        Self::LocalDisks,
        Self::GpuVms,
        Self::ReplicaTarget,
        Self::Backup,
        Self::HaReadiness,
        Self::HaReserve,
        Self::Overcommit,
        Self::Load,
        Self::MinHosts,
        Self::Cooldown,
        Self::Window,
    ];

    /// 설계 §10 표의 규칙 번호(1~12)
    pub fn rule(self) -> u8 {
        use DpmRefusal::*;
        match self {
            Voter | Leader | Witness => 1,
            ClusterDegraded => 2,
            StandbyLearner => 3,
            SdnCentral | SdnGateway | Ceph => 4,
            Excluded | Maintenance | Busy => 5,
            NoWake | WakeUnverified | BmcUnreachable => 6,
            Hardware | WakeFailed => 7,
            UnmovableVm => 8,
            LocalDisks | GpuVms => 9,
            ReplicaTarget | Backup => 10,
            HaReadiness | HaReserve | Overcommit | Load => 11,
            MinHosts | Cooldown | Window => 12,
        }
    }

    /// API·화면의 코드 글(`dpm_refused{code}`)
    pub fn as_str(self) -> &'static str {
        use DpmRefusal::*;
        match self {
            Voter => "voter",
            Leader => "leader",
            Witness => "witness",
            ClusterDegraded => "cluster_degraded",
            StandbyLearner => "standby_learner",
            SdnCentral => "sdn_central",
            SdnGateway => "sdn_gateway",
            Ceph => "ceph",
            Excluded => "excluded",
            Maintenance => "maintenance",
            Busy => "busy",
            NoWake => "no_wake",
            WakeUnverified => "wake_unverified",
            BmcUnreachable => "bmc_unreachable",
            Hardware => "hardware",
            WakeFailed => "wake_failed",
            UnmovableVm => "unmovable_vm",
            LocalDisks => "local_disks",
            GpuVms => "gpu_vms",
            ReplicaTarget => "replica_target",
            Backup => "backup",
            HaReadiness => "ha_readiness",
            HaReserve => "ha_reserve",
            Overcommit => "overcommit",
            Load => "load",
            MinHosts => "min_hosts",
            Cooldown => "cooldown",
            Window => "window",
        }
    }

    /// 시뮬레이션이 있어야 아는 규칙(8·11 — 값싼 규칙 뒤에만 본다)
    pub fn needs_simulation(self) -> bool {
        matches!(self.rule(), 8 | 11)
    }
}

/// 클러스터 전체가 끄기를 멈춘 까닭(노드 규칙이 아니라 §9.2 1~3)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum OffHold {
    /// 모드 `off`
    ModeOff,
    /// 기능 `dpm`을 모르는 노드가 있음(섞인 판 — 깨우기만 함)
    MixedVersions,
    /// 끝나지 않은 `node-upgrade` Task가 있음
    Upgrading,
    /// 다른 노드가 끄는·깨우는 중(한 번에 하나)
    InTransition,
    /// 깨울 일이 있음
    Waking,
    /// 끄기 창 동안 낮음 아래가 아니었음(또는 기록이 모자람)
    NotIdle,
    /// 내다보기(어제·지난주 같은 시각)가 낮음 아래가 아님
    Lookahead,
    /// 내다볼 기록이 없음(`require_history`)
    NoHistory,
}

/// 깨우는 까닭(설계 §9.3)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WakeReason {
    Load,
    Lookahead,
    HaReadiness,
    NodeFailure,
    Shortfall,
    /// HA가 GPU 자리를 기다리는 VM이 있고 이 대기 노드가 그 풀의 장치를 가졌다(계획 94-5)
    InsufficientGpu,
    /// 모드를 `off`로 바꿈
    ModeOff,
    /// 노드를 `dpm: exclude`로 바꿈
    Excluded,
}

impl WakeReason {
    /// `recommend`에서도 스스로 하는 깨우기(`auto_wake_for_ha`)
    pub fn safety(self) -> bool {
        matches!(
            self,
            Self::HaReadiness
                | Self::NodeFailure
                | Self::ModeOff
                | Self::Excluded
                | Self::InsufficientGpu
        )
    }
}

/// 노드 하나의 판단 입력(관리자가 Raft·리더 메모리·노드 기록에서 모음)
#[derive(Debug, Clone, Default)]
pub struct DpmNode {
    pub id: Uuid,
    pub name: String,
    pub witness: bool,
    /// Raft 투표 멤버
    pub voter: bool,
    pub leader: bool,
    /// `NodePower`(없으면 spec 없음·단계 `active`)
    pub power: Option<NodePowerSpec>,
    pub status: NodePowerStatus,
    /// OVN NB/SB 중앙
    pub sdn_central: bool,
    /// 이 노드가 게이트웨이인 라우터들 가운데 이 노드를 빼면 남는 게이트웨이의 최솟값(게이트웨이가 아니면 없다)
    pub sdn_gateway_spares: Option<usize>,
    /// Ceph mon·mgr·OSD가 있음
    pub ceph: bool,
    /// VIP를 들고 있음(다른 후보 먼저)
    pub vip: bool,
    /// 그 노드의 끝나지 않은 Task가 있음
    pub busy: bool,
    /// 하드웨어 `overall`이 `critical`
    pub hardware_critical: bool,
    /// BMC 닿음(`hardware.bmc.reachable`, 모르면 없다)
    pub bmc_reachable: Option<bool>,
    /// 이 노드의 노드 로컬 풀 볼륨을 쓰는 VM 수(켜진·꺼진)
    pub local_disk_vms: u32,
    /// 이 노드에서 도는 GPU VM 수(계획 94-5 — 라이브로 옮길 수 없어 끄지 않는다)
    pub gpu_vms: u32,
    /// 이 노드가 장치를 가진 GPU 풀 가운데 HA가 GPU 자리를 기다리는 VM(`ha.waiting: insufficient_gpu`)이 쓰는 풀이 있다
    /// (깨우기 `insufficient_gpu`)
    pub gpu_wanted: bool,
    /// 로컬 디스크 복제(계획 55)의 복제 대상
    pub replica_target: bool,
    /// 백업 저장소(노드 로컬)·파일 복원 세션·도는 백업·복제 Task가 있음
    pub backup: bool,
    /// 분마다 사용률 `U = max(cpu, mem)`(%) — 오래된 것부터, 마지막이 지금. 모르는 분은 None.
    pub u_minutes: Vec<Option<f32>>,
    /// 용량(할당 가능 메모리 MiB — 클러스터 사용률의 무게·깨울 노드 차례)
    pub capacity_mib: u64,
    /// 옮길 할당 메모리(MiB, 이 노드에서 도는 VM)
    pub move_mib: u64,
    /// 유휴 전력(W, 모르면 없다)
    pub idle_w: Option<f32>,
    /// 온라인·유지보수와 단계 옮김에 쓰는 사실
    pub observed: Observed,
}

/// 끝나지 않았거나 끝난 Task의 모양
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TaskSeen {
    /// Task가 없거나 찾지 못함
    #[default]
    None,
    Running,
    Succeeded,
    Failed(String),
}

/// [`advance`]가 보는 사실
#[derive(Debug, Clone, Default)]
pub struct Observed {
    /// 리스가 최근(온라인)
    pub online: bool,
    /// `spec.maintenance`
    pub maintenance: bool,
    /// `status.task`의 상태
    pub task: TaskSeen,
    /// 이 노드에서 도는 VM 수
    pub vms: u32,
    /// BMC로 읽은 전원(BMC가 없거나 읽지 않았으면 없다)
    pub bmc_power: Option<Power>,
    /// `spec.wake`의 방법 종류(차례대로)
    pub wake_kinds: Vec<WakeKind>,
}

/// 어제·지난주 같은 시각부터 `lookahead_hours` 동안의 클러스터 `U` 최댓값(Min30 MAX, 기록이 없으면 None)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Lookahead {
    pub yesterday: Option<f32>,
    pub last_week: Option<f32>,
}

/// 노드 하나를 시뮬레이션으로 비우고 끈 결과(`simulate_off`)
#[derive(Debug, Clone, PartialEq)]
pub struct OffSim {
    /// 옮기지 못하는 VM(이름)
    pub blocked: Vec<String>,
    /// 옮겨지는 VM 수
    pub moves: u32,
    /// 남은 active 노드의 투영 `U`(%)
    pub projected_u: Vec<(Uuid, f32)>,
    /// 끝 상태의 N+1
    pub readiness: ReadinessLevel,
    /// `ha_reserve`(설정이 없으면 true)
    pub reserve_ok: bool,
    /// 남은 노드 모두 오버커밋 보통 입장에 듦
    pub admission_ok: bool,
}

/// 대기 노드 몇을 active로 되돌린 상태의 N+1(`simulate_on`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnSim {
    pub readiness: ReadinessLevel,
    pub reserve_ok: bool,
}

/// 판단 입력(설계 §9) — 모두 값이고, 시뮬레이션만 닫힘이다(지난 후보에만 부른다).
pub struct DpmInputs<'a> {
    pub settings: &'a DpmSettings,
    /// 지금(유닉스 초)
    pub now: u64,
    /// 허용 창의 시간대(IANA, 탄소 일정과 같음 — 없으면 UTC)
    pub timezone: &'a str,
    pub nodes: &'a [DpmNode],
    /// 모든 노드가 기능 `dpm`을 앎
    pub all_have_dpm: bool,
    /// 끝나지 않은 `node-upgrade` Task가 있음
    pub upgrading: bool,
    /// Raft joint 멤버십 변경 중
    pub joint: bool,
    /// 지금 N+1 판정(리더의 마지막 값, 아직 없으면 None — 신호 없음)
    pub readiness: Option<ReadinessLevel>,
    /// 지금 `ha_reserve`(설정이 없으면 true)
    pub reserve_ok: bool,
    pub lookahead: Lookahead,
    /// 지난 5분에 배치가 자리 없음으로 거절함
    pub shortfall: bool,
    /// 설정의 "분" 하나(초): 끄기 사이·깨운 뒤 다시 끄기까지(`off_cooldown_mins`·`min_on_mins`)를 이 단위로 센다. 늘 60이고 여러 데몬
    /// 시험(`orbivisord` `[test] dpm_minute_secs`)만 줄인다.
    pub minute_secs: u64,
    pub simulate_off: &'a dyn Fn(Uuid) -> OffSim,
    pub simulate_on: &'a dyn Fn(&[Uuid]) -> OnSim,
}

/// 누가 끄기를 묻나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    /// 전원 관리자(모드 `recommend`·`auto`)
    Dpm,
    /// 수동 `POST /nodes/{key}/standby` — 규칙 6의 "시험 안 됨"을 넘고(수동 대기가 곧 시험), `ignore_limits`면 규칙 12도 넘는다.
    Manual { ignore_limits: bool },
}

/// 후보가 아닌 노드
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Skip {
    pub node: Uuid,
    pub code: DpmRefusal,
    /// 사람 글(영어)
    pub detail: String,
}

/// 끌 노드
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OffPlan {
    pub node: Uuid,
    /// 옮겨지는 VM 수
    pub moves: u32,
    pub readiness_after: ReadinessLevel,
    /// 아낄 W(유휴 W 근사, 모르면 없다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub saved_w: Option<f32>,
    /// 끄는 까닭과 덧붙임(사람 글)
    pub reasons: Vec<String>,
}

/// 깨울 노드
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WakePlan {
    pub node: Uuid,
    pub reason: WakeReason,
    /// 첫 깨우기 방법
    pub method: WakeKind,
    /// 관리자가 스스로 한다(`auto`, 또는 `recommend`의 안전 깨우기) — 아니면 추천만
    pub auto: bool,
}

/// 단계 옮김(관리자가 status를 쓰고 행동 — 유지보수 풀기·다음 깨우기 방법 등)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Transition {
    pub node: Uuid,
    pub from: PowerPhase,
    pub status: NodePowerStatus,
}

/// 판단 결과
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DpmPlan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub off: Option<OffPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hold: Option<OffHold>,
    pub wake: Vec<WakePlan>,
    /// 노드마다 후보가 아닌 첫 까닭(이름 순)
    pub skipped: Vec<Skip>,
    pub transitions: Vec<Transition>,
}

// ---------------------------------------------------------------------------------------------------------------------
// 단계 옮김

/// 단계 하나를 사실(`observed`)에 맞춰 옮긴다. 바뀌지 않으면 None.
///
/// - `evacuating`: 비우기 실패 → `active`(오류), 성공하고 VM 0 → `powering_off`, 사람이 유지보수를 끔 → `active`(비우기 취소).
/// - `powering_off`: 리스 끊김 + BMC가 `On`이 아님 → `standby`(대기 기록), `node-standby` 실패 → `active`, 10분 넘게 온라인 → `active`.
/// - `standby`: 온라인(누가 켬) → `active`(깨어난 기록, 방법 없음).
/// - `waking`: 온라인 → `active`(깨어난 기록·`wake_verified`), 방법마다 5분 → 다음 방법, 15분(또는 방법이 다 됨) → `wake_failed`.
/// - `wake_failed`: 온라인 → `active`.
pub fn advance(status: &NodePowerStatus, observed: &Observed, now: u64) -> Option<NodePowerStatus> {
    let mut next = status.clone();
    let elapsed = now.saturating_sub(status.since);
    let to = |next: &mut NodePowerStatus, phase: PowerPhase| {
        next.phase = phase;
        next.since = now;
        next.task = None;
        next.wake_try = None;
    };
    match status.phase {
        PowerPhase::Active => return None,
        PowerPhase::Evacuating => {
            if !observed.maintenance {
                to(&mut next, PowerPhase::Active);
                next.last_error =
                    Some("maintenance was turned off by hand; evacuation cancelled".into());
            } else if let TaskSeen::Failed(e) = &observed.task {
                to(&mut next, PowerPhase::Active);
                next.last_error = Some(format!("evacuation failed: {e}"));
            } else if observed.task == TaskSeen::Succeeded && observed.vms == 0 {
                to(&mut next, PowerPhase::PoweringOff);
            } else {
                return None;
            }
        }
        PowerPhase::PoweringOff => {
            if !observed.online && observed.bmc_power != Some(Power::On) {
                to(&mut next, PowerPhase::Standby);
                next.last_error = None;
                next.push_cycle(PowerCycle {
                    off_at: now,
                    ..PowerCycle::default()
                });
            } else if let TaskSeen::Failed(e) = &observed.task {
                to(&mut next, PowerPhase::Active);
                next.last_error = Some(format!("the node refused to power off: {e}"));
            } else if observed.online && elapsed >= POWER_OFF_TIMEOUT_SECS {
                to(&mut next, PowerPhase::Active);
                next.last_error = Some("the node did not power off within 10 minutes".into());
            } else {
                return None;
            }
        }
        PowerPhase::Standby | PowerPhase::WakeFailed => {
            if !observed.online {
                return None;
            }
            to(&mut next, PowerPhase::Active);
            close_cycle(&mut next, now, None);
        }
        PowerPhase::Waking => {
            if observed.online {
                let index = status.wake_try.map_or(0, |t| usize::from(t.index));
                let kind = observed.wake_kinds.get(index).copied();
                to(&mut next, PowerPhase::Active);
                next.last_error = None;
                close_cycle(&mut next, now, kind);
                if let Some(kind) = kind {
                    next.wake_verified = Some(WakeVerified {
                        method: kind,
                        at: now,
                        secs: u32::try_from(elapsed).unwrap_or(u32::MAX),
                    });
                }
                next.test_wake_after_secs = None;
                return Some(next);
            }
            let tried = status.wake_try.unwrap_or(WakeTry {
                index: 0,
                at: status.since,
            });
            let next_index = usize::from(tried.index) + 1;
            if elapsed >= WAKE_TIMEOUT_SECS
                || (now.saturating_sub(tried.at) >= WAKE_METHOD_SECS
                    && next_index >= observed.wake_kinds.len())
            {
                to(&mut next, PowerPhase::WakeFailed);
                next.wake_failed_at = Some(now);
                next.last_error = Some(format!(
                    "the node did not come back within {} minutes",
                    elapsed / 60
                ));
            } else if now.saturating_sub(tried.at) >= WAKE_METHOD_SECS {
                next.wake_try = Some(WakeTry {
                    index: u8::try_from(next_index).unwrap_or(u8::MAX),
                    at: now,
                });
            } else {
                return None;
            }
        }
    }
    if matches!(next.phase, PowerPhase::Active | PowerPhase::WakeFailed) {
        next.test_wake_after_secs = None;
    }
    Some(next)
}

/// 열린 대기 기록을 닫는다.
fn close_cycle(status: &mut NodePowerStatus, now: u64, method: Option<WakeKind>) {
    if let Some(c) = status.cycles.last_mut()
        && c.on_at.is_none()
    {
        c.on_at = Some(now);
        c.method = method;
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 판단

const DAY: u64 = 86_400;

/// 판단 중 노드 하나의 모양(단계는 이번 회차의 옮김 뒤)
struct View<'a> {
    node: &'a DpmNode,
    /// 옮김 뒤의 status
    status: &'a NodePowerStatus,
    phase: PowerPhase,
}

impl View<'_> {
    /// 켜져 일하는 호스트(위트니스 빼고)
    fn active(&self) -> bool {
        self.phase == PowerPhase::Active && self.node.observed.online && !self.node.witness
    }
}

/// 마지막 `mins`분이 모두 있고 모두 `pred`를 지나나
fn window_all(u: &[Option<f32>], mins: usize, pred: impl Fn(f32) -> bool) -> bool {
    mins > 0 && u.len() >= mins && u[u.len() - mins..].iter().all(|v| v.is_some_and(&pred))
}

/// 켜진 노드들의 분마다 용량 가중 평균(마지막 `mins`분, 어느 노드라도 모르는 분은 None)
fn cluster_minutes(active: &[&DpmNode], mins: usize) -> Vec<Option<f32>> {
    (0..mins)
        .map(|back| {
            let mut sum = 0.0f64;
            let mut weight = 0.0f64;
            for n in active {
                let i = n.u_minutes.len().checked_sub(mins - back)?;
                let w = n.capacity_mib.max(1) as f64;
                sum += f64::from(n.u_minutes[i]?) * w;
                weight += w;
            }
            (weight > 0.0).then(|| (sum / weight) as f32)
        })
        .collect()
}

/// 용량 가중 평균
fn weighted(values: &[(f32, u64)]) -> Option<f32> {
    let weight: f64 = values.iter().map(|(_, w)| (*w).max(1) as f64).sum();
    (weight > 0.0).then(|| {
        (values
            .iter()
            .map(|(u, w)| f64::from(*u) * (*w).max(1) as f64)
            .sum::<f64>()
            / weight) as f32
    })
}

fn skip(node: &DpmNode, code: DpmRefusal, detail: impl Into<String>) -> Skip {
    Skip {
        node: node.id,
        code,
        detail: detail.into(),
    }
}

fn mins(secs: u64) -> String {
    let m = secs.div_ceil(60);
    if m >= 60 {
        format!("{}h {}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

/// 이번 회차의 단계(옮김 뒤)
fn views<'a>(inputs: &DpmInputs<'a>, transitions: &'a [Transition]) -> Vec<View<'a>> {
    let mut list: Vec<View> = inputs
        .nodes
        .iter()
        .map(|n| {
            let status = transitions
                .iter()
                .find(|t| t.node == n.id)
                .map_or(&n.status, |t| &t.status);
            View {
                node: n,
                status,
                phase: status.phase,
            }
        })
        .collect();
    list.sort_by(|a, b| {
        a.node
            .name
            .cmp(&b.node.name)
            .then(a.node.id.cmp(&b.node.id))
    });
    list
}

/// 값싼 규칙(1~7·9·10·12) — 첫 거절
fn cheap_rules(
    inputs: &DpmInputs,
    views: &[View],
    view: &View,
    asker: Asker,
) -> Result<Vec<String>, Skip> {
    let s = inputs.settings;
    let now = inputs.now;
    let n = view.node;
    let mut notes = Vec::new();
    // 1
    if n.witness {
        return Err(skip(n, DpmRefusal::Witness, "witness node"));
    }
    if n.leader {
        return Err(skip(
            n,
            DpmRefusal::Leader,
            "the Raft leader runs the power manager",
        ));
    }
    if n.voter {
        return Err(skip(
            n,
            DpmRefusal::Voter,
            "Raft voter: powering it off would shrink the quorum margin",
        ));
    }
    // 2
    if inputs.joint {
        return Err(skip(
            n,
            DpmRefusal::ClusterDegraded,
            "a Raft membership change is in progress",
        ));
    }
    if let Some(v) = views
        .iter()
        .find(|v| v.node.voter && !v.node.observed.online)
    {
        return Err(skip(
            n,
            DpmRefusal::ClusterDegraded,
            format!("voter {} is offline", v.node.name),
        ));
    }
    if let Some(v) = views.iter().find(|v| {
        !v.node.witness
            && !v.node.observed.online
            && matches!(v.phase, PowerPhase::Active | PowerPhase::Evacuating)
    }) {
        return Err(skip(
            n,
            DpmRefusal::ClusterDegraded,
            format!("node {} is offline", v.node.name),
        ));
    }
    // 3: 이 노드를 빼고도 살아 있는 비투표 구성원이 남나
    let spares = views
        .iter()
        .filter(|v| v.node.id != n.id && v.node.observed.online && !v.node.voter && !v.node.witness)
        .count();
    if spares < MIN_SPARE_MEMBERS {
        return Err(skip(
            n,
            DpmRefusal::StandbyLearner,
            "no other live non-voter would be left to replace a failed voter",
        ));
    }
    // 4
    if n.sdn_central {
        return Err(skip(
            n,
            DpmRefusal::SdnCentral,
            "runs an OVN central (NB/SB) database",
        ));
    }
    if let Some(k) = n.sdn_gateway_spares
        && k < 2
    {
        return Err(skip(
            n,
            DpmRefusal::SdnGateway,
            format!("SDN gateway: a router would keep only {k} other gateway(s)"),
        ));
    }
    if n.ceph {
        return Err(skip(
            n,
            DpmRefusal::Ceph,
            "runs Ceph daemons (mon, mgr or OSD)",
        ));
    }
    // 5
    let spec = n.power.as_ref();
    if spec.is_some_and(|p| p.dpm == DpmMembership::Exclude) {
        return Err(skip(
            n,
            DpmRefusal::Excluded,
            "excluded from DPM (dpm: exclude)",
        ));
    }
    if n.observed.maintenance && !view.status.maintenance_by_power {
        return Err(skip(
            n,
            DpmRefusal::Maintenance,
            "in maintenance set by an administrator",
        ));
    }
    if n.busy {
        return Err(skip(n, DpmRefusal::Busy, "has unfinished tasks"));
    }
    // 6
    let Some(first) = spec.and_then(|p| p.wake.first()) else {
        return Err(skip(
            n,
            DpmRefusal::NoWake,
            "no wake method (node power set)",
        ));
    };
    if *first == WakeMethod::Bmc && n.bmc_reachable == Some(false) {
        return Err(skip(
            n,
            DpmRefusal::BmcUnreachable,
            "the BMC used to wake it is unreachable",
        ));
    }
    if view.status.wake_verified.is_none() && asker == Asker::Dpm {
        if s.mode == DpmMode::Auto {
            return Err(skip(
                n,
                DpmRefusal::WakeUnverified,
                "wake has not been tested (node power-test)",
            ));
        }
        notes.push("wake has not been tested yet (node power-test)".to_string());
    }
    // 7
    if n.hardware_critical {
        return Err(skip(n, DpmRefusal::Hardware, "hardware health is critical"));
    }
    if let Some(at) = view.status.wake_failed_at
        && now.saturating_sub(at) < RECENT_WAKE_FAILURE_SECS
    {
        return Err(skip(
            n,
            DpmRefusal::WakeFailed,
            "failed to wake within the last 24 hours",
        ));
    }
    // 9
    if n.local_disk_vms > 0 {
        return Err(skip(
            n,
            DpmRefusal::LocalDisks,
            format!("{} VM(s) use node-local volumes", n.local_disk_vms),
        ));
    }
    // 9: GPU VM은 라이브로 옮기지 못한다(계획 94-5). 빈 GPU 노드는 끌 수 있다.
    if n.gpu_vms > 0 {
        return Err(skip(
            n,
            DpmRefusal::GpuVms,
            format!(
                "{} GPU VM(s) run here and cannot be migrated live",
                n.gpu_vms
            ),
        ));
    }
    // 10
    if n.replica_target {
        return Err(skip(
            n,
            DpmRefusal::ReplicaTarget,
            "holds local-disk replicas or the second copies of fault tolerant VMs",
        ));
    }
    if n.backup {
        return Err(skip(
            n,
            DpmRefusal::Backup,
            "has a node-local backup store, a file-restore session or a running backup or replication",
        ));
    }
    // 12
    if asker
        != (Asker::Manual {
            ignore_limits: true,
        })
    {
        let on = views.iter().filter(|v| v.active()).count();
        let voters = views
            .iter()
            .filter(|v| v.node.voter && !v.node.witness)
            .count();
        let need = usize::from(s.min_on_hosts).max(voters + 1);
        if on.saturating_sub(1) < need {
            return Err(skip(
                n,
                DpmRefusal::MinHosts,
                format!("{on} hosts are on; at least {need} must stay on"),
            ));
        }
        let last_off = views
            .iter()
            .filter_map(|v| v.status.cycles.iter().map(|c| c.off_at).max())
            .max();
        let cooldown = u64::from(s.off_cooldown_mins) * inputs.minute_secs;
        if let Some(at) = last_off
            && now.saturating_sub(at) < cooldown
        {
            return Err(skip(
                n,
                DpmRefusal::Cooldown,
                format!(
                    "another node went to standby {} ago",
                    mins(now.saturating_sub(at))
                ),
            ));
        }
        let min_on = u64::from(s.min_on_mins) * inputs.minute_secs;
        if let Some(at) = view.status.last_on_at()
            && now.saturating_sub(at) < min_on
        {
            return Err(skip(
                n,
                DpmRefusal::Cooldown,
                format!("woke {} ago", mins(now.saturating_sub(at))),
            ));
        }
        let today = view.status.cycles_since(now.saturating_sub(DAY));
        if today >= usize::from(s.max_cycles_per_day) {
            return Err(skip(
                n,
                DpmRefusal::Cooldown,
                format!("already went to standby {today} time(s) in the last 24 hours"),
            ));
        }
        if !in_windows(&s.windows, inputs.timezone, now) {
            return Err(skip(
                n,
                DpmRefusal::Window,
                "outside the allowed standby windows",
            ));
        }
    }
    Ok(notes)
}

/// 시뮬레이션 규칙(8·11)
fn simulated_rules(
    inputs: &DpmInputs,
    views: &[View],
    n: &DpmNode,
    notes: Vec<String>,
) -> Result<OffPlan, Skip> {
    let s = inputs.settings;
    if let Some(level) = inputs.readiness
        && level != ReadinessLevel::Ok
    {
        return Err(skip(
            n,
            DpmRefusal::HaReadiness,
            format!("HA readiness is already {level:?}").to_lowercase(),
        ));
    }
    let sim = (inputs.simulate_off)(n.id);
    if !sim.blocked.is_empty() {
        let mut names = sim.blocked.clone();
        names.sort();
        let more = names.len().saturating_sub(5);
        names.truncate(5);
        let tail = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        return Err(skip(
            n,
            DpmRefusal::UnmovableVm,
            format!("cannot move {}{tail}", names.join(", ")),
        ));
    }
    if sim.readiness != ReadinessLevel::Ok {
        return Err(skip(
            n,
            DpmRefusal::HaReadiness,
            format!("HA readiness would be {:?} without it", sim.readiness).to_lowercase(),
        ));
    }
    if !sim.reserve_ok {
        return Err(skip(
            n,
            DpmRefusal::HaReserve,
            "the HA reserve would not be kept",
        ));
    }
    if !sim.admission_ok {
        return Err(skip(
            n,
            DpmRefusal::Overcommit,
            "the other nodes could not take its VMs within the normal overcommit limits",
        ));
    }
    let limit = f32::from(s.target_high_pct) - 10.0;
    if let Some((id, u)) = sim.projected_u.iter().find(|(_, u)| *u >= limit) {
        let name = views
            .iter()
            .find(|v| v.node.id == *id)
            .map_or_else(|| id.to_string(), |v| v.node.name.clone());
        return Err(skip(
            n,
            DpmRefusal::Load,
            format!("{name} would be at {u:.0}% (limit {limit:.0}%)"),
        ));
    }
    let weights: Vec<(f32, u64)> = sim
        .projected_u
        .iter()
        .map(|(id, u)| {
            let cap = views
                .iter()
                .find(|v| v.node.id == *id)
                .map_or(0, |v| v.node.capacity_mib);
            (*u, cap)
        })
        .collect();
    if let Some(u) = weighted(&weights)
        && u >= s.mid_pct()
    {
        return Err(skip(
            n,
            DpmRefusal::Load,
            format!(
                "the cluster would be at {u:.0}% (limit {:.0}%)",
                s.mid_pct()
            ),
        ));
    }
    let mut reasons = vec![format!(
        "cluster use below {}% for {}m",
        s.target_low_pct, s.off_window_mins
    )];
    if let Some(w) = n.idle_w {
        reasons.push(format!("saves about {w:.0} W"));
    }
    reasons.extend(notes);
    Ok(OffPlan {
        node: n.id,
        moves: sim.moves,
        readiness_after: sim.readiness,
        saved_w: n.idle_w,
        reasons,
    })
}

/// 노드 하나를 지금 끌 수 있나(수동 대기·추천 적용의 다시 확인 — 설계 §10). 한 번에 하나도 본다.
pub fn judge_off(inputs: &DpmInputs, node: Uuid, asker: Asker) -> Result<OffPlan, Skip> {
    let views = views(inputs, &[]);
    let Some(view) = views.iter().find(|v| v.node.id == node) else {
        let missing = DpmNode {
            id: node,
            ..DpmNode::default()
        };
        return Err(skip(&missing, DpmRefusal::Busy, "no such node"));
    };
    let n = view.node;
    if view.phase != PowerPhase::Active {
        return Err(skip(
            n,
            DpmRefusal::Busy,
            format!("the node is {}", format!("{:?}", view.phase).to_lowercase()),
        ));
    }
    if let Some(other) = views
        .iter()
        .find(|v| v.node.id != node && v.phase.in_transition())
    {
        return Err(skip(
            n,
            DpmRefusal::Busy,
            format!(
                "node {} is {}; one node changes at a time",
                other.node.name,
                format!("{:?}", other.phase).to_lowercase()
            ),
        ));
    }
    let notes = cheap_rules(inputs, &views, view, asker)?;
    simulated_rules(inputs, &views, n, notes)
}

/// 깨울 노드 차례: 시험을 지난 것 → 용량 큰 것 → 유휴 W 작은 것 → 이름
fn wake_order<'a>(views: &[View<'a>]) -> Vec<&'a DpmNode> {
    let mut list: Vec<&DpmNode> = views
        .iter()
        .filter(|v| v.phase == PowerPhase::Standby)
        .filter(|v| v.node.power.as_ref().is_some_and(|p| !p.wake.is_empty()))
        .map(|v| v.node)
        .collect();
    list.sort_by(|a, b| {
        b.status
            .wake_verified
            .is_some()
            .cmp(&a.status.wake_verified.is_some())
            .then(b.capacity_mib.cmp(&a.capacity_mib))
            .then(
                a.idle_w
                    .unwrap_or(f32::MAX)
                    .total_cmp(&b.idle_w.unwrap_or(f32::MAX)),
            )
            .then(a.name.cmp(&b.name))
    });
    list
}

/// 전원 관리자가 지금 할 일을 고른다(순수, 설계 §9·§10): 단계 옮김 → 깨우기(모드 off·빼기·HA·장애·부하·내다보기·자리
/// 모자람) → 깨울 일도 진행 중인 바뀜도 없으면 끄기 하나. `skipped`는 단계가 `active`인 노드마다 첫 거절 까닭이다.
pub fn plan(inputs: &DpmInputs) -> DpmPlan {
    let s = inputs.settings;
    let now = inputs.now;
    let mut out = DpmPlan::default();
    let mut by_name: Vec<&DpmNode> = inputs.nodes.iter().collect();
    by_name.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    let mut transitions = Vec::new();
    for n in by_name {
        if let Some(status) = advance(&n.status, &n.observed, now) {
            transitions.push(Transition {
                node: n.id,
                from: n.status.phase,
                status,
            });
        }
    }
    let views = views(inputs, &transitions);
    let active: Vec<&DpmNode> = views
        .iter()
        .filter(|v| v.active())
        .map(|v| v.node)
        .collect();

    // 깨우기
    let order = wake_order(&views);
    let mut wake: Vec<(&DpmNode, WakeReason)> = Vec::new();
    // 끄기 해제(모드 off·빼기)는 DPM이 재운 노드만 깨운다 — 손으로 넣은 대기(`node standby`·깨우기 시험)는 DPM을 켜지 않은 클러스터에서도
    // 그대로 둔다.
    let released = order.iter().filter(|n| {
        views
            .iter()
            .any(|v| v.node.id == n.id && v.status.by != Some(PowerBy::Manual))
    });
    if s.mode == DpmMode::Off {
        wake.extend(released.map(|n| (*n, WakeReason::ModeOff)));
    } else {
        wake.extend(
            released
                .filter(|n| {
                    n.power
                        .as_ref()
                        .is_some_and(|p| p.dpm == DpmMembership::Exclude)
                })
                .map(|n| (*n, WakeReason::Excluded)),
        );
        let waking: Vec<Uuid> = views
            .iter()
            .filter(|v| v.phase == PowerPhase::Waking)
            .map(|v| v.node.id)
            .collect();
        let free = |wake: &[(&DpmNode, WakeReason)]| {
            order
                .iter()
                .copied()
                .find(|n| !wake.iter().any(|(w, _)| w.id == n.id))
        };
        let failure = views
            .iter()
            .any(|v| !v.node.witness && !v.node.observed.online && v.phase == PowerPhase::Active);
        let ha = inputs.readiness.is_some_and(|l| l != ReadinessLevel::Ok) || !inputs.reserve_ok;
        if failure || ha {
            let mut chosen: Vec<Uuid> = Vec::new();
            loop {
                if !(failure && chosen.is_empty() && waking.is_empty()) {
                    let ids: Vec<Uuid> = waking.iter().chain(&chosen).copied().collect();
                    let sim = (inputs.simulate_on)(&ids);
                    if sim.readiness == ReadinessLevel::Ok && sim.reserve_ok {
                        break;
                    }
                }
                let Some(n) = free(&wake) else { break };
                chosen.push(n.id);
                let reason = if ha {
                    WakeReason::HaReadiness
                } else {
                    WakeReason::NodeFailure
                };
                wake.push((n, reason));
            }
        }
        if wake.is_empty() && waking.is_empty() {
            let on = usize::from(s.on_window_mins);
            let high = f32::from(s.target_high_pct);
            let load = active
                .iter()
                .any(|n| window_all(&n.u_minutes, on, |u| u > high))
                || window_all(&cluster_minutes(&active, on), on, |u| u > s.mid_pct());
            let ahead = [inputs.lookahead.yesterday, inputs.lookahead.last_week]
                .into_iter()
                .flatten()
                .any(|u| u > high);
            // 계획 94-5: GPU 자리를 기다리는 VM이 있으면 그 풀의 장치를 가진 대기 노드를 먼저 깨운다.
            let gpu = order
                .iter()
                .copied()
                .find(|n| n.gpu_wanted && !wake.iter().any(|(w, _)| w.id == n.id));
            if let Some(n) = gpu {
                wake.push((n, WakeReason::InsufficientGpu));
            }
            let reason = if !wake.is_empty() {
                None
            } else if load {
                Some(WakeReason::Load)
            } else if ahead {
                Some(WakeReason::Lookahead)
            } else if inputs.shortfall {
                Some(WakeReason::Shortfall)
            } else {
                None
            };
            if let (Some(reason), Some(n)) = (reason, free(&wake)) {
                wake.push((n, reason));
            }
        }
    }
    out.wake = wake
        .into_iter()
        .map(|(n, reason)| WakePlan {
            node: n.id,
            reason,
            method: n.power.as_ref().map_or(WakeKind::Wol, |p| p.wake[0].kind()),
            auto: match s.mode {
                DpmMode::Off | DpmMode::Auto => true,
                DpmMode::Recommend => {
                    matches!(reason, WakeReason::ModeOff | WakeReason::Excluded)
                        || (reason.safety() && s.auto_wake_for_ha)
                }
            },
        })
        .collect();

    // 끄기
    let off_window = usize::from(s.off_window_mins);
    let low = f32::from(s.target_low_pct);
    let looks = [inputs.lookahead.yesterday, inputs.lookahead.last_week];
    out.hold = if s.mode == DpmMode::Off {
        Some(OffHold::ModeOff)
    } else if !inputs.all_have_dpm {
        Some(OffHold::MixedVersions)
    } else if inputs.upgrading {
        Some(OffHold::Upgrading)
    } else if !out.wake.is_empty() {
        Some(OffHold::Waking)
    } else if views.iter().any(|v| v.phase.in_transition()) {
        Some(OffHold::InTransition)
    } else if active.is_empty()
        || !active
            .iter()
            .all(|n| window_all(&n.u_minutes, off_window, |u| u < low))
    {
        Some(OffHold::NotIdle)
    } else if s.require_history && looks.iter().any(Option::is_none) {
        Some(OffHold::NoHistory)
    } else if looks.iter().flatten().any(|u| *u >= low) {
        Some(OffHold::Lookahead)
    } else {
        None
    };
    let mut passed: Vec<(&View, Vec<String>)> = Vec::new();
    for v in views.iter().filter(|v| v.phase == PowerPhase::Active) {
        match cheap_rules(inputs, &views, v, Asker::Dpm) {
            Ok(notes) if v.active() => passed.push((v, notes)),
            Ok(_) => {}
            Err(sk) => out.skipped.push(sk),
        }
    }
    if out.hold.is_none() {
        passed.sort_by(|(a, _), (b, _)| {
            let (a, b) = (a.node, b.node);
            a.vip
                .cmp(&b.vip)
                .then(a.move_mib.cmp(&b.move_mib))
                .then(b.idle_w.unwrap_or(0.0).total_cmp(&a.idle_w.unwrap_or(0.0)))
                .then(a.name.cmp(&b.name))
        });
        for (v, notes) in passed {
            match simulated_rules(inputs, &views, v.node, notes) {
                Ok(off) => {
                    out.off = Some(off);
                    break;
                }
                Err(sk) => out.skipped.push(sk),
            }
        }
    }
    let name = |id: Uuid| {
        inputs
            .nodes
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.name.as_str())
    };
    out.skipped
        .sort_by(|a, b| name(a.node).cmp(&name(b.node)).then(a.node.cmp(&b.node)));
    out.transitions = transitions.clone();
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// Wake-on-LAN

/// 매직 패킷(0xFF × 6 + MAC × 16 = 102바이트)
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut p = [0xffu8; 102];
    for i in 0..16 {
        p[6 + i * 6..12 + i * 6].copy_from_slice(&mac);
    }
    p
}

/// WoL을 보낼 노드 후보
#[derive(Debug, Clone)]
pub struct WolCandidate<'a> {
    pub node: Uuid,
    pub name: &'a str,
    pub leader: bool,
    pub interfaces: &'a [NodeInterface],
}

/// 고른 보낼 길
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolRoute {
    pub node: Uuid,
    /// 보낼 노드의 인터페이스
    pub iface: String,
    /// 보낼 주소: IPv4는 서브넷 브로드캐스트, IPv6는 링크 전체 노드 `ff02::1`
    pub address: IpAddr,
}

/// `a.b.c.d/n`·`x::y/n`
fn parse_cidr(text: &str) -> Option<(IpAddr, u8)> {
    let (ip, len) = text.split_once('/')?;
    let ip: IpAddr = ip.parse().ok()?;
    let len: u8 = len.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    (len <= max).then_some((ip, len))
}

/// 같은 서브넷인가(링크 로컬 IPv6·루프백은 서브넷으로 치지 않음)
fn same_subnet(a: (IpAddr, u8), b: (IpAddr, u8)) -> bool {
    match (a, b) {
        ((IpAddr::V4(x), lx), (IpAddr::V4(y), ly)) if lx == ly && lx > 0 => {
            let mask = u32::MAX.checked_shl(32 - u32::from(lx)).unwrap_or(0);
            !x.is_loopback() && u32::from(x) & mask == u32::from(y) & mask
        }
        ((IpAddr::V6(x), lx), (IpAddr::V6(y), ly)) if lx == ly && lx > 0 => {
            let mask = u128::MAX.checked_shl(128 - u32::from(lx)).unwrap_or(0);
            let link_local = |a: Ipv6Addr| a.segments()[0] & 0xffc0 == 0xfe80;
            !x.is_loopback() && !link_local(x) && u128::from(x) & mask == u128::from(y) & mask
        }
        _ => false,
    }
}

fn broadcast((ip, len): (IpAddr, u8)) -> IpAddr {
    match ip {
        IpAddr::V4(x) => {
            let host = u32::MAX.checked_shr(u32::from(len)).unwrap_or(0);
            IpAddr::V4(Ipv4Addr::from(u32::from(x) | host))
        }
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1)),
    }
}

/// 대상의 MAC 포트(`target` — 대상 노드의 마지막 인터페이스 목록)와 같은 서브넷에 주소가 있는 켜진 노드를 고른다(설계 §11.2):
/// 리더 먼저 → 이름 순, IPv4 먼저. 없으면 None(그 방법은 실패 — "no awake node shares a subnet").
pub fn wake_sender(
    mac: [u8; 6],
    target: &[NodeInterface],
    candidates: &[WolCandidate],
) -> Option<WolRoute> {
    let port = target
        .iter()
        .find(|i| i.mac.as_deref().and_then(parse_mac) == Some(mac))?;
    let nets: Vec<(IpAddr, u8)> = port
        .addresses
        .iter()
        .filter_map(|a| parse_cidr(a))
        .collect();
    let mut order: Vec<&WolCandidate> = candidates.iter().collect();
    order.sort_by(|a, b| b.leader.cmp(&a.leader).then(a.name.cmp(b.name)));
    for v4 in [true, false] {
        for c in &order {
            for iface in c.interfaces {
                for addr in iface.addresses.iter().filter_map(|a| parse_cidr(a)) {
                    if addr.0.is_ipv4() == v4 && nets.iter().any(|t| same_subnet(*t, addr)) {
                        return Some(WolRoute {
                            node: c.node,
                            iface: iface.name.clone(),
                            address: broadcast(addr),
                        });
                    }
                }
            }
        }
    }
    None
}

/// WoL 깨우기 Task(`node-wake`)가 보낼 것 — 리더가 [`wake_sender`]로 고른 길
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WolSend {
    /// 깨울 노드의 MAC
    pub mac: String,
    /// 보내는 노드의 인터페이스
    pub iface: String,
    /// 보낼 주소(IPv4 서브넷 브로드캐스트, IPv6 `ff02::1`)
    pub address: String,
}

/// WoL 방법의 포트(대기에 들어갈 때 `ethtool -s IF wol g`): 방법의 `iface`, 없으면 이 노드 인터페이스 가운데 그 MAC의 것.
/// WoL이 아니거나 찾지 못하면 None.
pub fn wol_port(method: &WakeMethod, interfaces: &[NodeInterface]) -> Option<String> {
    let WakeMethod::Wol { mac, iface } = method else {
        return None;
    };
    if let Some(iface) = iface {
        return Some(iface.clone());
    }
    let mac = parse_mac(mac)?;
    interfaces
        .iter()
        .find(|i| i.mac.as_deref().and_then(parse_mac) == Some(mac))
        .map(|i| i.name.clone())
}

/// `node-standby`가 노드에서 스스로 보는 사실(설계 §11.1 (1))
#[derive(Debug, Clone, Default)]
pub struct StandbyFacts {
    /// 이 노드 `NodePower`의 단계(없으면 None)
    pub phase: Option<PowerPhase>,
    /// `spec.maintenance`
    pub maintenance: bool,
    /// 이 노드에서 도는 VM(이름)
    pub vms: Vec<String>,
    /// 이 노드로 옮겨 오는 중인 VM(이름)
    pub incoming: Vec<String>,
    /// 이 노드의 다른 끝나지 않은 Task 수
    pub tasks: usize,
}

/// 끌 수 있나: 리더의 판단과 노드의 사실이 어긋나면 그 까닭(Task 실패 글)
pub fn standby_check(f: &StandbyFacts) -> Result<(), String> {
    let list = |names: &[String]| {
        let mut names = names.to_vec();
        names.sort();
        names.join(", ")
    };
    match f.phase {
        None => return Err("the node has no power settings".into()),
        Some(PowerPhase::PoweringOff) => {}
        Some(p) => {
            return Err(format!(
                "the node is {}, not powering_off",
                format!("{p:?}").to_lowercase()
            ));
        }
    }
    if !f.maintenance {
        return Err("the node is not in maintenance".into());
    }
    if !f.vms.is_empty() {
        return Err(format!(
            "{} VM(s) still run here: {}",
            f.vms.len(),
            list(&f.vms)
        ));
    }
    if !f.incoming.is_empty() {
        return Err(format!(
            "{} VM(s) are migrating here: {}",
            f.incoming.len(),
            list(&f.incoming)
        ));
    }
    if f.tasks > 0 {
        return Err(format!("the node has {} other unfinished task(s)", f.tasks));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------
// 아낀 전력·대기 구간(93-6)

/// 대기 한 번에 아낀 Wh(설계 §8.1 `saved_wh` = 대기 시간 × (유휴 W − 대기 W)). 아직 깨어나지 않았으면 `now`까지 센다. 유휴 W를
/// 모르면 없다. 대기 W를 두지 않았으면 0으로 본다.
pub fn saved_wh(
    cycle: &PowerCycle,
    idle_w: Option<f32>,
    standby_w: Option<f32>,
    now: u64,
) -> Option<u64> {
    let idle = idle_w?;
    let saved_w = (idle - standby_w.unwrap_or(0.0)).max(0.0);
    let secs = cycle.on_at.unwrap_or(now).saturating_sub(cycle.off_at);
    Some((f64::from(saved_w) * secs as f64 / 3600.0).round() as u64)
}

/// 닫혔는데 아낀 Wh가 비어 있는 대기 기록에 [`saved_wh`]를 채운다. 무엇이든 채웠으면 참.
pub fn fill_saved(
    status: &mut NodePowerStatus,
    idle_w: Option<f32>,
    standby_w: Option<f32>,
) -> bool {
    let mut changed = false;
    for c in status
        .cycles
        .iter_mut()
        .filter(|c| c.on_at.is_some() && c.saved_wh.is_none())
    {
        c.saved_wh = saved_wh(c, idle_w, standby_w, 0);
        changed |= c.saved_wh.is_some();
    }
    changed
}

/// 노드의 대기 구간 `[off_at, on_at)`(유닉스 초, 오래된 것부터)을 `[from, until)`로 자른다. 아직 대기면 `now`까지다. 93-2
/// `/energy`의 kWh 셈(`energy::integrate`의 `standby_spans`)에 그대로 넘긴다.
pub fn standby_spans(status: &NodePowerStatus, from: u64, until: u64, now: u64) -> Vec<(u64, u64)> {
    status
        .cycles
        .iter()
        .filter_map(|c| {
            let a = c.off_at.max(from);
            let b = c.on_at.unwrap_or(now).min(until);
            (a < b).then_some((a, b))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------------
// 게시판(리더 메모리 — `GET /dpm`, 노드 사이 `ReadPlacement` 답의 `dpm`)

/// 추천·행동의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DpmActionKind {
    /// 대기에 넣기 시작함(비우기)
    Standby,
    /// 깨우기 시작함
    Wake,
    /// 끄기를 되돌림(비우는 중 안전 규칙이 깨짐·깨울 일이 생김)
    Revert,
}

/// `recommend` 모드의 추천 하나(`POST /dpm/recommendations/{id}/apply`가 다시 확인한 뒤 실행)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DpmRecommendation {
    /// 같은 노드·같은 일의 추천이 남아 있는 동안 그대로다(리더가 바뀌면 새로).
    pub id: Uuid,
    pub node: Uuid,
    /// 노드 이름
    pub name: String,
    pub action: DpmActionKind,
    /// 끄기 추천의 계획
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub off: Option<OffPlan>,
    /// 깨우기 추천의 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<WakeReason>,
    /// 처음 추천한 때(유닉스 초)
    pub since: u64,
}

/// 관리자가 한 일(최근 [`MAX_DPM_ACTIONS`]개, 새것이 끝)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DpmAction {
    /// 유닉스 초
    pub at: u64,
    pub node: Uuid,
    /// 노드 이름
    pub name: String,
    pub action: DpmActionKind,
    /// 사람 글(영어)
    pub detail: String,
}

/// 게시판의 최근 행동 수
pub const MAX_DPM_ACTIONS: usize = 20;

/// 리더 전원 관리자의 마지막 판단(메모리 — 리더가 바뀌면 비고 다음 틱에 다시 셈)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DpmBoard {
    /// 마지막 판단(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub computed_at: Option<u64>,
    /// 끄기를 멈춘 클러스터 까닭(없으면 노드 규칙만 봄)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hold: Option<OffHold>,
    /// 켜진 노드들의 지금 사용률 `U`(%, 용량 가중 — 모르면 없다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cluster_u: Option<f32>,
    /// 노드마다 끄기 후보가 아닌 첫 까닭(이름 순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub skipped: Vec<Skip>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub recommendations: Vec<DpmRecommendation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub actions: Vec<DpmAction>,
}

/// 실수 칸(`cluster_u`·`OffPlan.saved_w`)은 늘 유한하다(NaN을 쓰지 않음). `PlacementStatus`가 `Eq`라 둔다.
impl Eq for DpmBoard {}

impl DpmBoard {
    /// 행동을 적는다(오래된 것을 버림).
    pub fn push_action(&mut self, action: DpmAction) {
        self.actions.push(action);
        let over = self.actions.len().saturating_sub(MAX_DPM_ACTIONS);
        self.actions.drain(..over);
    }
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

fn yes() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

macro_rules! defaults {
    ($($f:ident, $is:ident, $t:ty, $v:expr;)*) => {$(
        fn $f() -> $t { $v }
        fn $is(v: &$t) -> bool { *v == $v }
    )*};
}

defaults! {
    d_low, is_d_low, u8, DEFAULT_TARGET_LOW_PCT;
    d_high, is_d_high, u8, DEFAULT_TARGET_HIGH_PCT;
    d_off_window, is_d_off_window, u16, DEFAULT_OFF_WINDOW_MINS;
    d_on_window, is_d_on_window, u16, DEFAULT_ON_WINDOW_MINS;
    d_lookahead, is_d_lookahead, u8, DEFAULT_LOOKAHEAD_HOURS;
    d_min_on_hosts, is_d_min_on_hosts, u8, DEFAULT_MIN_ON_HOSTS;
    d_cooldown, is_d_cooldown, u16, DEFAULT_OFF_COOLDOWN_MINS;
    d_min_on, is_d_min_on, u16, DEFAULT_MIN_ON_MINS;
    d_max_cycles, is_d_max_cycles, u8, DEFAULT_MAX_CYCLES_PER_DAY;
}

#[cfg(test)]
mod tests;
