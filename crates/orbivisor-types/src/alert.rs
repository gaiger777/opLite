//! 경보 규칙과 알림 대상(계획 60 설계 §8·§9). 규칙(`AlertRule`)은 지표 임계값·지속 시간이나 이벤트를 보고, 대상
//! (`NotificationTarget`, admin만 읽음)은 SMTP·webhook 연결 정보와 비밀을 담는다. 경보는 그 일이 일어난 노드가
//! 평가하고(노드 경보, 노드 파일), `NodeOffline`·`BackupJobFailed`만 리더가 평가해 `AlertRule.status.active`에 둔다.
//! 시각은 모두 유닉스 ms다.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::metrics::{NodeSample, VmSample};
pub use crate::physical::LinkRole;
use crate::resource::{Kind, NameError, Resource, ResourceSpec, validate_name};

pub mod expr;
pub mod hw;
pub mod sdn;
pub mod silence;
pub mod tree;

pub use tree::{Locality, Term, TermOn, Truth};

pub type AlertRule = Resource<AlertRuleSpec, AlertRuleStatus>;
pub type NotificationTarget = Resource<NotificationTargetSpec, NotificationTargetStatus>;

/// `for_secs` 최댓값(1일)
pub const MAX_FOR_SECS: u32 = 86_400;
/// `repeat_secs` 기본값(4시간)과 범위(0이면 다시 보내지 않음, 아니면 1분~7일)
pub const DEFAULT_REPEAT_SECS: u32 = 14_400;
pub const MIN_REPEAT_SECS: u32 = 60;
pub const MAX_REPEAT_SECS: u32 = 7 * 86_400;
/// 규칙 하나의 대상 수 상한. 대상이 없는 규칙(0개, 계획 79 — 기능 `alert-safety`)은 화면(`GET /alerts`)에만 울린다.
pub const MAX_RULE_TARGETS: usize = 16;
/// 기본 안전 규칙(계획 79 §2 — [`default_safety_rules`])에 붙는 라벨. 값은 `"true"`다.
pub const DEFAULT_RULE_LABEL: &str = "orbivisor.io/default";
/// 합류한 노드에 API가 남기는 라벨(값: 합류한 시각, 유닉스 ms — 계획 79 `node_joined`)
pub const JOINED_AT_LABEL: &str = "orbivisor.io/joined-at";
/// `node_joined` 경보가 합류 뒤 참으로 남는 시간(1시간 — 지나면 풀린다)
pub const NODE_JOINED_WINDOW_MS: i64 = 3_600_000;
/// `ft_failover` 경보가 넘어간 뒤 참으로 남는 시간(1시간)
pub const FT_FAILOVER_WINDOW_MS: i64 = 3_600_000;
/// `ft_seed_failed`가 울리는, 이어 실패한 횟수
pub const FT_FAILED_STARTS: u32 = 3;
/// `share_nearly_full`이 울리는, 크기 제한에서 쓴 %
pub const SHARE_FULL_PERCENT: f64 = 90.0;
/// `bucket_nearly_full`이 울리는, 크기나 객체 수 제한에서 쓴 %
pub const BUCKET_FULL_PERCENT: f64 = 90.0;
/// `bucket_key_expiring`이 울리기 시작하는, 접근 키의 기한까지 남은 시간(7일)
pub const BUCKET_KEY_WINDOW_MS: u64 = 7 * 24 * 3_600_000;
/// 규칙의 `nodes`·`vms` 목록 상한
pub const MAX_RULE_SUBJECTS: usize = 256;
/// `TaskFailed.ops` 상한
pub const MAX_RULE_OPS: usize = 64;
/// 조건이 거짓인 채 이만큼 지나야 해제한다(깜박임 막기)
pub const RESOLVE_AFTER_MS: i64 = 60_000;
/// SMTP 받는 사람 수 상한
pub const MAX_SMTP_RECIPIENTS: usize = 20;
/// webhook 헤더 수 상한
pub const MAX_WEBHOOK_HEADERS: usize = 16;

// ---- 규칙 ----

/// 경보 규칙 하나
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AlertRuleSpec {
    /// 끄면 평가하지 않고, 활성 경보는 알림 없이 해제한다.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub enabled: bool,
    pub condition: AlertCondition,
    /// 조건이 이만큼(초) 참이어야 알린다(0~86400). 이벤트 조건은 0이다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default = 0, maximum = 86400))]
    pub for_secs: u32,
    pub severity: Severity,
    /// 알릴 `NotificationTarget` 이름(0~16개). 비면 보내지 않고 화면(`GET /alerts`)에만 울린다(계획 79 — 모든 노드가
    /// `alert-safety`를 알 때만).
    pub targets: Vec<String>,
    /// 경보가 이어지는 동안 이만큼(초)마다 다시 알린다. 0이면 다시 보내지 않는다.
    #[serde(
        default = "default_repeat_secs",
        skip_serializing_if = "is_default_repeat"
    )]
    #[cfg_attr(feature = "openapi", schema(default = 14400))]
    pub repeat_secs: u32,
    /// 해제도 알린다(이벤트 조건은 해제가 없다).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub send_resolved: bool,
    /// 이 노드(이름)들만. 비면 모든 노드
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: Vec<String>,
    /// 이 VM(이름)들만(VM 조건만). 비면 모든 VM
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vms: Vec<String>,
}

impl ResourceSpec for AlertRuleSpec {
    const KIND: Kind = Kind::AlertRule;
    type Status = AlertRuleStatus;
}

/// 리더가 평가하는 규칙(`NodeOffline`·`BackupJobFailed`)의 활성 경보만 둔다. 노드 경보는 각 노드 파일에 있다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct AlertRuleStatus {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub active: Vec<ActiveAlert>,
    /// `BackupJobFailed`: 백업 작업(id)마다 이미 알린 마지막 실패 실행의 끝난 시각(ms). 리더가 바뀌어도 같은 실행을 다시
    /// 알리지 않는다.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub notified: BTreeMap<Uuid, i64>,
    /// 평가하는 자리(`node`·`leader`, 계획 82). API 응답에만 채우고 저장하지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub evaluator: Option<String>,
    /// 조건을 식 언어 한 줄로(`node.cpu > 90 for 5m and …`, 계획 82). API 응답에만 채우고 저장하지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub expression: Option<String>,
}

impl AlertRuleStatus {
    /// 응답에만 싣는 계산 칸(`evaluator`·`expression`)을 채운다.
    pub fn describe(&mut self, spec: &AlertRuleSpec) {
        self.evaluator = Some(spec.condition.evaluator().as_str().into());
        self.expression = Some(expr::print_rule(&spec.condition, spec.for_secs));
    }
}

/// 심각도(낮은 것부터)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }
}

impl std::fmt::Display for Severity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 비교
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AlertOp {
    /// 값 > 문턱
    Gt,
    /// 값 < 문턱
    Lt,
}

impl AlertOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gt => "gt",
            Self::Lt => "lt",
        }
    }

    /// `value`가 문턱 `threshold`를 넘었는지
    pub fn holds(self, value: f64, threshold: f64) -> bool {
        match self {
            Self::Gt => value > threshold,
            Self::Lt => value < threshold,
        }
    }
}

/// 노드 지표 규칙의 값
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NodeAlertMetric {
    /// CPU %
    Cpu,
    /// 메모리 사용률 %
    MemPercent,
    /// 데이터 디렉터리 파일 시스템 사용률 %
    FsPercent,
    /// 바이트/초
    DiskRead,
    DiskWrite,
    NetRx,
    NetTx,
    /// CPU·보드 온도의 최댓값 °C(계획 82 — 기능 `hardware-health`)
    TempMax,
    /// 물리 포트의 받기·보내기 오류 합/초(계획 82 — 기능 `hardware-health`)
    NetErrors,
    /// 노드 전력 W(계획 93 — 기능 `power-metrics`)
    PowerW,
}

impl NodeAlertMetric {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::MemPercent => "mem_percent",
            Self::FsPercent => "fs_percent",
            Self::DiskRead => "disk_read",
            Self::DiskWrite => "disk_write",
            Self::NetRx => "net_rx",
            Self::NetTx => "net_tx",
            Self::TempMax => "temp_max",
            Self::NetErrors => "net_errors",
            Self::PowerW => "power_w",
        }
    }

    /// 점 하나에서 이 값. 모르면(또는 전체가 0이면) `None`
    pub fn read(self, s: &NodeSample) -> Option<f64> {
        let v = match self {
            Self::Cpu => s.cpu,
            Self::MemPercent => percent(s.mem_used_mib, s.mem_total_mib),
            Self::FsPercent => percent(s.fs_used_mib, s.fs_total_mib),
            Self::DiskRead => s.disk_read_bps,
            Self::DiskWrite => s.disk_write_bps,
            Self::NetRx => s.net_rx_bps,
            Self::NetTx => s.net_tx_bps,
            Self::TempMax => s.temp_max_c,
            Self::NetErrors => s.net_errors,
            Self::PowerW => s.power_w,
        };
        v.filter(|v| v.is_finite())
    }
}

fn percent(used: Option<u64>, total: Option<u64>) -> Option<f64> {
    match (used, total) {
        (Some(used), Some(total)) if total > 0 => Some(used as f64 * 100.0 / total as f64),
        _ => None,
    }
}

/// VM 지표 규칙의 값
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum VmAlertMetric {
    /// vCPU 대비 %
    Cpu,
    /// QEMU RSS(MiB)
    MemRss,
    /// 바이트/초
    DiskRead,
    DiskWrite,
    DiskReadIops,
    DiskWriteIops,
    NetRx,
    NetTx,
    /// 되찾은 메모리를 되읽는 바이트/초(계획 188 — 기능 `memory-reclaim`)
    MemRefault,
}

impl VmAlertMetric {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::MemRss => "mem_rss",
            Self::DiskRead => "disk_read",
            Self::DiskWrite => "disk_write",
            Self::DiskReadIops => "disk_read_iops",
            Self::DiskWriteIops => "disk_write_iops",
            Self::NetRx => "net_rx",
            Self::NetTx => "net_tx",
            Self::MemRefault => "mem_refault",
        }
    }

    /// 점 하나에서 이 값. 모르면 `None`
    pub fn read(self, s: &VmSample) -> Option<f64> {
        let v = match self {
            Self::Cpu => s.cpu,
            Self::MemRss => s.mem_rss_mib.map(|v| v as f64),
            Self::DiskRead => s.disk_read_bps,
            Self::DiskWrite => s.disk_write_bps,
            Self::DiskReadIops => s.disk_read_iops,
            Self::DiskWriteIops => s.disk_write_iops,
            Self::NetRx => s.net_rx_bps,
            Self::NetTx => s.net_tx_bps,
            Self::MemRefault => s.memory.and_then(|m| m.refault_bps),
        };
        v.filter(|v| v.is_finite())
    }
}

/// 경보 조건
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AlertCondition {
    /// 노드 지표가 문턱을 넘음(그 노드가 5초 점마다 평가)
    NodeMetric {
        metric: NodeAlertMetric,
        op: AlertOp,
        value: f64,
    },
    /// VM 지표가 문턱을 넘음(VM의 노드가 평가)
    VmMetric {
        metric: VmAlertMetric,
        op: AlertOp,
        value: f64,
    },
    /// 풀 사용률(%)이 `percent`를 넘음(로컬 풀은 그 노드, 공유 풀은 `ready`인 온라인 노드 가운데 id가 가장 작은
    /// 노드가 평가)
    PoolUsage { percent: f64 },
    /// 노드가 오프라인(리더가 평가)
    NodeOffline,
    /// VM `phase: failed`(VM의 노드가 평가)
    VmFailed,
    /// Task가 실패함(이벤트, Task의 노드가 평가). `ops`(Task 종류, 예: `vm-start`)가 비면 모든 Task
    TaskFailed {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        ops: Vec<String>,
    },
    /// HA 복구 Task(`vm-ha-recover`)가 끝남(이벤트)
    HaRecovery,
    /// 백업 작업 실행이 실패함(이벤트, 리더가 평가)
    BackupJobFailed,
    /// SDN 중앙(OVN NB·SB) 정족수를 잃음(계획 67, 리더가 평가, 대상 SDN)
    SdnQuorumLost,
    /// 중앙 노드의 NB·SB가 꺼짐·후보이거나 노드가 오프라인(계획 67, 리더, 대상 노드)
    SdnCentralDown,
    /// chassis로 구성된 온라인 노드의 ovn-controller가 꺼짐·구성 중(계획 67, 리더, 대상 노드)
    SdnChassisDown,
    /// 바깥이 있는 라우터에 게이트웨이 후보가 없거나 모두 오프라인(계획 67, 리더, 대상 라우터)
    SdnGatewayUnavailable,
    /// 라우터의 활성 게이트웨이 chassis가 바뀜(이벤트, 계획 67, 리더, 대상 라우터)
    SdnGatewayFailover,
    /// OVN NB 동기화가 실패하거나 멈춤, 또는 잠금 표가 맞지 않는 노드가 있음(계획 67, 리더, 대상 SDN)
    SdnSyncFailed,
    /// 설정한 physnet(옮기기 다리 포함)이 준비되지 않음(계획 67, 리더, 대상 노드)
    SdnPhysnetNotReady,
    /// 부하 분산기의 건강 검사 멤버가 죽음(계획 67, 리더, 대상 부하 분산기)
    SdnLbMemberDown,
    /// 부하 분산기의 리스너 하나에 살아 있는 대상이 하나도 없음(계획 178, 리더, 대상 부하 분산기). 기능 `lb-metrics`
    SdnLbNoMembers,
    /// 자동 확장이 최대 수인데 늘리기 조건이 이어짐(계획 178, 리더, 대상 부하 분산기). 기능 `lb-metrics`
    SdnLbAutoscaleMax,
    /// 부하 분산기의 TLS 리스너에 붙은 인증서가 `days`일 안에 끝남(계획 178-3, 리더, 대상 부하 분산기). 기능 `lb-tls`
    SdnLbCertificateExpiring {
        #[serde(default = "default_expiring_days")]
        #[cfg_attr(feature = "openapi", schema(default = 14, minimum = 1, maximum = 365))]
        days: u16,
    },
    /// 부하 분산 프록시가 지난 5분에 낸 HTTP 답 가운데 5xx가 `percent`% 이상(계획 178-4, 리더, 대상 부하 분산기). 답이
    /// 20개보다 적으면 거짓이다. 기능 `lb-proxy`
    SdnLbServerErrors {
        #[serde(default = "default_error_percent")]
        #[cfg_attr(feature = "openapi", schema(default = 5, minimum = 1, maximum = 100))]
        percent: u8,
    },
    /// SDN 자동 관리(계획 92)의 노드 일(chassis 설치·첫 세우기·중앙 더하기)이 두 번 넘게 실패했거나 영구 오류로 멈춤(리더,
    /// 대상 노드 — `SdnStatus.auto.nodes`). 자동 관리가 없으면 대상이 없다. 기능 `sdn-builtin`
    SdnAutoFailed,
    /// 백업의 마지막 검증이 실패함(계획 68, 리더, 대상 백업 — 다시 검증해 통과하거나 백업을 지우면 풀림)
    BackupVerifyFailed,
    /// 백업 저장소에 닿지 않음(계획 68, 리더가 노드 보고 `backup_stores`로 평가, 대상 저장소)
    BackupStoreUnavailable,
    /// 저장소 백업이 의심으로 판정됨(계획 78 §5.2 — 바뀐 양·압축률이 평소와 크게 다름, 리더, 대상 백업 — 오탐으로 표시하거나
    /// 백업을 지우면 풀림)
    BackupSuspicious,
    /// 이 노드 공개 리스너의 인증서(출처가 무엇이든)나 내부 노드 인증서가 `days`일 안에 만료됨(계획 73, 노드가 평가,
    /// 대상 노드)
    CertificateExpiring {
        #[serde(default = "default_expiring_days")]
        #[cfg_attr(feature = "openapi", schema(default = 14, minimum = 1, maximum = 365))]
        days: u16,
    },
    /// ACME 주문이 `failures`번 넘게 이어 실패함(계획 73, 리더, 대상 인증서)
    CertificateRenewFailed {
        #[serde(default = "default_renew_failures")]
        #[cfg_attr(feature = "openapi", schema(default = 3, minimum = 1, maximum = 100))]
        failures: u32,
    },
    /// 적용 묶음의 선언과 실제가 다름(계획 73, 리더, 대상 묶음)
    ApplySetDrift,
    /// 노드의 포트 링크가 끊김(계획 75, 리더가 노드 상태 `interfaces`·`known_ports`로 평가, 대상 노드 — 경보 키에 포트).
    /// `role`이 `uplink`(기본)면 업링크(브리지·본딩 아래)·underlay·주소를 가진 포트(스토리지·관리·클러스터 링크망)와
    /// 네트워크가 실리는데 관리자가 내린 브리지, `any`면 그에 더해 이더넷·VLAN 포트 모두를 본다. 노드가 기억하는 포트는
    /// 주소를 잃거나 사라져도 그 역할 그대로 끊김이다. 기본은 본딩 구성 포트를 따로 내지 않고(본딩이 끊기면 본딩 이름 하나),
    /// `ports`(`*`·`?` 글롭, 예: `eno*`)가 있으면 그 이름에 맞는 포트만 보되 본딩 구성 포트도 본다
    /// ([`crate::physical::link_faults`]).
    NodeLinkDown {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        ports: Option<String>,
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        role: LinkRole,
        /// 기억한 속도보다 낮게 붙은 포트도 참(계획 82 §7.4 — 기능 `hardware-health`, [`crate::physical::speed_drops`])
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(feature = "openapi", schema(default))]
        speed_drop: bool,
    },
    /// 본딩이 저하됨(구성 포트 일부가 끊기거나 사라지거나 LACP·속도가 어긋나 이중화를 잃음, 계획 75, 리더, 대상 노드 —
    /// [`crate::physical::bond_faults`]). 본딩이 통째로 끊기면 새로 내지 않고(`node_link_down`이 본딩 이름으로 냄), 이미
    /// 울린 경보는 풀지 않고 끊긴 동안 그대로 둔다(문구 `bond0 down on …`). 다시 저하로 돌아오면 `node_link_down`만 풀린다.
    BondDegraded,
    /// 복구 계획의 VM 가운데 복구 지점이 없거나 RPO 목표보다 오래된 것이 있음(계획 76, 리더가 계획 `status.protection`으로
    /// 평가, 대상 복구 계획 — 계획마다 경보 하나). `plans`가 비면 모든 계획
    DrRpoExceeded {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        plans: Vec<String>,
    },
    /// DR 실행(시험·장애 조치·뒷정리)이 `failed`·`partial`로 끝남, 또는 도는 실행이 30분 넘게 나아가지 않음("stalled")
    /// (이벤트, 계획 76, 리더, 대상 복구 계획). `plans`가 비면 모든 계획
    DrRunFailed {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        plans: Vec<String>,
    },
    /// 재해 장애 조치 뒤 운영 클러스터(원격)가 다시 닿는데 이곳에 되살린 VM이 운영 쪽에서 아직 멈추지 않음(계획
    /// `status.source_fence_pending` — 같은 VM이 두 벌 돌 수 있다, 계획 76 리뷰 1, 리더, 대상 복구 계획). `plans`가 비면 모든
    /// 계획. `POST /dr-plans/{key}/actions/fence-source`가 풀어 준다.
    DrSourceReturned {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        plans: Vec<String>,
    },
    /// 연속 복제가 잇달아 세 번 실패했거나 사람이 손대야 이어 감(계획 196, 기능 `dr-replication`, 리더, 대상 복구 계획 — 계획마다
    /// 경보 하나). 일시 중지한 복제와 장애 조치한 복제는 보지 않는다. `plans`가 비면 모든 계획
    DrReplicaFailed {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        plans: Vec<String>,
    },
    /// 노드가 클러스터에 합류함(계획 79, 리더, 대상 노드). 합류를 받은 API가 노드에 남긴 [`JOINED_AT_LABEL`]로 보고, 합류
    /// 뒤 [`NODE_JOINED_WINDOW_MS`] 동안 참이라 한 번 울리고 그 뒤 풀린다(클러스터를 만든 첫 노드와 이 판 전에 합류한
    /// 노드는 라벨이 없어 울리지 않는다). 합류 토큰은 노드 루트와 같으므로 모르는 합류를 알아차리게 한다.
    NodeJoined,
    /// 전원 공급 장치 이중화를 잃음(계획 82 §7.4 — 기능 `hardware-health`, 노드 레코드 `status.hardware`로 정함, 대상 노드):
    /// BMC·IPMI가 이중화 상실을 알리거나 PSU 부품이 둘 이상인데 정상이 하나 이하
    HwPsuRedundancyLost,
    /// PSU 부품이 위험(`critical`) — 하나짜리 규칙은 부품마다 경보(`AlertSubject.component`)
    HwPsuFailed,
    /// 팬 부품이 위험
    HwFanFailed,
    /// 온도 부품이 `level` 이상(BMC·칩의 문턱)
    HwTemperature {
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        level: HwLevel,
    },
    /// 디스크 부품이 `level` 이상(SMART 실패·섹터 증가·NVMe 경고), 또는 NVMe 마모가 `wear_percent` 이상
    HwDiskFailing {
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        level: HwLevel,
        #[serde(default = "default_wear_percent")]
        #[cfg_attr(feature = "openapi", schema(default = 90, minimum = 1, maximum = 100))]
        wear_percent: u8,
    },
    /// 메모리 정정 불가 오류(ECC UE)가 있는 모듈, 또는 지난 1시간 정정 오류가 `corrected_per_hour` 이상(0이면 정정 불가만)
    HwMemoryErrors {
        #[serde(default = "default_corrected_per_hour")]
        #[cfg_attr(
            feature = "openapi",
            schema(default = 10, minimum = 0, maximum = 100000)
        )]
        corrected_per_hour: u32,
    },
    /// RAID 부품(mdraid·BMC 저장 장치)이 주의 이상(저하·재구성)
    HwRaidDegraded,
    /// 설정한 BMC를 세 번 이어 읽지 못함
    HwBmcUnreachable,
    /// 그 밖의 센서(`kinds`, 비면 전압·프로세서·섀시·그 밖)가 `level` 이상
    HwSensor {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        kinds: Vec<crate::hardware::ComponentKind>,
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        level: HwLevel,
    },
    /// IPMI SEL·Redfish 로그에 `level` 이상 새 항목(이벤트, 노드 레코드의 `last_event`)
    HwEvent {
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        level: HwLevel,
    },
    /// 리스를 잃은(오프라인) 노드의 BMC가 전원이 꺼졌다고 답함(계획 82 §7.4 — 리더가 노드의 `NodeFence` 방법으로 전원만
    /// 읽는다. 펜싱 설정이 없으면 모름)
    NodePowerOff,
    /// 관찰 모드 HA 검사가 대응했을 일을 기록함(계획 82 §8.4 — 기록 Task `ha-check-observe`, 이벤트, 리더, 대상 노드 — 기능
    /// `rule-builder`). 트리에 넣지 않는다(리더가 한 번 보내는 이벤트).
    HaCheckObserved,
    /// 묶음: 항이 모두 참(그리고, 계획 82 §3 — 기능 `rule-builder`). 항 2~16개, 모든 잎이 같은 대상을 본다([`tree`]).
    All { of: Vec<Term> },
    /// 묶음: 항 가운데 하나라도 참(또는). 항 2~16개
    Any { of: Vec<Term> },
    /// 묶음: 항(한 개 — 배열 한 칸)이 거짓(아님)
    Not { of: Vec<Term> },
    /// HA 대비 판정(N+1, 계획 81 §3.7)이 모자람: 이 노드가 죽으면 켜지 못하는 HA VM이 있음(`level: insufficient`, 기본), 또는
    /// 그에 더해 넘침·규칙 위반이 있음(`degraded`). 리더가 미리 고를 때마다(HA 관리자의 마지막 결과) 평가한다(대상 노드 —
    /// "이 노드가 죽으면"). 리더가 복구 중이거나 결과가 낡았으면 그대로 둔다.
    HaCapacityInsufficient {
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        level: HaAlertLevel,
    },
    /// 용량 예측(계획 81 §3.7)이 `days`일 안에 가득 참(80 % 구간의 이른 끝)이거나 이미 가득 참. 리더가 1시간마다 받은 예측
    /// (기본 창 28일)으로 평가한다(대상 클러스터·노드·풀). `resources`가 비면 실제 셋(`cpu`·`memory`·`pool_used`) — 할당·
    /// 프로비전은 넘쳐도 실패가 아니다. `low_confidence`·`insufficient_data`는 울리지 않는다. `nodes`가 있으면 그 노드의
    /// 예측만 본다(클러스터·풀은 보지 않음).
    CapacityRunway {
        #[serde(default = "default_runway_days")]
        #[cfg_attr(feature = "openapi", schema(default = 30, minimum = 1, maximum = 365))]
        days: u16,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        resources: Vec<RunwayResource>,
    },
    /// 노드의 할당이 오버커밋 한도를 넘음(계획 86 — 기능 `overcommit`, 리더, 대상 노드): 켜기로 된 VM의 공유 vCPU나 보통
    /// 메모리가 그 노드의 설정 비율로 센 할당 가능을 넘는다. 비율을 지금 할당 아래로 낮췄거나 HA 비상 복구가 넘겨 켰을 때다
    /// — 도는 VM은 그대로, 새 켜기·옮겨 오기만 막힌다. 한도가 없으면(설정 없음) 울리지 않는다. 온라인 노드만 본다.
    OvercommitExceeded {
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        resource: OvercommitResource,
    },
    /// API 토큰이 `days`일 안에 만료됨(계획 88 §13 — 기능 `k8s-integration`, 리더, 대상 토큰). 만료가 없는 토큰은 울리지 않고,
    /// 지난 토큰은 정리 작업이 지우면 풀린다.
    TokenExpiring {
        #[serde(default = "default_token_days")]
        #[cfg_attr(feature = "openapi", schema(default = 30, minimum = 1, maximum = 365))]
        days: u16,
    },
    /// VM의 관측 NIC에서 `within_secs`(60~3600초, 1분 칸 단위로 올림) 안에 막힌(`deny`, 기본) 또는 막힐 뻔한(`would_deny` —
    /// 기록만 그룹) 새 연결이 `min`개 이상(계획 89 §9.4 — 기능 `flow-observe`, VM의 노드가 흐름 수집기의 분 칸으로 평가,
    /// 대상 VM). 관측되지 않는 NIC는 기록이 없어 세지 않는다. 값은 센 수. 트리에 넣지 않는다.
    FlowDenied {
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        verdict: FlowDeniedVerdict,
        #[serde(default = "default_flow_min")]
        #[cfg_attr(
            feature = "openapi",
            schema(default = 1, minimum = 1, maximum = 1000000)
        )]
        min: u32,
        #[serde(default = "default_flow_within")]
        #[cfg_attr(
            feature = "openapi",
            schema(default = 300, minimum = 60, maximum = 3600)
        )]
        within_secs: u32,
    },
    /// 한 클러스터 안 두 노드가 같은 공유 LVM 풀(같은 VG)에 같은 sanlock host_id를 알림(계획 91-4 §9.6 — 기능
    /// `lvm-shared-identity`, 리더가 노드 상태 `pools.*.shared_vg`로 평가, 대상 풀). 같은 VG를 보는 호스트의 host_id가
    /// 겹치면 sanlock이 LV 잠금을 지키지 못한다(준비 판정은 sanlock의 거절에 맡긴다).
    PoolLockHostConflict,
    /// 공유 LVM 풀로 가는 경로가 일부 끊김(계획 181 — 기능 `san-connect`, 리더가 노드 상태의 iSCSI 세션 수·NVMe 경로로 평가,
    /// 대상 풀). 모두 끊긴 노드는 풀이 준비 안 됨이라 세지 않는다.
    PoolPathDown,
    /// 대기 노드가 깨어나지 않음(계획 93 §8.2 — 기능 `dpm`, 리더가 `NodePower.status`와 전원 관리자의 BMC 읽기로 평가, 대상
    /// 노드): 단계 `wake_failed`(15분 안에 어느 깨우기 방법으로도 돌아오지 않음 — 손으로 깨우거나 노드가 돌아오면 풀림), 또는
    /// `standby`인데 BMC가 켜졌다고 15분 넘게 답하면서 노드가 등록하지 않음("powered on but did not join").
    NodeWakeFailed,
    /// 치명 Xid(계획 94-6 §10.4 — 기능 `gpu`, 그 노드가 5초 표본으로 평가, 대상 노드·부품 GPU 주소): 지난 1시간 안에
    /// `critical_set`(비면 [`CRITICAL_XIDS`])의 Xid가 났다. 79(GPU fell off the bus)는 노드를 다시 시작해야 한다.
    GpuXid {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "openapi", schema(default))]
        critical_set: Vec<u64>,
    },
    /// 비정정 ECC 오류(계획 94-6 — 기능 `gpu`, 노드): 드라이버를 올린 뒤의 비정정 오류 수가 0보다 크다(GPU 리셋·드라이버를
    /// 다시 올리면 풀림).
    GpuEccUncorrectable,
    /// GPU 온도(계획 94-6 — 기능 `gpu`, 노드): `celsius`를 넘음. 없으면 NVML 최대 동작 온도 − 5 ℃, 그것도 모르면 85 ℃.
    GpuTemperature {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        celsius: Option<f64>,
    },
    /// 풀 장치가 노드 목록에서 사라짐(계획 94-6 — 기능 `gpu`, 리더가 Raft로 평가, 대상 노드·부품 GPU 주소): 풀이 손으로 고른
    /// 장치나 VM에 할당된 장치가 온라인 노드의 `NodeStatus.gpus`에 없다.
    GpuMissing,
    /// GPU 풀 자리가 다 참(계획 94-6 — 기능 `gpu`, 리더, 대상 GPU 풀): 프로필 남은 자리가 0이고 그 풀·프로필을 청구한 VM이
    /// 켜지기를 기다린다(켜기로 되어 있으나 돌지 않음).
    GpuPoolExhausted,
    /// 노드가 키 공급자의 지금 KEK를 갖지 못함(계획 103-4 — 기능 `disk-encryption`, 리더가 노드 상태
    /// `crypto.provider_errors`로 평가, 대상 노드): kmip은 KMS에 닿지 않거나 거절됨, builtin은 어느 온라인 노드에도 없음.
    /// 그 노드는 그 공급자의 암호화 VM을 켜지 못한다(배치가 거름). 값 글은 공급자와 까닭.
    KeyProviderUnreachable,
    /// 노드가 잠금 모드를 따르지 않음(계획 104 §2.4 — 기능 `lockdown`, 리더가 노드 상태 `lockdown`으로 평가, 대상 노드): 설정
    /// 모드가 `off`가 아닌데 노드가 비상 해제 중(`overridden`)이거나 맞추지 못함(`error`). 값 글은 까닭.
    NodeLockdownOverridden,
    /// 노드가 신뢰되지 않음(계획 105 §3.5 — 기능 `host-trust`, 리더가 `NodeTrust` 판정으로 평가, 대상 노드): 설정
    /// `host_trust.mode`가 `off`가 아니고 판정이 `untrusted`(quote 어긋남·TPM 키 바뀜·PCR 바뀜). 값 글은 까닭.
    NodeUntrusted,
    /// 노드가 아직 승인되지 않음(계획 105 §3.5 — 기능 `host-trust`, 리더, 대상 노드): 모드가 `off`가 아니고 판정이
    /// `unapproved` — 합류한 새 노드를 승인하라는 알림.
    NodeTrustUnapproved,
    /// 노드에서 모르는 파일이 실행됨(계획 170 — 기능 `exec-watch`, 리더가 노드 상태 `exec_watch`로 평가, 대상 노드): 믿는 키로
    /// 서명된 꾸러미의 것도, 승인한 것도 아닌 파일이 있거나, 감시를 켰는데 노드가 감시하지 못함. 값 글은 파일이나 까닭.
    NodeUnknownExecutable,
    /// 노드의 실행 기록이 TPM과 맞지 않거나, 확인하던 노드가 기록을 보내지 않음(계획 170-2 — 기능 `exec-watch`, 리더, 대상
    /// 노드). 값 글은 까닭.
    NodeExecLogTampered,
    /// 노드가 새 인증서의 서명을 기다림(계획 171 §5 — 기능 `ca-lock`, 리더가 서명 요청으로 평가, 대상 노드): CA 키가 잠겨 관리자가
    /// `orbivisorctl cluster ca sign`으로 서명해야 한다. 값 글은 까닭.
    CaRequestWaiting,
    /// 노드가 저장된 비밀을 푸는 지금 키를 갖지 못함(계획 172 — 기능 `sealed-secrets`, 리더가 노드 상태 `crypto.ready_keks`로 평가,
    /// 대상 노드): 그 노드에서는 저장된 비밀번호를 쓰는 로그인·백업·HA 차단이 되지 않는다. VM은 그대로 돈다.
    NodeSecretsLocked,
    /// 노드 간 암호화(계획 182 — 기능 `wire-encryption`, 리더, 대상 노드): 온라인 노드가 지금 단계를 마치지 못했거나 다른 노드와
    /// WireGuard로 연결되지 않음. 다 켜진 클러스터에서는 그 노드들의 VM끼리 통신하지 못한다. 값 글은 까닭.
    WireEncryptionFailed,
    /// 포트 미러링이 복사하지 못함(계획 183 — 기능 `port-mirror`, 리더가 노드 상태 `mirrors`로 평가, 대상 노드): 대상 VM이 없거나
    /// 꺼졌거나 노드가 장치를 두지 못했다. 원본 통신은 그대로다. 값 글은 미러링 이름과 까닭.
    PortMirrorFailed,
    /// 라우터의 BGP 세션이 끊김(계획 184 — 기능 `router-bgp`, 리더가 노드 상태 `bgp`로 평가, 대상 게이트웨이 노드): 이웃과 연결되지
    /// 않았거나 노드가 FRR을 돌리지 못한다. 그 라우터의 주소가 물리망에 알려지지 않는다. 값 글은 라우터와 이웃·까닭.
    RouterBgpDown,
    /// 노드의 EVPN 세션이 하나도 없음(계획 185 — 기능 `evpn-zone`, 리더가 노드 상태 `evpn`으로 평가, 대상 노드): 그 노드의 VM은 물리망에
    /// 이어진 네트워크에서 클러스터 밖과 통신하지 못한다. 값 글은 까닭.
    EvpnDown,
    /// 노드에 설치하지 않은 심각·중요 보안 공지가 있음(계획 199 — 기능 `os-patching`, 리더가 노드 상태 `os_patches`로 평가, 대상
    /// 노드). 심각도를 알려 주지 않는 apt 노드는 보안 업데이트가 있으면 울린다. 기본 규칙은 없다. 값 글은 수와 할 일.
    OsSecurityUpdates,
    /// 노드 내장 DHCP가 tap에 소켓을 열지 못함(계획 107 §5.3 — 기능 `kernel-ipam`, 리더가 노드 상태 `dhcp.errors`로 평가,
    /// 대상 노드): 그 tap의 게스트는 DHCP로 주소를 받지 못한다. 값 글은 tap과 까닭.
    DhcpFailing,
    /// 복구 시험이 `failed`로 끝남 — 모든 백업 후보가 부팅 검증에 실패함(계획 108 §6 — 기능 `recovery-check`, 리더, 대상
    /// 복구 시험 — 시험을 지우면 풀림). 기본 규칙은 없다.
    RecoveryCheckFailed,
    /// 복구 증명 일정이 맡는 VM 가운데 마지막 시험이 실패한 것이 있음(계획 202 — 기능 `recovery-proof`, 리더, 대상 일정). 그 VM을 다시
    /// 증명하면 풀린다. 값 글은 VM과 까닭.
    RecoveryProofFailed,
    /// 복구 증명의 기한(`max_age_days`)이 지난 VM이 있음(계획 202 — 기능 `recovery-proof`, 리더, 대상 일정). 값 글은 VM 이름.
    RecoveryProofOverdue,
    /// VM에 열린 랜섬웨어 사건이 있음(계획 203 — 기능 `ransomware-guard`, 리더, 대상 VM). 사건을 닫으면 풀린다. 값 글은 까닭과 막은 상태.
    RansomwareSuspected,
    /// AI가 낸 조치 제안이 사람의 승인을 기다림(계획 204 — 기능 `ai-remediation`, 리더, 대상 조치 제안). 승인·거절하거나 기한이 지나면
    /// 풀린다. 값 글은 조치와 대상.
    RemediationWaiting,
    /// 신뢰된 노드를 요구하는 VM이 신뢰되지 않은 노드에서 돎(계획 205 — 기능 `trust-placement`, 리더, 대상 VM). 신뢰된 노드로 옮기거나 노드를
    /// 다시 승인하면 풀린다. 값 글은 요구가 온 곳과 노드, 까닭.
    VmTrustViolated,
    /// 노드가 불안정함(계획 117 §b — 기능 `ha-flap`, 리더가 노드 상태 `unstable`로 평가, 대상 노드): 플랩 창 안의 리스 끊김이
    /// 문턱(설정 `ha_flap`, 기본 10분에 3번) 이상이다. 창이 지나 끊김이 문턱 아래로 줄면 풀린다. 값 글은 끊김 수.
    NodeUnstable,
    /// 원격 연결의 저장한 토큰이 곧 끝나는데 자동 교체가 안 됨(계획 122 §5 — 기능 `api-token-policy`, 리더가 원격 상태
    /// `token`으로 평가, 대상 원격): 남은 기간이 `days`일 이하이고 교체 불가 토큰이거나 교체가 실패 중, 또는 자동 교체 계열의
    /// 끝이 30일 안(사람이 다시 인증). 교체가 되면 울리지 않는다. 값 글은 까닭.
    RemoteTokenExpiring {
        #[serde(default = "default_remote_token_days")]
        #[cfg_attr(feature = "openapi", schema(default = 14, minimum = 1, maximum = 365))]
        days: u16,
    },
    /// 영역의 IdP 연결이 곧 끊길 수 있음(계획 193 — 기능 `saml-scim`, 리더, 대상 영역): SAML 서명 인증서나 SCIM 토큰이 모두
    /// `days`일 안에 만료된다. 새것을 함께 등록해 두면 울리지 않는다. 값 글은 무엇이 언제 끝나는지.
    RealmCredentialExpiring {
        #[serde(default = "default_realm_credential_days")]
        #[cfg_attr(feature = "openapi", schema(default = 30, minimum = 1, maximum = 365))]
        days: u16,
    },
    /// 교체된 API 토큰이 유예 뒤에 다시 쓰여 그 계열을 폐기함(계획 122 §3.4 — 기능 `api-token-policy`, 리더, 대상 토큰): 토큰이
    /// 새어 나갔을 수 있다. 표시는 30일 남고, 사람이 토큰 목록에서 지우면 풀린다.
    TokenReuseDetected,
    /// 노드의 감사 로그 해시 사슬이 깨짐(계획 127-1 — 기능 `audit-chain`, 리더가 노드 상태 `audit.broken`으로 평가, 대상 노드):
    /// 노드가 켤 때와 1시간마다 자기 로그를 확인해 고친·지운·끼워 넣은 줄이나 닻보다 짧은 로그를 찾았다. 값 글은 까닭.
    AuditChainBroken,
    /// 노드의 구성 요소 판이 높음 이상 권고에 걸림(계획 143-5b — 기능 `security-advisories`, 리더가 가져온 권고 파일과 노드 상태
    /// `components`로 평가, 대상 노드): 노드마다 한 건이고 값 글은 걸린 권고(id·구성 요소·지금 판·고친 판). 판을 올리거나 고친
    /// 권고 파일을 가져오면 풀린다.
    SecurityAdvisory,
    /// 노드가 감사 로그를 쓰지 못함(계획 151-2 — 기능 `audit-hardening`, 리더가 노드 상태 `audit.failing`으로 평가, 대상 노드).
    /// 값 글은 까닭. 다시 쓰이면 풀린다.
    AuditWriteFailed,
    /// 노드의 디스크가 감사 기록을 정한 기간만큼 담지 못함(계획 151-3 — 기능 `audit-hardening`, 리더가 노드 상태
    /// `audit.retention.short`로 평가, 대상 노드).
    AuditRetentionShort,
    /// 켜져 있는 무중단 이중화 VM이 보호되지 않음(계획 177 — 기능 `vm-ft`, 리더가 VM 상태 `ft`로 평가, 대상 VM). 사용자가 푼
    /// 것은 뺀다. 값 글은 까닭
    FtUnprotected,
    /// 무중단 이중화 VM이 다른 노드로 넘어감(계획 177, 리더, 대상 VM). 넘어간 뒤 [`FT_FAILOVER_WINDOW_MS`] 동안 참이라 한 번
    /// 울리고 풀린다. 유지보수 중인 노드에서 넘어온 것은 세지 않는다.
    FtFailover,
    /// 다시 이중화하기가 [`FT_FAILED_STARTS`]번 이어 실패함(계획 177, 리더, 대상 VM). 보호되거나 사용자가 풀면 풀린다.
    FtSeedFailed,
    /// 켜진 VM의 USB 장치가 이어지지 않음(계획 187 — 기능 `usb-redirect`, 리더가 VM 상태 `usb`로 평가, 대상 VM). 값 글은 장치와
    /// 까닭
    UsbDisconnected,
    /// 링크가 있던 FC HBA 포트가 끊김(계획 189 — 기능 `fc-san`, 리더가 노드 상태 `san.fc`로 평가, 대상 노드). 값 글은 끊긴 포트들
    NodeFcPortDown,
    /// Orbivisor가 만든 CephFS에 active MDS가 없음(계획 194 — 기능 `ceph-fs`, 리더가 Ceph 상태 `fs_trouble`로 평가, 대상 풀): 그 풀의
    /// 읽기·쓰기가 모두 멈춘다. 값 글은 MDS 노드들
    CephFsDown,
    /// 그 CephFS에 standby MDS가 없음(계획 194, 리더, 대상 풀): active MDS의 노드가 죽으면 풀이 멈춘다. 값 글은 까닭
    CephFsNoStandby,
    /// 공유 폴더가 크기 제한의 [`SHARE_FULL_PERCENT`] % 넘게 참(계획 194 2부 — 기능 `shared-folders`, 리더가 공유 폴더 상태로 평가,
    /// 대상 공유 폴더). 값은 쓴 %
    ShareNearlyFull,
    /// 켜진 VM의 공유 폴더 서비스가 끝나 그 폴더를 쓸 수 없음(계획 194 2부, 리더가 VM 상태 `failed_shares`로 평가, 대상 VM). 껐다 켜면
    /// 풀린다. 값 글은 폴더들
    ShareFailed,
    /// 버킷이 크기나 객체 수 제한의 [`BUCKET_FULL_PERCENT`] % 넘게 참(계획 195 2부 — 기능 `s3-buckets`, 리더가 버킷 상태로 평가, 대상
    /// 버킷). 꽉 차면 올릴 수 없다. 값은 쓴 %
    BucketNearlyFull,
    /// 버킷의 살아 있는 접근 키의 기한이 [`BUCKET_KEY_WINDOW_MS`] 안임(계획 195 2부, 리더, 대상 버킷). 교체로 물러나는 키는 보지 않는다.
    /// 값 글은 키 이름들
    BucketKeyExpiring,
    /// 답하는 S3 게이트웨이가 하나도 없음(계획 195 — 기능 `ceph-s3`, 리더가 Ceph 상태 `rgw`·`rgw_down`과 노드의 온라인으로 평가,
    /// 대상 클러스터): 모든 버킷을 쓸 수 없다. 값 글은 까닭
    S3Down,
    /// S3 게이트웨이 하나가 답하지 않음(계획 195, 리더, 대상 그 게이트웨이의 노드). 유지보수 중인 노드는 세지 않는다. 값 글은 까닭
    S3GatewayDown,
}

/// 자동 교체 계열 끝을 미리 알리는 기간(초, `remote_token_expiring`)
pub const ROTATION_END_WARN_SECS: u64 = 30 * 86_400;

/// 기본 치명 Xid 표(계획 94-6 §10.4, NVIDIA "XID Errors" 문서): 48 DBE ECC, 63·64 ECC 페이지 은퇴·행 다시 매핑, 74 NVLink,
/// 79 GPU fell off the bus, 92 높은 단일 비트 ECC, 94·95 격리된·격리되지 않은 ECC
pub const CRITICAL_XIDS: [u64; 8] = [48, 63, 64, 74, 79, 92, 94, 95];

/// `gpu_xid`가 참으로 남는 시간(지난 Xid 뒤 1시간)
pub const GPU_XID_WINDOW_MS: i64 = 3_600_000;

/// `gpu_temperature` 문턱을 모를 때(NVML 최대 동작 온도도 없음)
pub const GPU_TEMP_FALLBACK_C: f64 = 85.0;

/// `flow_denied`가 세는 판정
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FlowDeniedVerdict {
    /// 막힌 새 연결
    #[default]
    Deny,
    /// 기록만 그룹이 막지 않았지만 집행이었다면 막혔을 새 연결
    WouldDeny,
}

impl FlowDeniedVerdict {
    /// 흐름 판정
    pub fn verdict(self) -> crate::flow::Verdict {
        match self {
            Self::Deny => crate::flow::Verdict::Deny,
            Self::WouldDeny => crate::flow::Verdict::WouldDeny,
        }
    }
}

/// `overcommit_exceeded`가 보는 자원
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum OvercommitResource {
    /// 공유 vCPU
    Cpu,
    /// 보통 메모리
    Memory,
    /// 둘 가운데 하나라도
    #[default]
    Any,
}

impl OvercommitResource {
    /// 노드의 넘침(`over_cpu`, `over_memory`)이 이 자원에 드는지
    pub fn holds(self, over_cpu: bool, over_memory: bool) -> bool {
        match self {
            Self::Cpu => over_cpu,
            Self::Memory => over_memory,
            Self::Any => over_cpu || over_memory,
        }
    }
}

/// `ha_capacity_insufficient`가 울리는 판정
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HaAlertLevel {
    /// 켜지 못하는 HA VM이 있을 때만
    #[default]
    Insufficient,
    /// 넘침(`overcommitted`·`oom_risk`)·`ha_may_violate` 위반에도
    Degraded,
}

impl HaAlertLevel {
    /// 노드 하나의 판정 `level`이 이 문턱에 드는지
    pub fn holds(self, level: crate::simulate::ReadinessLevel) -> bool {
        use crate::simulate::ReadinessLevel;
        match self {
            Self::Insufficient => level == ReadinessLevel::Insufficient,
            Self::Degraded => level != ReadinessLevel::Ok,
        }
    }
}

/// `capacity_runway`가 보는 자원
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RunwayResource {
    /// 실제 CPU(클러스터·노드)
    Cpu,
    /// 실제 메모리(클러스터·노드)
    Memory,
    /// 할당 vCPU(클러스터·노드)
    VcpusAlloc,
    /// 할당 메모리(클러스터·노드)
    MemoryAlloc,
    /// 풀 실제 사용
    PoolUsed,
    /// 풀 프로비전(씬)
    PoolProvisioned,
}

impl RunwayResource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::VcpusAlloc => "vcpus_alloc",
            Self::MemoryAlloc => "memory_alloc",
            Self::PoolUsed => "pool_used",
            Self::PoolProvisioned => "pool_provisioned",
        }
    }

    /// `resources`가 비었을 때 보는 것(실제 셋)
    pub const DEFAULTS: [Self; 3] = [Self::Cpu, Self::Memory, Self::PoolUsed];
}

fn default_runway_days() -> u16 {
    30
}

fn default_error_percent() -> u8 {
    5
}

fn default_expiring_days() -> u16 {
    14
}

fn default_token_days() -> u16 {
    30
}

fn default_remote_token_days() -> u16 {
    14
}

fn default_realm_credential_days() -> u16 {
    30
}

fn default_flow_min() -> u32 {
    1
}

fn default_flow_within() -> u32 {
    300
}

fn default_renew_failures() -> u32 {
    3
}

fn default_wear_percent() -> u8 {
    90
}

fn default_corrected_per_hour() -> u32 {
    10
}

/// 하드웨어 조건의 단계 문턱(계획 82 §7.4)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HwLevel {
    /// 주의(`warning`) 이상
    Warning,
    /// 위험(`critical`)만
    #[default]
    Critical,
}

impl HwLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }

    /// 이 단계가 문턱을 넘는지(모름은 넘지 않는다)
    pub fn met_by(self, h: crate::hardware::Health) -> bool {
        use crate::hardware::Health;
        match self {
            Self::Warning => matches!(h, Health::Warning | Health::Critical),
            Self::Critical => h == Health::Critical,
        }
    }
}

/// 누가 평가하나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evaluator {
    /// 그 일이 일어난 노드(노드 파일에 상태)
    Node,
    /// 리더(`AlertRule.status.active`에 상태)
    Leader,
}

impl Evaluator {
    /// API 이름(`node`·`leader` — 목록 `status.evaluator`, 미리 평가 `evaluator`)
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Leader => "leader",
        }
    }
}

impl AlertCondition {
    /// `kind` 태그 값
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NodeMetric { .. } => "node_metric",
            Self::VmMetric { .. } => "vm_metric",
            Self::PoolUsage { .. } => "pool_usage",
            Self::NodeOffline => "node_offline",
            Self::VmFailed => "vm_failed",
            Self::TaskFailed { .. } => "task_failed",
            Self::HaRecovery => "ha_recovery",
            Self::BackupJobFailed => "backup_job_failed",
            Self::SdnQuorumLost => "sdn_quorum_lost",
            Self::SdnCentralDown => "sdn_central_down",
            Self::SdnChassisDown => "sdn_chassis_down",
            Self::SdnGatewayUnavailable => "sdn_gateway_unavailable",
            Self::SdnGatewayFailover => "sdn_gateway_failover",
            Self::SdnSyncFailed => "sdn_sync_failed",
            Self::SdnPhysnetNotReady => "sdn_physnet_not_ready",
            Self::SdnLbMemberDown => "sdn_lb_member_down",
            Self::SdnLbNoMembers => "sdn_lb_no_members",
            Self::SdnLbAutoscaleMax => "sdn_lb_autoscale_max",
            Self::SdnLbCertificateExpiring { .. } => "sdn_lb_certificate_expiring",
            Self::SdnLbServerErrors { .. } => "sdn_lb_server_errors",
            Self::SdnAutoFailed => "sdn_auto_failed",
            Self::BackupVerifyFailed => "backup_verify_failed",
            Self::BackupStoreUnavailable => "backup_store_unavailable",
            Self::BackupSuspicious => "backup_suspicious",
            Self::CertificateExpiring { .. } => "certificate_expiring",
            Self::CertificateRenewFailed { .. } => "certificate_renew_failed",
            Self::ApplySetDrift => "apply_set_drift",
            Self::NodeLinkDown { .. } => "node_link_down",
            Self::BondDegraded => "bond_degraded",
            Self::DrRpoExceeded { .. } => "dr_rpo_exceeded",
            Self::DrRunFailed { .. } => "dr_run_failed",
            Self::DrSourceReturned { .. } => "dr_source_returned",
            Self::DrReplicaFailed { .. } => "dr_replica_failed",
            Self::NodeJoined => "node_joined",
            Self::HwPsuRedundancyLost => "hw_psu_redundancy_lost",
            Self::HwPsuFailed => "hw_psu_failed",
            Self::HwFanFailed => "hw_fan_failed",
            Self::HwTemperature { .. } => "hw_temperature",
            Self::HwDiskFailing { .. } => "hw_disk_failing",
            Self::HwMemoryErrors { .. } => "hw_memory_errors",
            Self::HwRaidDegraded => "hw_raid_degraded",
            Self::HwBmcUnreachable => "hw_bmc_unreachable",
            Self::HwSensor { .. } => "hw_sensor",
            Self::HwEvent { .. } => "hw_event",
            Self::NodePowerOff => "node_power_off",
            Self::HaCheckObserved => "ha_check_observed",
            Self::All { .. } => "all",
            Self::Any { .. } => "any",
            Self::Not { .. } => "not",
            Self::HaCapacityInsufficient { .. } => "ha_capacity_insufficient",
            Self::CapacityRunway { .. } => "capacity_runway",
            Self::OvercommitExceeded { .. } => "overcommit_exceeded",
            Self::TokenExpiring { .. } => "token_expiring",
            Self::FlowDenied { .. } => "flow_denied",
            Self::PoolLockHostConflict => "pool_lock_host_conflict",
            Self::PoolPathDown => "pool_path_down",
            Self::NodeWakeFailed => "node_wake_failed",
            Self::GpuXid { .. } => "gpu_xid",
            Self::GpuEccUncorrectable => "gpu_ecc_uncorrectable",
            Self::GpuTemperature { .. } => "gpu_temperature",
            Self::GpuMissing => "gpu_missing",
            Self::GpuPoolExhausted => "gpu_pool_exhausted",
            Self::KeyProviderUnreachable => "key_provider_unreachable",
            Self::NodeLockdownOverridden => "node_lockdown_overridden",
            Self::NodeUntrusted => "node_untrusted",
            Self::NodeTrustUnapproved => "node_trust_unapproved",
            Self::NodeUnknownExecutable => "node_unknown_executable",
            Self::NodeExecLogTampered => "node_exec_log_tampered",
            Self::CaRequestWaiting => "ca_request_waiting",
            Self::NodeSecretsLocked => "node_secrets_locked",
            Self::WireEncryptionFailed => "wire_encryption_failed",
            Self::PortMirrorFailed => "port_mirror_failed",
            Self::RouterBgpDown => "router_bgp_down",
            Self::EvpnDown => "evpn_down",
            Self::OsSecurityUpdates => "os_security_updates",
            Self::DhcpFailing => "dhcp_failing",
            Self::RecoveryCheckFailed => "recovery_check_failed",
            Self::RecoveryProofFailed => "recovery_proof_failed",
            Self::RecoveryProofOverdue => "recovery_proof_overdue",
            Self::RansomwareSuspected => "ransomware_suspected",
            Self::RemediationWaiting => "remediation_waiting",
            Self::VmTrustViolated => "vm_trust_violated",
            Self::NodeUnstable => "node_unstable",
            Self::RemoteTokenExpiring { .. } => "remote_token_expiring",
            Self::RealmCredentialExpiring { .. } => "realm_credential_expiring",
            Self::TokenReuseDetected => "token_reuse_detected",
            Self::AuditChainBroken => "audit_chain_broken",
            Self::SecurityAdvisory => "security_advisory",
            Self::AuditWriteFailed => "audit_write_failed",
            Self::AuditRetentionShort => "audit_retention_short",
            Self::UsbDisconnected => "usb_disconnected",
            Self::NodeFcPortDown => "node_fc_port_down",
            Self::CephFsDown => "ceph_fs_down",
            Self::CephFsNoStandby => "ceph_fs_no_standby",
            Self::ShareNearlyFull => "share_nearly_full",
            Self::BucketNearlyFull => "bucket_nearly_full",
            Self::BucketKeyExpiring => "bucket_key_expiring",
            Self::S3Down => "s3_down",
            Self::S3GatewayDown => "s3_gateway_down",
            Self::ShareFailed => "share_failed",
            Self::FtUnprotected => "ft_unprotected",
            Self::FtFailover => "ft_failover",
            Self::FtSeedFailed => "ft_seed_failed",
        }
    }

    /// 한 번 보내고 끝나는 이벤트 조건인지(지속 시간·반복·해제가 없다)
    pub fn is_event(&self) -> bool {
        matches!(
            self,
            Self::TaskFailed { .. }
                | Self::HaRecovery
                | Self::BackupJobFailed
                | Self::SdnGatewayFailover
                | Self::DrRunFailed { .. }
                | Self::HwEvent { .. }
                | Self::HaCheckObserved
        )
    }

    /// SDN 조건(계획 67 — 기능 `sdn-services`)인지
    pub fn is_sdn(&self) -> bool {
        matches!(
            self,
            Self::SdnQuorumLost
                | Self::SdnCentralDown
                | Self::SdnChassisDown
                | Self::SdnGatewayUnavailable
                | Self::SdnGatewayFailover
                | Self::SdnSyncFailed
                | Self::SdnPhysnetNotReady
                | Self::SdnLbMemberDown
                | Self::SdnLbNoMembers
                | Self::SdnLbAutoscaleMax
                | Self::SdnLbCertificateExpiring { .. }
                | Self::SdnLbServerErrors { .. }
                | Self::SdnAutoFailed
        )
    }

    /// SDN 자동 관리 조건(계획 92 — 기능 `sdn-builtin`)인지
    pub fn is_sdn_auto(&self) -> bool {
        matches!(self, Self::SdnAutoFailed)
    }

    /// 백업 저장소 조건(계획 68 — 기능 `backup-store`)인지
    pub fn is_backup_store(&self) -> bool {
        matches!(
            self,
            Self::BackupVerifyFailed | Self::BackupStoreUnavailable
        )
    }

    /// 의심 백업 조건(계획 78 — 기능 `backup-suspicion`)인지
    pub fn is_backup_suspicion(&self) -> bool {
        matches!(self, Self::BackupSuspicious)
    }

    /// 인증서 조건(계획 73 — 기능 `acme`)인지
    pub fn is_acme(&self) -> bool {
        matches!(
            self,
            Self::CertificateExpiring { .. } | Self::CertificateRenewFailed { .. }
        )
    }

    /// 선언형 적용 조건(계획 73 — 기능 `declarative`)인지
    pub fn is_declarative(&self) -> bool {
        matches!(self, Self::ApplySetDrift)
    }

    /// 링크 조건(계획 75 — 기능 `link-alerts`)인지
    pub fn is_link(&self) -> bool {
        matches!(self, Self::NodeLinkDown { .. } | Self::BondDegraded)
    }

    /// DR 조건(계획 76 — 기능 `dr-plans`)인지
    pub fn is_dr(&self) -> bool {
        matches!(
            self,
            Self::DrRpoExceeded { .. }
                | Self::DrRunFailed { .. }
                | Self::DrSourceReturned { .. }
                | Self::DrReplicaFailed { .. }
        )
    }

    /// 계획 196 조건(기능 `dr-replication`)인지. 트리면 잎 가운데 하나라도
    pub fn is_dr_replication(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_dr_replication());
        }
        matches!(self, Self::DrReplicaFailed { .. })
    }

    /// 하드웨어 조건(계획 82 §7.4 — 기능 `hardware-health`)인지. 트리면 잎 가운데 하나라도
    pub fn is_hardware(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_hardware());
        }
        self.is_hw()
            || matches!(self, Self::NodePowerOff)
            || matches!(
                self,
                Self::NodeMetric {
                    metric: NodeAlertMetric::TempMax | NodeAlertMetric::NetErrors,
                    ..
                } | Self::NodeLinkDown {
                    speed_drop: true,
                    ..
                }
            )
    }

    /// 노드 레코드의 하드웨어 요약으로 정하는 `hw_*` 잎인지(평가 자리 `either`, 하나짜리 규칙은 부품마다 경보)
    pub fn is_hw(&self) -> bool {
        matches!(
            self,
            Self::HwPsuRedundancyLost
                | Self::HwPsuFailed
                | Self::HwFanFailed
                | Self::HwTemperature { .. }
                | Self::HwDiskFailing { .. }
                | Self::HwMemoryErrors { .. }
                | Self::HwRaidDegraded
                | Self::HwBmcUnreachable
                | Self::HwSensor { .. }
                | Self::HwEvent { .. }
        )
    }

    /// 계획 79 조건(기능 `alert-safety`)인지
    pub fn is_alert_safety(&self) -> bool {
        matches!(self, Self::NodeJoined)
    }

    /// 계획 81 조건(기능 `capacity-forecast`)인지
    pub fn is_capacity(&self) -> bool {
        matches!(
            self,
            Self::HaCapacityInsufficient { .. } | Self::CapacityRunway { .. }
        )
    }

    /// 계획 88 조건(기능 `k8s-integration`)인지
    pub fn is_k8s(&self) -> bool {
        matches!(self, Self::TokenExpiring { .. })
    }

    /// 계획 89 조건(기능 `flow-observe`)인지
    pub fn is_flow(&self) -> bool {
        matches!(self, Self::FlowDenied { .. })
    }

    /// 계획 93 지표(기능 `power-metrics`)를 쓰는지(트리면 잎 가운데 하나라도)
    pub fn is_power(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_power());
        }
        matches!(
            self,
            Self::NodeMetric {
                metric: NodeAlertMetric::PowerW,
                ..
            }
        )
    }

    /// 계획 86 조건(기능 `overcommit`)인지
    pub fn is_overcommit(&self) -> bool {
        matches!(self, Self::OvercommitExceeded { .. })
    }

    /// 계획 91-4 조건(기능 `lvm-shared-identity`)인지. 트리면 잎 가운데 하나라도
    pub fn is_lvm_shared_identity(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_lvm_shared_identity());
        }
        matches!(self, Self::PoolLockHostConflict)
    }

    /// 계획 178 조건(기능 `lb-metrics`)인지. 트리면 잎 가운데 하나라도
    pub fn is_lb_metrics(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_lb_metrics());
        }
        matches!(self, Self::SdnLbNoMembers | Self::SdnLbAutoscaleMax)
    }

    /// 계획 178-3 조건(기능 `lb-tls`)인지. 트리면 잎 가운데 하나라도
    pub fn is_lb_tls(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_lb_tls());
        }
        matches!(self, Self::SdnLbCertificateExpiring { .. })
    }

    /// 계획 178-4 조건(기능 `lb-proxy`)인지. 트리면 잎 가운데 하나라도
    pub fn is_lb_proxy(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_lb_proxy());
        }
        matches!(self, Self::SdnLbServerErrors { .. })
    }

    /// 계획 181 조건(기능 `san-connect`)인지. 트리면 잎 가운데 하나라도
    pub fn is_san_connect(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_san_connect());
        }
        matches!(self, Self::PoolPathDown)
    }

    /// 계획 93 조건(기능 `dpm`)인지. 트리면 잎 가운데 하나라도
    pub fn is_dpm(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self).iter().any(|(_, t)| t.condition.is_dpm());
        }
        matches!(self, Self::NodeWakeFailed)
    }

    /// 계획 103-4 조건(기능 `disk-encryption`)인지. 트리면 잎 가운데 하나라도
    pub fn is_disk_encryption(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_disk_encryption());
        }
        matches!(self, Self::KeyProviderUnreachable)
    }

    /// 계획 104 조건(기능 `lockdown`)인지. 트리면 잎 가운데 하나라도
    pub fn is_lockdown(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_lockdown());
        }
        matches!(self, Self::NodeLockdownOverridden)
    }

    /// 계획 105 조건(기능 `host-trust`)인지. 트리면 잎 가운데 하나라도
    pub fn is_host_trust(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_host_trust());
        }
        matches!(self, Self::NodeUntrusted | Self::NodeTrustUnapproved)
    }

    /// 계획 171 조건(기능 `ca-lock`)인지. 트리면 잎 가운데 하나라도
    pub fn is_ca_lock(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_ca_lock());
        }
        matches!(self, Self::CaRequestWaiting)
    }

    /// 계획 172 조건(기능 `sealed-secrets`)인지. 트리면 잎 가운데 하나라도
    pub fn is_sealed_secrets(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_sealed_secrets());
        }
        matches!(self, Self::NodeSecretsLocked)
    }

    /// 계획 182 조건(기능 `wire-encryption`)인지. 트리면 잎 가운데 하나라도
    pub fn is_wire_encryption(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_wire_encryption());
        }
        matches!(self, Self::WireEncryptionFailed)
    }

    /// 계획 183 조건(기능 `port-mirror`)인지. 트리면 잎 가운데 하나라도
    pub fn is_port_mirror(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_port_mirror());
        }
        matches!(self, Self::PortMirrorFailed)
    }

    /// 계획 184 조건(기능 `router-bgp`)인지. 트리면 잎 가운데 하나라도
    pub fn is_router_bgp(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_router_bgp());
        }
        matches!(self, Self::RouterBgpDown)
    }

    /// 계획 185 조건(기능 `evpn-zone`)인지. 트리면 잎 가운데 하나라도
    pub fn is_evpn(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_evpn());
        }
        matches!(self, Self::EvpnDown)
    }

    /// 계획 199 조건(기능 `os-patching`)인지. 트리면 잎 가운데 하나라도
    pub fn is_os_patching(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_os_patching());
        }
        matches!(self, Self::OsSecurityUpdates)
    }

    /// 계획 170 조건(기능 `exec-watch`)인지. 트리면 잎 가운데 하나라도
    pub fn is_exec_watch(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_exec_watch());
        }
        matches!(
            self,
            Self::NodeUnknownExecutable | Self::NodeExecLogTampered
        )
    }

    /// 계획 107 조건(기능 `kernel-ipam`)인지. 트리면 잎 가운데 하나라도
    pub fn is_kernel_dhcp(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_kernel_dhcp());
        }
        matches!(self, Self::DhcpFailing)
    }

    /// 계획 108 조건(기능 `recovery-check`)인지. 트리면 잎 가운데 하나라도
    pub fn is_recovery_check(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_recovery_check());
        }
        matches!(self, Self::RecoveryCheckFailed)
    }

    /// 계획 202 조건(기능 `recovery-proof`)인지. 트리면 잎 가운데 하나라도
    pub fn is_recovery_proof(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_recovery_proof());
        }
        matches!(self, Self::RecoveryProofFailed | Self::RecoveryProofOverdue)
    }

    /// 계획 203 조건(기능 `ransomware-guard`)인지. 트리면 잎 가운데 하나라도
    pub fn is_ransomware(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_ransomware());
        }
        matches!(self, Self::RansomwareSuspected)
    }

    /// 계획 204 조건(기능 `ai-remediation`)인지. 트리면 잎 가운데 하나라도
    pub fn is_remediation(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_remediation());
        }
        matches!(self, Self::RemediationWaiting)
    }

    /// 계획 205 조건(기능 `trust-placement`)인지. 트리면 잎 가운데 하나라도
    pub fn is_trust_placement(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_trust_placement());
        }
        matches!(self, Self::VmTrustViolated)
    }

    /// 계획 117 조건(기능 `ha-flap`)인지. 트리면 잎 가운데 하나라도
    pub fn is_ha_flap(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_ha_flap());
        }
        matches!(self, Self::NodeUnstable)
    }

    /// 계획 122 조건(기능 `api-token-policy`)인지. 트리면 잎 가운데 하나라도
    pub fn is_token_policy(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_token_policy());
        }
        matches!(
            self,
            Self::RemoteTokenExpiring { .. } | Self::TokenReuseDetected
        )
    }

    /// 계획 193 조건(기능 `saml-scim`)인지. 트리면 잎 가운데 하나라도
    pub fn is_realm_credential(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_realm_credential());
        }
        matches!(self, Self::RealmCredentialExpiring { .. })
    }

    /// 계획 127-1 조건(기능 `audit-chain`)인지. 트리면 잎 가운데 하나라도
    pub fn is_audit_chain(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_audit_chain());
        }
        matches!(self, Self::AuditChainBroken)
    }

    /// 계획 151 조건(기능 `audit-hardening`)인지. 트리면 잎 가운데 하나라도
    pub fn is_audit_hardening(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_audit_hardening());
        }
        matches!(self, Self::AuditWriteFailed | Self::AuditRetentionShort)
    }

    /// 무중단 이중화 조건(계획 177 — 기능 `vm-ft`)인지. 트리면 잎 가운데 하나라도
    pub fn is_ft(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self).iter().any(|(_, t)| t.condition.is_ft());
        }
        matches!(
            self,
            Self::FtUnprotected | Self::FtFailover | Self::FtSeedFailed
        )
    }

    /// 계획 188 조건(기능 `memory-reclaim`)인지. 트리면 잎 가운데 하나라도
    pub fn is_memory_reclaim(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_memory_reclaim());
        }
        matches!(
            self,
            Self::VmMetric {
                metric: VmAlertMetric::MemRefault,
                ..
            }
        )
    }

    /// 계획 187 조건(기능 `usb-redirect`)인지. 트리면 잎 가운데 하나라도
    pub fn is_usb(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self).iter().any(|(_, t)| t.condition.is_usb());
        }
        matches!(self, Self::UsbDisconnected)
    }

    /// 계획 189 조건(기능 `fc-san`)인지. 트리면 잎 가운데 하나라도
    pub fn is_fc(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self).iter().any(|(_, t)| t.condition.is_fc());
        }
        matches!(self, Self::NodeFcPortDown)
    }

    /// 계획 194 2부 조건(기능 `shared-folders`)인지. 트리면 잎 가운데 하나라도
    pub fn is_share(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_share());
        }
        matches!(self, Self::ShareNearlyFull | Self::ShareFailed)
    }

    /// 계획 195 2부 조건(기능 `s3-buckets`)인지. 트리면 잎 가운데 하나라도
    pub fn is_bucket(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_bucket());
        }
        matches!(self, Self::BucketNearlyFull | Self::BucketKeyExpiring)
    }

    /// 계획 195 조건(기능 `ceph-s3`)인지. 트리면 잎 가운데 하나라도
    pub fn is_ceph_s3(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_ceph_s3());
        }
        matches!(self, Self::S3Down | Self::S3GatewayDown)
    }

    /// 계획 194 조건(기능 `ceph-fs`)인지. 트리면 잎 가운데 하나라도
    pub fn is_ceph_fs(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_ceph_fs());
        }
        matches!(self, Self::CephFsDown | Self::CephFsNoStandby)
    }

    /// 계획 143-5b 조건(기능 `security-advisories`)인지. 트리면 잎 가운데 하나라도
    pub fn is_security_advisory(&self) -> bool {
        if self.is_tree() {
            return tree::leaves(self)
                .iter()
                .any(|(_, t)| t.condition.is_security_advisory());
        }
        matches!(self, Self::SecurityAdvisory)
    }

    /// 계획 94-6 조건(기능 `gpu`)인지. 트리에는 들지 않는다.
    pub fn is_gpu(&self) -> bool {
        matches!(
            self,
            Self::GpuXid { .. }
                | Self::GpuEccUncorrectable
                | Self::GpuTemperature { .. }
                | Self::GpuMissing
                | Self::GpuPoolExhausted
        )
    }

    /// DR 조건의 계획 거르기. 다른 조건은 `None`
    pub fn plans(&self) -> Option<&[String]> {
        match self {
            Self::DrRpoExceeded { plans }
            | Self::DrRunFailed { plans }
            | Self::DrSourceReturned { plans }
            | Self::DrReplicaFailed { plans } => Some(plans),
            _ => None,
        }
    }

    /// 계획 `name`에 걸리는지(DR 조건이 아니면 거짓, `plans`가 비면 모두)
    pub fn applies_to_plan(&self, name: &str) -> bool {
        self.plans()
            .is_some_and(|p| p.is_empty() || p.iter().any(|n| n == name))
    }

    /// 묶음은 잎의 평가 자리([`Locality`])로 정한다: 노드 잎이 있으면(리더 잎 없이) 노드, 아니면 리더.
    pub fn evaluator(&self) -> Evaluator {
        match self {
            Self::All { .. } | Self::Any { .. } | Self::Not { .. } => tree::evaluator(self),
            Self::NodeOffline
            | Self::BackupJobFailed
            | Self::NodeJoined
            | Self::NodePowerOff
            | Self::HaCheckObserved
            | Self::TokenExpiring { .. }
            | Self::PoolLockHostConflict
            | Self::PoolPathDown
            | Self::NodeWakeFailed
            | Self::GpuMissing
            | Self::GpuPoolExhausted
            | Self::KeyProviderUnreachable
            | Self::NodeLockdownOverridden
            | Self::NodeUntrusted
            | Self::NodeTrustUnapproved
            | Self::NodeUnknownExecutable
            | Self::NodeExecLogTampered
            | Self::CaRequestWaiting
            | Self::NodeSecretsLocked
            | Self::WireEncryptionFailed
            | Self::PortMirrorFailed
            | Self::RouterBgpDown
            | Self::EvpnDown
            | Self::OsSecurityUpdates
            | Self::DhcpFailing
            | Self::RecoveryCheckFailed
            | Self::RecoveryProofFailed
            | Self::RecoveryProofOverdue
            | Self::RansomwareSuspected
            | Self::RemediationWaiting
            | Self::VmTrustViolated
            | Self::NodeUnstable
            | Self::RemoteTokenExpiring { .. }
            | Self::RealmCredentialExpiring { .. }
            | Self::TokenReuseDetected
            | Self::AuditChainBroken
            | Self::SecurityAdvisory
            | Self::AuditWriteFailed
            | Self::AuditRetentionShort
            | Self::FtUnprotected
            | Self::FtFailover
            | Self::FtSeedFailed
            | Self::UsbDisconnected
            | Self::NodeFcPortDown
            | Self::CephFsDown
            | Self::CephFsNoStandby
            | Self::ShareNearlyFull
            | Self::ShareFailed
            | Self::BucketNearlyFull
            | Self::BucketKeyExpiring
            | Self::S3Down
            | Self::S3GatewayDown => Evaluator::Leader,
            Self::CertificateRenewFailed { .. } | Self::ApplySetDrift => Evaluator::Leader,
            c if c.is_sdn()
                || c.is_backup_store()
                || c.is_backup_suspicion()
                || c.is_link()
                || c.is_hw()
                || c.is_dr()
                || c.is_capacity()
                || c.is_overcommit() =>
            {
                Evaluator::Leader
            }
            _ => Evaluator::Node,
        }
    }

    /// 경보 대상의 종류. 묶음은 잎이 함께 보는 대상([`tree`] — 검증을 지난 트리면 하나다)
    pub fn subject_kind(&self) -> SubjectKind {
        match self {
            Self::All { .. } | Self::Any { .. } | Self::Not { .. } => tree::subject(self),
            Self::NodeMetric { .. }
            | Self::NodeOffline
            | Self::CertificateExpiring { .. }
            | Self::SdnCentralDown
            | Self::SdnChassisDown
            | Self::SdnPhysnetNotReady
            | Self::SdnAutoFailed
            | Self::NodeLinkDown { .. }
            | Self::BondDegraded
            | Self::NodeJoined
            | Self::NodePowerOff
            | Self::HaCheckObserved
            | Self::HwPsuRedundancyLost
            | Self::HwPsuFailed
            | Self::HwFanFailed
            | Self::HwTemperature { .. }
            | Self::HwDiskFailing { .. }
            | Self::HwMemoryErrors { .. }
            | Self::HwRaidDegraded
            | Self::HwBmcUnreachable
            | Self::HwSensor { .. }
            | Self::HwEvent { .. }
            | Self::HaCapacityInsufficient { .. }
            | Self::OvercommitExceeded { .. }
            | Self::NodeWakeFailed
            | Self::GpuXid { .. }
            | Self::GpuEccUncorrectable
            | Self::GpuTemperature { .. }
            | Self::GpuMissing
            | Self::KeyProviderUnreachable
            | Self::NodeLockdownOverridden
            | Self::NodeUntrusted
            | Self::NodeTrustUnapproved
            | Self::NodeUnknownExecutable
            | Self::NodeExecLogTampered
            | Self::CaRequestWaiting
            | Self::NodeSecretsLocked
            | Self::WireEncryptionFailed
            | Self::PortMirrorFailed
            | Self::RouterBgpDown
            | Self::EvpnDown
            | Self::OsSecurityUpdates
            | Self::DhcpFailing
            | Self::NodeUnstable
            | Self::AuditChainBroken
            | Self::SecurityAdvisory
            | Self::AuditWriteFailed
            | Self::AuditRetentionShort
            | Self::NodeFcPortDown
            | Self::S3GatewayDown => SubjectKind::Node,
            Self::GpuPoolExhausted => SubjectKind::GpuPool,
            Self::RecoveryCheckFailed => SubjectKind::RecoveryCheck,
            Self::RecoveryProofFailed | Self::RecoveryProofOverdue => SubjectKind::RecoveryProof,
            Self::RansomwareSuspected | Self::VmTrustViolated => SubjectKind::Vm,
            Self::RemediationWaiting => SubjectKind::Remediation,
            // 노드·풀의 예측도 울리지만(대상 종류는 경보마다) 규칙의 대표 대상은 클러스터다.
            Self::CapacityRunway { .. } | Self::S3Down => SubjectKind::Cluster,
            Self::SdnQuorumLost | Self::SdnSyncFailed => SubjectKind::Sdn,
            Self::SdnGatewayUnavailable | Self::SdnGatewayFailover => SubjectKind::Router,
            Self::SdnLbMemberDown
            | Self::SdnLbNoMembers
            | Self::SdnLbAutoscaleMax
            | Self::SdnLbCertificateExpiring { .. }
            | Self::SdnLbServerErrors { .. } => SubjectKind::LoadBalancer,
            Self::VmMetric { .. }
            | Self::VmFailed
            | Self::FlowDenied { .. }
            | Self::FtUnprotected
            | Self::FtFailover
            | Self::FtSeedFailed
            | Self::UsbDisconnected
            | Self::ShareFailed => SubjectKind::Vm,
            Self::ShareNearlyFull => SubjectKind::SharedFolder,
            Self::BucketNearlyFull | Self::BucketKeyExpiring => SubjectKind::S3Bucket,
            Self::PoolUsage { .. }
            | Self::PoolLockHostConflict
            | Self::PoolPathDown
            | Self::CephFsDown
            | Self::CephFsNoStandby => SubjectKind::Pool,
            Self::TaskFailed { .. } | Self::HaRecovery => SubjectKind::Task,
            Self::BackupJobFailed => SubjectKind::BackupJob,
            Self::BackupVerifyFailed | Self::BackupSuspicious => SubjectKind::Backup,
            Self::BackupStoreUnavailable => SubjectKind::BackupStore,
            Self::TokenExpiring { .. } | Self::TokenReuseDetected => SubjectKind::ApiToken,
            Self::RemoteTokenExpiring { .. } => SubjectKind::Remote,
            Self::RealmCredentialExpiring { .. } => SubjectKind::Realm,
            Self::CertificateRenewFailed { .. } => SubjectKind::Certificate,
            Self::ApplySetDrift => SubjectKind::ApplySet,
            Self::DrRpoExceeded { .. }
            | Self::DrRunFailed { .. }
            | Self::DrSourceReturned { .. }
            | Self::DrReplicaFailed { .. } => SubjectKind::RecoveryPlan,
        }
    }

    /// VM에 걸리는 조건인지(`vms` 거르기를 받는다)
    fn about_vms(&self) -> bool {
        matches!(
            self,
            Self::VmMetric { .. } | Self::VmFailed | Self::HaRecovery | Self::FlowDenied { .. }
        ) || self.is_ft()
            || self.is_ransomware()
    }

    /// 문턱(지표·풀 조건만)
    pub fn threshold(&self) -> Option<f64> {
        match self {
            Self::NodeMetric { value, .. } | Self::VmMetric { value, .. } => Some(*value),
            Self::PoolUsage { percent } => Some(*percent),
            _ => None,
        }
    }

    /// 노드 점 하나로 본 결과(`NodeMetric`만, 값을 모르면 `None`)
    pub fn observe_node(&self, s: &NodeSample) -> Option<Observation> {
        let Self::NodeMetric { metric, op, value } = self else {
            return None;
        };
        let v = metric.read(s)?;
        Some(Observation::new(op.holds(v, *value), Some(v)))
    }

    /// VM 점 하나로 본 결과(`VmMetric`만, 값을 모르면 `None`)
    pub fn observe_vm(&self, s: &VmSample) -> Option<Observation> {
        let Self::VmMetric { metric, op, value } = self else {
            return None;
        };
        let v = metric.read(s)?;
        Some(Observation::new(op.holds(v, *value), Some(v)))
    }

    /// 묶음인지(계획 82 — 기능 `rule-builder`)
    pub fn is_tree(&self) -> bool {
        matches!(self, Self::All { .. } | Self::Any { .. } | Self::Not { .. })
    }

    /// 묶음의 항(잎이면 빈 조각)
    pub fn terms(&self) -> &[Term] {
        match self {
            Self::All { of } | Self::Any { of } | Self::Not { of } => of,
            _ => &[],
        }
    }

    /// 노드 거르기(`nodes`)를 받지 않는 잎인지. 노드 거르기는 노드에서 일어나는 일에만 뜻이 있다(SDN 조건은 노드가
    /// 대상인 것만 — 계획 67 §11).
    fn forbids_nodes(&self) -> bool {
        matches!(self, AlertCondition::BackupJobFailed)
            || self.is_backup_store()
            || self.is_backup_suspicion()
            || self.is_declarative()
            || self.is_dr()
            || self.is_recovery_check()
            || self.is_recovery_proof()
            || self.is_ransomware()
            || self.is_remediation()
            || self.is_trust_placement()
            || self.is_ft()
            || matches!(
                self,
                AlertCondition::CertificateRenewFailed { .. }
                    | AlertCondition::PoolLockHostConflict
                    | AlertCondition::PoolPathDown
                    | AlertCondition::CephFsDown
                    | AlertCondition::CephFsNoStandby
                    | AlertCondition::ShareNearlyFull
                    | AlertCondition::BucketNearlyFull
                    | AlertCondition::BucketKeyExpiring
                    | AlertCondition::S3Down
            )
            || (self.is_sdn() && self.subject_kind() != SubjectKind::Node)
    }

    /// 잎 하나의 칸 형식(묶음의 모양은 [`tree::validate`]가 본다)
    fn validate_leaf(&self) -> Result<(), AlertRuleError> {
        match self {
            AlertCondition::NodeMetric { value, .. } | AlertCondition::VmMetric { value, .. }
                if !value.is_finite() =>
            {
                return Err(AlertRuleError::Value);
            }
            AlertCondition::PoolUsage { percent } if !(0.0..=100.0).contains(percent) => {
                return Err(AlertRuleError::Percent(*percent));
            }
            AlertCondition::TaskFailed { ops } => {
                if ops.len() > MAX_RULE_OPS {
                    return Err(AlertRuleError::TooManyOps);
                }
                if let Some(op) = ops.iter().find(|op| validate_name(op).is_err()) {
                    return Err(AlertRuleError::Op(op.clone()));
                }
            }
            AlertCondition::CertificateExpiring { days }
            | AlertCondition::TokenExpiring { days }
            | AlertCondition::RemoteTokenExpiring { days }
            | AlertCondition::RealmCredentialExpiring { days }
            | AlertCondition::SdnLbCertificateExpiring { days }
            | AlertCondition::CapacityRunway { days, .. }
                if !(1..=365).contains(days) =>
            {
                return Err(AlertRuleError::Range("days", "use 1-365"));
            }
            AlertCondition::FlowDenied {
                min, within_secs, ..
            } if !(1..=1_000_000).contains(min) || !(60..=3600).contains(within_secs) => {
                return Err(if (1..=1_000_000).contains(min) {
                    AlertRuleError::Range("within_secs", "use 60-3600")
                } else {
                    AlertRuleError::Range("min", "use 1-1000000")
                });
            }
            AlertCondition::GpuTemperature { celsius: Some(c) } if !(1.0..=150.0).contains(c) => {
                return Err(AlertRuleError::Range("celsius", "use 1-150"));
            }
            AlertCondition::GpuXid { critical_set } if critical_set.len() > MAX_RULE_OPS => {
                return Err(AlertRuleError::Range(
                    "critical_set",
                    "give at most 64 Xids",
                ));
            }
            AlertCondition::CertificateRenewFailed { failures }
                if !(1..=100).contains(failures) =>
            {
                return Err(AlertRuleError::Range("failures", "use 1-100"));
            }
            AlertCondition::NodeLinkDown {
                ports: Some(ports), ..
            } if !crate::physical::valid_port_glob(ports) => {
                return Err(AlertRuleError::Ports(ports.clone()));
            }
            AlertCondition::SdnLbServerErrors { percent } if !(1..=100).contains(percent) => {
                return Err(AlertRuleError::Range("percent", "use 1-100"));
            }
            AlertCondition::HwDiskFailing { wear_percent, .. }
                if !(1..=100).contains(wear_percent) =>
            {
                return Err(AlertRuleError::Range("wear_percent", "use 1-100"));
            }
            AlertCondition::HwMemoryErrors { corrected_per_hour }
                if *corrected_per_hour > 100_000 =>
            {
                return Err(AlertRuleError::Range("corrected_per_hour", "use 0-100000"));
            }
            AlertCondition::HwSensor { kinds, .. } => {
                let mut seen = BTreeSet::new();
                if kinds.iter().any(|k| !seen.insert(*k)) {
                    return Err(AlertRuleError::Range("kinds", "give each kind once"));
                }
            }
            AlertCondition::DrRpoExceeded { plans }
            | AlertCondition::DrRunFailed { plans }
            | AlertCondition::DrSourceReturned { plans }
            | AlertCondition::DrReplicaFailed { plans } => {
                if plans.len() > MAX_RULE_SUBJECTS {
                    return Err(AlertRuleError::TooManySubjects);
                }
                for p in plans {
                    validate_name(p).map_err(AlertRuleError::SubjectName)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 풀 용량으로 본 결과(`PoolUsage`만, 전체가 0이면 `None`)
    pub fn observe_pool(&self, total_bytes: u64, available_bytes: u64) -> Option<Observation> {
        let Self::PoolUsage { percent } = self else {
            return None;
        };
        if total_bytes == 0 {
            return None;
        }
        let used = total_bytes.saturating_sub(available_bytes) as f64 * 100.0 / total_bytes as f64;
        Some(Observation::new(used > *percent, Some(used)))
    }

    /// GPU 표본 하나로 본 결과(계획 94-6 — `gpu_xid`·`gpu_ecc_uncorrectable`·`gpu_temperature`만, 값을 모르면 `None`). Xid는
    /// `now`까지 [`GPU_XID_WINDOW_MS`] 안에 난 것만 보고 값은 가장 최근 Xid 번호다.
    pub fn observe_gpu(&self, g: &crate::metrics::GpuSample, now: i64) -> Option<Observation> {
        match self {
            Self::GpuXid { critical_set } => {
                let set: &[u64] = if critical_set.is_empty() {
                    &CRITICAL_XIDS
                } else {
                    critical_set
                };
                let last = (g.xids.iter())
                    .filter(|x| set.contains(&x.xid) && now - x.last_t <= GPU_XID_WINDOW_MS)
                    .max_by_key(|x| x.last_t);
                Some(Observation::new(last.is_some(), last.map(|x| x.xid as f64)))
            }
            Self::GpuEccUncorrectable => {
                let n = g.ecc_uncorrected?;
                Some(Observation::new(n > 0, Some(n as f64)))
            }
            Self::GpuTemperature { celsius } => {
                let t = g.temp_c.filter(|t| t.is_finite())?;
                let limit = celsius
                    .or(g.max_temp_c.map(|m| m - 5.0))
                    .unwrap_or(GPU_TEMP_FALLBACK_C);
                Some(Observation::new(t > limit, Some(t)))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Error, PartialEq)]
pub enum AlertRuleError {
    #[error("give at most {MAX_RULE_TARGETS} targets, not {0}")]
    Targets(usize),
    #[error("target {0:?} is given twice")]
    DuplicateTarget(String),
    #[error("invalid target: {0}")]
    TargetName(NameError),
    #[error("for_secs {0} is out of range: use 0-{MAX_FOR_SECS}")]
    ForSecs(u32),
    #[error("{0} is an event condition: for_secs must be 0")]
    EventFor(&'static str),
    #[error(
        "repeat_secs {0} is out of range: use 0 (never) or {MIN_REPEAT_SECS}-{MAX_REPEAT_SECS}"
    )]
    Repeat(u32),
    #[error("the threshold must be a finite number")]
    Value,
    #[error("percent {0} is out of range: use 0-100")]
    Percent(f64),
    #[error("vms only works with vm conditions, not {0}")]
    VmsFilter(&'static str),
    #[error("nodes does not work with {0}")]
    NodesFilter(&'static str),
    #[error("give at most {MAX_RULE_SUBJECTS} names in nodes and vms")]
    TooManySubjects,
    #[error("invalid name in nodes or vms: {0}")]
    SubjectName(NameError),
    #[error("give at most {MAX_RULE_OPS} task ops")]
    TooManyOps,
    #[error("invalid task op {0:?}: use a task kind like vm-start")]
    Op(String),
    #[error("{0} is out of range: {1}")]
    Range(&'static str, &'static str),
    #[error(
        "invalid ports pattern {0:?}: use 1-{MAX_PORTS_PATTERN} characters of an interface name with * and ?"
    )]
    Ports(String),
    /// 트리 안 항의 오류(계획 82 — 경로는 `condition.of[1].of[0]` 꼴, 편집기가 그 카드에 단다)
    #[error("{path}: {error}")]
    At {
        path: String,
        error: Box<AlertRuleError>,
    },
    #[error("a condition tree has at most {max} conditions, not {0}", max = tree::MAX_TREE_LEAVES)]
    TooManyLeaves(usize),
    #[error("the condition tree is nested too deeply: use at most {max} levels", max = tree::MAX_TREE_DEPTH)]
    TooDeep,
    #[error("{0} needs 2-{max} conditions, not {1}", max = tree::MAX_GROUP_TERMS)]
    GroupSize(&'static str, usize),
    #[error("not needs exactly one condition, not {0}")]
    NotSize(usize),
    #[error("not inside not: remove both")]
    NotNot,
    #[error("{0} inside {0}: flatten it into the outer {0}")]
    Flatten(&'static str),
    #[error("the condition is {0} bytes: use at most {max} bytes", max = tree::MAX_TREE_BYTES)]
    TooLarge(usize),
    #[error("within_secs only works with event conditions, not {0}")]
    Within(&'static str),
    #[error("on: host only works with node conditions, not {0}")]
    Host(&'static str),
    #[error(
        "{a} is about a {a_kind} and {b} about a {b_kind}: one rule watches one kind of subject, split it into two rules"
    )]
    MixedSubjects {
        a: String,
        a_kind: &'static str,
        b: String,
        b_kind: &'static str,
    },
    #[error(
        "{node} ({node_leaf}) is evaluated on each node and {leader} ({leader_leaf}) on the leader; split them into two rules"
    )]
    MixedEvaluators {
        node: String,
        node_leaf: &'static str,
        leader: String,
        leader_leaf: &'static str,
    },
    #[error(
        "at least one condition must be a positive 'if ...' condition: this tree is true when nothing happens"
    )]
    NoPositive,
    #[error(
        "{0} is an event the leader sends once; it cannot go in a condition tree, keep it as its own rule"
    )]
    TreeEvent(&'static str),
    #[error(
        "{0} is a capacity check the leader runs on its own schedule; it cannot go in a condition tree, keep it as its own rule"
    )]
    TreeCapacity(&'static str),
    #[error(
        "{0} is counted from the flow collector of the VM's node once a minute; it cannot go in a condition tree, keep it as its own rule"
    )]
    TreeFlow(&'static str),
    #[error("{0} is a GPU check; it cannot go in a condition tree, keep it as its own rule")]
    TreeGpu(&'static str),
}

impl AlertRuleError {
    /// 트리 안 `path`의 오류로 감싼다.
    pub(crate) fn at(self, path: &str) -> Self {
        Self::At {
            path: path.to_string(),
            error: Box::new(self),
        }
    }
}

/// `NodeLinkDown.ports` 글롭의 길이 상한
pub const MAX_PORTS_PATTERN: usize = 64;

impl AlertRuleSpec {
    /// 형식만 본다(대상·노드·VM이 있는지는 API가 본다).
    pub fn validate(&self) -> Result<(), AlertRuleError> {
        if self.targets.len() > MAX_RULE_TARGETS {
            return Err(AlertRuleError::Targets(self.targets.len()));
        }
        let mut seen = BTreeSet::new();
        for t in &self.targets {
            validate_name(t).map_err(AlertRuleError::TargetName)?;
            if !seen.insert(t) {
                return Err(AlertRuleError::DuplicateTarget(t.clone()));
            }
        }
        if self.for_secs > MAX_FOR_SECS {
            return Err(AlertRuleError::ForSecs(self.for_secs));
        }
        let c = &self.condition;
        if c.is_event() && self.for_secs != 0 {
            return Err(AlertRuleError::EventFor(c.kind()));
        }
        if self.repeat_secs != 0 && !(MIN_REPEAT_SECS..=MAX_REPEAT_SECS).contains(&self.repeat_secs)
        {
            return Err(AlertRuleError::Repeat(self.repeat_secs));
        }
        if c.is_tree() {
            tree::validate(c)?;
            if !self.vms.is_empty() && c.subject_kind() != SubjectKind::Vm {
                return Err(AlertRuleError::VmsFilter(c.kind()));
            }
            if !self.nodes.is_empty()
                && let Some((_, leaf)) = tree::leaves(c)
                    .into_iter()
                    .find(|(_, t)| t.condition.forbids_nodes())
            {
                return Err(AlertRuleError::NodesFilter(leaf.condition.kind()));
            }
        } else {
            c.validate_leaf()?;
            if !self.vms.is_empty() && !c.about_vms() {
                return Err(AlertRuleError::VmsFilter(c.kind()));
            }
            if !self.nodes.is_empty() && c.forbids_nodes() {
                return Err(AlertRuleError::NodesFilter(c.kind()));
            }
        }
        if self.nodes.len() > MAX_RULE_SUBJECTS || self.vms.len() > MAX_RULE_SUBJECTS {
            return Err(AlertRuleError::TooManySubjects);
        }
        for n in self.nodes.iter().chain(&self.vms) {
            validate_name(n).map_err(AlertRuleError::SubjectName)?;
        }
        Ok(())
    }

    /// 노드 `name`에 걸리는지(`nodes`가 비면 모두)
    pub fn applies_to_node(&self, name: &str) -> bool {
        self.nodes.is_empty() || self.nodes.iter().any(|n| n == name)
    }

    /// VM `name`에 걸리는지(`vms`가 비면 모두)
    pub fn applies_to_vm(&self, name: &str) -> bool {
        self.vms.is_empty() || self.vms.iter().any(|n| n == name)
    }

    /// 이 Task 종류(`TaskOp`의 `kind`)가 `TaskFailed` 규칙에 걸리는지
    pub fn applies_to_op(&self, op: &str) -> bool {
        match &self.condition {
            AlertCondition::TaskFailed { ops } => ops.is_empty() || ops.iter().any(|o| o == op),
            _ => false,
        }
    }
}

// ---- 활성 경보와 상태 기계 ----

/// 경보 대상의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Node,
    Vm,
    Pool,
    Task,
    BackupJob,
    /// 클러스터 SDN(`Sdn` 리소스, 계획 67)
    Sdn,
    /// SDN 라우터(계획 67)
    Router,
    /// 부하 분산기(계획 67)
    LoadBalancer,
    /// 백업(계획 68)
    Backup,
    /// 백업 저장소(계획 68)
    BackupStore,
    /// ACME 인증서(계획 73)
    Certificate,
    /// 적용 묶음(계획 73)
    ApplySet,
    /// DR 복구 계획(계획 76)
    RecoveryPlan,
    /// 클러스터 전체(계획 81 `capacity_runway`의 클러스터 예측)
    Cluster,
    /// API 토큰(계획 88 `token_expiring`)
    ApiToken,
    /// GPU 풀(계획 94-6 `gpu_pool_exhausted`)
    GpuPool,
    /// 복구 시험(계획 108 `recovery_check_failed`)
    RecoveryCheck,
    /// 복구 증명 일정(계획 202 `recovery_proof_*`)
    RecoveryProof,
    /// AI 조치 제안(계획 204 `remediation_waiting`)
    Remediation,
    /// 원격 클러스터(계획 122 `remote_token_expiring`)
    Remote,
    /// 인증 영역(계획 193 `realm_credential_expiring`)
    Realm,
    /// 공유 폴더(계획 194 2부 `share_nearly_full`)
    SharedFolder,
    /// S3 버킷(계획 195 2부 `bucket_nearly_full`·`bucket_key_expiring`)
    S3Bucket,
}

impl SubjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Vm => "vm",
            Self::Pool => "pool",
            Self::Task => "task",
            Self::BackupJob => "backup_job",
            Self::Sdn => "sdn",
            Self::Router => "router",
            Self::LoadBalancer => "load_balancer",
            Self::Backup => "backup",
            Self::BackupStore => "backup_store",
            Self::Certificate => "certificate",
            Self::ApplySet => "apply_set",
            Self::RecoveryPlan => "recovery_plan",
            Self::Cluster => "cluster",
            Self::ApiToken => "api_token",
            Self::GpuPool => "gpu_pool",
            Self::RecoveryCheck => "recovery_check",
            Self::RecoveryProof => "recovery_proof",
            Self::Remediation => "remediation",
            Self::Remote => "remote",
            Self::Realm => "realm",
            Self::SharedFolder => "shared_folder",
            Self::S3Bucket => "s3_bucket",
        }
    }
}

/// 경보가 가리키는 것
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertSubject {
    pub kind: SubjectKind,
    pub id: Uuid,
    /// 알릴 때의 이름
    pub name: String,
    /// 그 일이 일어난 노드 이름(노드·풀 경보는 평가한 노드)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// 링크 경보(`node_link_down`·`bond_degraded`, 계획 75)의 포트·본딩 이름. 한 노드에서 포트마다 경보가 따로다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub port: Option<String>,
    /// 하드웨어 경보(`hw_*` 하나짜리 규칙, 계획 82 §3.4)의 부품 id(`PSU2`·`nvme0n1`). 한 노드에서 부품마다 경보가 따로다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub component: Option<String>,
}

impl AlertSubject {
    /// 경보 키: 규칙 id + 대상 종류·id(+ 포트, + 부품)
    pub fn key(&self, rule: Uuid) -> String {
        match (&self.port, &self.component) {
            (Some(port), _) => format!("{rule}/{}/{}/{port}", self.kind.as_str(), self.id),
            (None, Some(c)) => format!("{rule}/{}/{}/hw/{c}", self.kind.as_str(), self.id),
            (None, None) => format!("{rule}/{}/{}", self.kind.as_str(), self.id),
        }
    }

    /// 알림에 쓰는 이름: 대상 이름, 포트·부품이 있으면 `노드/포트`·`노드/부품`
    pub fn label(&self) -> String {
        match (&self.port, &self.component) {
            (Some(part), _) | (None, Some(part)) => format!("{}/{part}", self.name),
            (None, None) => self.name.clone(),
        }
    }
}

/// 경보의 단계
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AlertState {
    /// 조건이 참이지만 `for_secs`가 아직 지나지 않음
    Pending,
    /// 알림
    Firing,
}

/// 활성 경보 하나
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ActiveAlert {
    pub rule: Uuid,
    pub subject: AlertSubject,
    pub state: AlertState,
    /// 조건이 참이 된 때
    pub since: i64,
    /// 마지막으로 본 값(지표·풀 조건)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub value: Option<f64>,
    /// 마지막으로 알린 때
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_sent: Option<i64>,
    /// `firing`인데 조건이 거짓이 된 때(이만큼 [`RESOLVE_AFTER_MS`] 지나면 해제)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub clear_since: Option<i64>,
    /// 조건 트리(계획 82)에서 마지막으로 참이었을 때 맞은 조건(8개까지). 단일 조건 규칙은 비어 있어 쓰지 않는다(옛 노드도
    /// 모르는 칸을 버리고 읽는다).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub matched: Vec<tree::Match>,
}

impl ActiveAlert {
    /// [`AlertSubject::key`]
    pub fn key(&self) -> String {
        self.subject.key(self.rule)
    }
}

/// 한 번 본 조건
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Observation {
    /// 조건이 참인지
    pub holds: bool,
    /// 본 값(지표·풀 조건)
    pub value: Option<f64>,
}

impl Observation {
    pub fn new(holds: bool, value: Option<f64>) -> Self {
        Self { holds, value }
    }
}

/// 보낼 알림
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// 처음 `firing`
    Fire,
    /// `firing`인 채 `repeat_secs`가 지남
    Repeat,
    /// 해제(`send_resolved`일 때만)
    Resolve,
}

/// 상태(지표·상태 조건) 경보 하나를 한 걸음 진행한다. `seen`이 `None`(값을 모름)이면 단계를 바꾸지 않고 반복만
/// 본다. 돌려준 경보가 `None`이면 활성 경보에서 뺀다. 대상이 사라지면 이 함수를 부르지 않고 알림 없이 뺀다.
/// `resolve_after_ms`는 보통 [`RESOLVE_AFTER_MS`]다(시험이 줄인다).
pub fn advance(
    rule_id: Uuid,
    rule: &AlertRuleSpec,
    subject: &AlertSubject,
    current: Option<ActiveAlert>,
    seen: Option<Observation>,
    now: i64,
    resolve_after_ms: i64,
) -> (Option<ActiveAlert>, Option<Notice>) {
    let for_ms = i64::from(rule.for_secs) * 1000;
    let repeat_due = |a: &ActiveAlert| {
        rule.repeat_secs > 0
            && a.last_sent
                .is_some_and(|t| now - t >= i64::from(rule.repeat_secs) * 1000)
    };
    let Some(seen) = seen else {
        return match current {
            Some(mut a) if a.state == AlertState::Firing && repeat_due(&a) => {
                a.last_sent = Some(now);
                (Some(a), Some(Notice::Repeat))
            }
            other => (other, None),
        };
    };
    match (current, seen.holds) {
        (None, false) => (None, None),
        (None, true) => {
            let mut a = ActiveAlert {
                rule: rule_id,
                subject: subject.clone(),
                state: AlertState::Pending,
                since: now,
                value: seen.value,
                last_sent: None,
                clear_since: None,
                matched: Vec::new(),
            };
            if for_ms == 0 {
                a.state = AlertState::Firing;
                a.last_sent = Some(now);
                return (Some(a), Some(Notice::Fire));
            }
            (Some(a), None)
        }
        (Some(mut a), true) => {
            a.value = seen.value;
            a.clear_since = None;
            match a.state {
                AlertState::Pending if now - a.since >= for_ms => {
                    a.state = AlertState::Firing;
                    a.last_sent = Some(now);
                    (Some(a), Some(Notice::Fire))
                }
                AlertState::Pending => (Some(a), None),
                AlertState::Firing if repeat_due(&a) => {
                    a.last_sent = Some(now);
                    (Some(a), Some(Notice::Repeat))
                }
                AlertState::Firing => (Some(a), None),
            }
        }
        (Some(a), false) if a.state == AlertState::Pending => (None, None),
        (Some(mut a), false) => {
            a.value = seen.value;
            match a.clear_since {
                Some(t) if now - t >= resolve_after_ms => {
                    (None, rule.send_resolved.then_some(Notice::Resolve))
                }
                Some(_) => (Some(a), None),
                None => {
                    a.clear_since = Some(now);
                    (Some(a), None)
                }
            }
        }
    }
}

// ---- 알림 대상 ----

/// 알림 대상 하나. admin만 읽고 쓰며, API 응답에서 비밀을 뺀다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NotificationTargetSpec {
    pub target: TargetConfig,
    /// 끄면 보내지 않는다(시험 보내기는 된다).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub enabled: bool,
}

impl ResourceSpec for NotificationTargetSpec {
    const KIND: Kind = Kind::NotificationTarget;
    type Status = NotificationTargetStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NotificationTargetStatus {}

/// 보내는 방법
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TargetConfig {
    Smtp(SmtpTarget),
    Webhook(WebhookTarget),
}

impl TargetConfig {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Smtp(_) => "smtp",
            Self::Webhook(_) => "webhook",
        }
    }
}

/// SMTP 연결 보안
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SmtpTls {
    /// 평문으로 붙어 STARTTLS(보통 587)
    #[default]
    Starttls,
    /// 처음부터 TLS(보통 465)
    Tls,
    /// 암호화 없음(127.0.0.1 중계용)
    None,
}

/// 메일(일반 텍스트 본문)
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SmtpTarget {
    pub host: String,
    pub port: u16,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub tls: SmtpTls,
    /// AUTH 사용자. 없으면 인증하지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub user: Option<String>,
    /// AUTH 비밀번호. API는 내보내지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub password: Option<String>,
    /// 보내는 주소
    pub from: String,
    /// 받는 주소(1~20개)
    pub to: Vec<String>,
}

// 비밀번호가 로그에 나가지 않게 가린다.
impl std::fmt::Debug for SmtpTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpTarget")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("from", &self.from)
            .field("to", &self.to)
            .finish()
    }
}

/// webhook 본문 형식
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WebhookFormat {
    /// `{version: 1, cluster, state, severity, rule, subject, value, threshold, since, at}`
    #[default]
    Json,
    /// `{"text": …}`(Mattermost·Rocket.Chat과도 맞음)
    Slack,
    /// Teams Workflows Adaptive Card
    Teams,
    /// 텍스트 본문 + `Title`·`Priority`·`Tags` 헤더, `token`이면 `Authorization: Bearer`
    Ntfy,
    /// `{title, message, priority}`, `token`은 `X-Gotify-Key`
    Gotify,
}

impl WebhookFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Slack => "slack",
            Self::Teams => "teams",
            Self::Ntfy => "ntfy",
            Self::Gotify => "gotify",
        }
    }

    /// `token`을 쓰는 형식인지
    pub fn uses_token(self) -> bool {
        matches!(self, Self::Ntfy | Self::Gotify)
    }
}

/// HTTP(S) POST
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct WebhookTarget {
    /// `http(s)://…`. 경로·질의는 비밀로 본다(Slack·Teams URL). API는 [`redact_url`]로 줄여 보인다.
    pub url: String,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub format: WebhookFormat,
    /// 더 붙일 헤더. 값은 비밀로 본다(API는 이름만 보인다).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub headers: BTreeMap<String, String>,
    /// ntfy·Gotify 토큰. API는 내보내지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub token: Option<String>,
    /// 있으면 이 CA(PEM)만 믿는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ca_pem: Option<String>,
}

// URL의 경로·질의, 헤더 값, 토큰이 로그에 나가지 않게 가리고, 긴 CA PEM은 뺀다.
impl std::fmt::Debug for WebhookTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: BTreeMap<&str, &str> =
            self.headers.keys().map(|k| (k.as_str(), "***")).collect();
        f.debug_struct("WebhookTarget")
            .field("url", &redact_url(&self.url))
            .field("format", &self.format)
            .field("headers", &headers)
            .field("token", &self.token.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}

/// URL을 `scheme://host[:port]/…`로 줄인다(경로·질의·사용자 정보를 뺀다). 경로가 `/`뿐이고 질의가 없으면
/// `scheme://host[:port]/`이다. 풀지 못하면 `<invalid url>`이다.
pub fn redact_url(url: &str) -> String {
    let Ok(u) = url::Url::parse(url.trim()) else {
        return "<invalid url>".into();
    };
    let Some(host) = u.host_str() else {
        return "<invalid url>".into();
    };
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    let tail = if u.path() == "/" && u.query().is_none() && u.fragment().is_none() {
        "/"
    } else {
        "/…"
    };
    format!("{}://{host}{port}{tail}", u.scheme())
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TargetError {
    #[error("invalid SMTP host {0:?}")]
    Host(String),
    #[error("the SMTP port must not be 0")]
    Port,
    #[error("a password needs a user")]
    PasswordWithoutUser,
    #[error("invalid SMTP user")]
    User,
    #[error("invalid mail address {0:?}")]
    Address(String),
    #[error("give 1-{MAX_SMTP_RECIPIENTS} recipients, not {0}")]
    Recipients(usize),
    #[error("invalid webhook url {0}: use http:// or https:// with a host")]
    Url(String),
    #[error("give at most {MAX_WEBHOOK_HEADERS} headers")]
    TooManyHeaders,
    #[error("invalid header {0:?}")]
    Header(String),
    #[error("an empty or invalid token")]
    Token,
    #[error("format {0} does not use a token; put it in headers")]
    TokenUnused(&'static str),
    #[error("ca_pem must hold a PEM certificate")]
    CaPem,
}

impl NotificationTargetSpec {
    /// 형식만 본다(닿는지는 시험 보내기가 본다). 오류 문구에 비밀을 넣지 않는다.
    pub fn validate(&self) -> Result<(), TargetError> {
        match &self.target {
            TargetConfig::Smtp(s) => s.validate(),
            TargetConfig::Webhook(w) => w.validate(),
        }
    }
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// `local@domain` 모양(공백·제어 문자·`<>,;"` 없음)인지만 본다.
fn valid_address(a: &str) -> bool {
    let Some((local, domain)) = a.rsplit_once('@') else {
        return false;
    };
    a.len() <= 254
        && !local.is_empty()
        && !domain.is_empty()
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !a
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>,;\"()[]\\".contains(c))
}

impl SmtpTarget {
    pub fn validate(&self) -> Result<(), TargetError> {
        let host = &self.host;
        if host.is_empty()
            || host.len() > 253
            || host.chars().any(|c| c.is_whitespace() || c.is_control())
            || host.contains(['/', '@'])
        {
            return Err(TargetError::Host(host.clone()));
        }
        if self.port == 0 {
            return Err(TargetError::Port);
        }
        if self.password.is_some() && self.user.is_none() {
            return Err(TargetError::PasswordWithoutUser);
        }
        if let Some(user) = &self.user
            && (user.is_empty() || has_control(user))
        {
            return Err(TargetError::User);
        }
        if !valid_address(&self.from) {
            return Err(TargetError::Address(self.from.clone()));
        }
        if self.to.is_empty() || self.to.len() > MAX_SMTP_RECIPIENTS {
            return Err(TargetError::Recipients(self.to.len()));
        }
        if let Some(a) = self.to.iter().find(|a| !valid_address(a)) {
            return Err(TargetError::Address(a.clone()));
        }
        Ok(())
    }
}

/// HTTP 헤더 이름(토큰 문자)인지
fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// 보내는 쪽이 정하는 헤더(바꾸지 못함)
const RESERVED_HEADERS: [&str; 4] = ["host", "content-length", "transfer-encoding", "connection"];

impl WebhookTarget {
    pub fn validate(&self) -> Result<(), TargetError> {
        let ok = url::Url::parse(self.url.trim()).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty())
        });
        if !ok {
            return Err(TargetError::Url(redact_url(&self.url)));
        }
        if self.headers.len() > MAX_WEBHOOK_HEADERS {
            return Err(TargetError::TooManyHeaders);
        }
        for (name, value) in &self.headers {
            if !valid_header_name(name)
                || RESERVED_HEADERS.contains(&name.to_ascii_lowercase().as_str())
                || has_control(value)
            {
                return Err(TargetError::Header(name.clone()));
            }
        }
        if let Some(token) = &self.token {
            if token.is_empty() || has_control(token) {
                return Err(TargetError::Token);
            }
            if !self.format.uses_token() {
                return Err(TargetError::TokenUnused(self.format.as_str()));
            }
        }
        if let Some(pem) = &self.ca_pem
            && !pem.contains("-----BEGIN CERTIFICATE-----")
        {
            return Err(TargetError::CaPem);
        }
        Ok(())
    }
}

// ---- 보낸 기록 ----

/// 알림의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NotificationState {
    /// 발생(반복 포함)
    Firing,
    Resolved,
    /// 이벤트 조건
    Event,
    /// 시험 보내기
    Test,
}

/// 보낸 알림 하나(보낸 노드의 `alerts/history.log` 한 줄)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotificationRecord {
    /// 보낸(또는 마지막으로 해 본) 때
    pub at: i64,
    /// 보낸 노드 이름
    pub node: String,
    /// 규칙 이름(시험 보내기는 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rule: Option<String>,
    /// 대상 이름(예: VM 이름, 시험 보내기는 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub subject: Option<String>,
    pub state: NotificationState,
    /// 알림 대상 이름. admin이 아닌 사용자에게는 보이지 않는다(빈 이름이면 빼고 보낸다).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub target: String,
    pub ok: bool,
    /// 실패 이유. 보낸 쪽이 비밀을 지운 문구다(대기열이 넘쳐 버렸으면 `dropped`로 시작). admin이 아닌 사용자에게는
    /// 보이지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

// ---- 노드 사이 읽기(`ReadAlerts`)와 API 응답 ----

/// `GET /alerts/history`의 기본·최대 개수
pub const DEFAULT_HISTORY_LIMIT: u32 = 200;
pub const MAX_HISTORY_LIMIT: u32 = 5000;

/// 보낸 기록을 읽는 창(시각은 ms, 둘 다 포함)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryWindow {
    pub since: i64,
    pub until: i64,
    /// 새 것부터 이만큼(+1, 잘렸는지 알려고)
    pub limit: u32,
}

/// 한 노드의 경보 읽기(peer RPC `ReadAlerts`)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AlertsQuery {
    /// 있으면 보낸 기록도 읽는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryWindow>,
    /// 있으면 이 규칙(저장 안 함)을 이 노드의 지금 값으로 평가한다(계획 82 `POST /alert-rules/-preview` — 범위
    /// `AlertPreview`). 옛 노드는 이 칸을 버리므로 답에 `preview`가 없다(`unsupported`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<AlertRuleSpec>,
}

/// 한 노드가 가진 노드 경보와 보낸 기록
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AlertsReply {
    /// 그 노드가 평가하는 활성 경보(`pending` 포함)
    #[serde(default)]
    pub active: Vec<ActiveAlert>,
    /// 보낸 기록(새 것부터, 최대 `limit + 1`개)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<NotificationRecord>,
    /// 활성 경보가 상한(노드마다 500개)을 넘어 더 생긴 경보를 따라가지 못하고 있다.
    #[serde(default, skip_serializing_if = "is_false")]
    pub overflow: bool,
    /// `query.preview`의 평가(그 노드가 보는 대상들)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<NodePreview>,
}

// ---- 지금 평가(계획 82 `POST /alert-rules/-preview`) ----

/// 미리 평가에서 한 노드가 본 대상들
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct NodePreview {
    #[serde(default)]
    pub subjects: Vec<PreviewSubject>,
    /// 대상이 [`MAX_PREVIEW_SUBJECTS`]개를 넘어 잘렸다.
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<PreviewNote>,
}

/// 지금 평가의 덧말 하나: 화면이 번역할 `code`와 영어 문구(`message`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PreviewNote {
    /// `durations_not_checked`(지속 시간을 따지지 않음)·`node_state_unreadable`(노드가 제 상태를 읽지 못함)·
    /// `sdn_on_leader`(SDN 관찰은 리더에만)·`power_on_leader`(오프라인 노드 전원 읽기는 리더 경보 엔진에만)
    pub code: String,
    pub message: String,
}

impl PreviewNote {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// 미리 평가가 보이는 대상 수 상한
pub const MAX_PREVIEW_SUBJECTS: usize = 200;

/// `POST /alert-rules/-preview`의 몸
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AlertPreviewRequest {
    /// 평가할 규칙(저장하지 않는다)
    pub spec: AlertRuleSpec,
}

/// 대상 하나의 지금 평가
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PreviewSubject {
    pub subject: AlertSubject,
    pub truth: tree::Truth,
    /// 맞은(참인) 조건
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub matched: Vec<tree::Match>,
    /// 트리와 같은 모양의 잎마다 결과(카드마다 점)
    pub tree: tree::TermResult,
    /// 저장된 같은 규칙의 경보가 이 대상에서 이어진 시간(ms) — "참인 채 3분 10초"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub active_ms: Option<i64>,
}

/// `POST /alert-rules/-preview`의 응답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertPreviewResponse {
    /// 평가하는 자리(`node`·`leader`)
    pub evaluator: String,
    /// 참 먼저, 모름, 거짓 순(같으면 대상 이름 순)
    pub subjects: Vec<PreviewSubject>,
    /// 대상이 200개를 넘어 잘렸다.
    pub truncated: bool,
    /// 사람에게 보일 덧말("지속 시간은 따지지 않았습니다" 따위 — 화면은 `code`로 번역한다)
    pub notes: Vec<PreviewNote>,
    /// 답하지 않은 노드(그 노드의 대상은 빠진다)
    pub unreachable: Vec<String>,
    /// 미리 평가를 모르는 옛 노드
    pub unsupported: Vec<String>,
}

/// `GET /alerts`의 경보 하나(규칙 이름·심각도를 붙인 [`ActiveAlert`])
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertView {
    pub rule: Uuid,
    pub rule_name: String,
    pub severity: Severity,
    /// 조건 종류(`node_metric`, `node_offline` …)
    pub condition: String,
    pub subject: AlertSubject,
    pub state: AlertState,
    pub since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub value: Option<f64>,
    /// 문턱(지표·풀 조건)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub threshold: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_sent: Option<i64>,
    /// 해제를 기다리기 시작한 때(조건이 거짓이 됨)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub clear_since: Option<i64>,
    /// 조건 트리(계획 82)에서 맞은 조건(웹 경보 목록이 행 아래 작은 글로 보인다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub matched: Vec<tree::Match>,
    /// 지금 이 경보의 알림을 막는 무음 이름(계획 111-2)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub silenced_by: Option<String>,
}

/// `GET /alerts`의 응답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertsResponse {
    /// `firing` 먼저, 심각도 높은 것 먼저, 오래된 것 먼저
    pub alerts: Vec<AlertView>,
    /// 답하지 않은 노드 이름(그 노드의 노드 경보는 보이지 않는다)
    pub unreachable: Vec<String>,
    /// 경보를 모르는 옛 노드 이름
    pub unsupported: Vec<String>,
    /// 활성 경보가 상한을 넘은 노드 이름
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub overflowing: Vec<String>,
}

/// `GET /alerts/history`의 응답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotificationHistoryResponse {
    /// 새 것부터
    pub records: Vec<NotificationRecord>,
    pub unreachable: Vec<String>,
    pub unsupported: Vec<String>,
    /// `limit`보다 많아 잘랐다.
    pub truncated: bool,
}

/// 시험 보내기의 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotificationTestResult {
    pub ok: bool,
    /// 실패 이유(비밀을 지운 문구)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 응답의 알림 대상. 비밀(비밀번호·토큰·헤더 값·URL의 경로와 질의) 대신 있는지만 보인다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotificationTargetView {
    pub id: Uuid,
    pub name: String,
    pub revision: u64,
    pub enabled: bool,
    pub target: TargetConfigView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TargetConfigView {
    Smtp(SmtpTargetView),
    Webhook(WebhookTargetView),
}

/// [`SmtpTarget`]에서 `password`를 뺀 것
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SmtpTargetView {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub user: Option<String>,
    pub has_password: bool,
    pub from: String,
    pub to: Vec<String>,
}

/// [`WebhookTarget`]에서 비밀을 뺀 것
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WebhookTargetView {
    /// [`redact_url`]로 줄인 URL(`scheme://host[:port]/…`). 바꾸기 본문에 이 값을 그대로 주면 저장된 URL을 지킨다.
    pub url: String,
    pub format: WebhookFormat,
    /// 헤더 이름(값은 비밀)
    pub header_names: Vec<String>,
    pub has_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ca_pem: Option<String>,
}

impl From<TargetConfig> for TargetConfigView {
    fn from(t: TargetConfig) -> Self {
        match t {
            TargetConfig::Smtp(s) => Self::Smtp(SmtpTargetView {
                host: s.host,
                port: s.port,
                tls: s.tls,
                user: s.user,
                has_password: s.password.is_some(),
                from: s.from,
                to: s.to,
            }),
            TargetConfig::Webhook(w) => Self::Webhook(WebhookTargetView {
                url: redact_url(&w.url),
                format: w.format,
                header_names: w.headers.into_keys().collect(),
                has_token: w.token.is_some(),
                ca_pem: w.ca_pem,
            }),
        }
    }
}

impl From<NotificationTarget> for NotificationTargetView {
    fn from(t: NotificationTarget) -> Self {
        Self {
            id: t.id,
            name: t.name,
            revision: t.revision,
            enabled: t.spec.enabled,
            target: t.spec.target.into(),
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn default_repeat_secs() -> u32 {
    DEFAULT_REPEAT_SECS
}

fn is_default_repeat(n: &u32) -> bool {
    *n == DEFAULT_REPEAT_SECS
}

/// "링크 경보 켜기"(계획 75 §3.4)의 권하는 규칙: 업링크 포트 끊김 critical 30초, 본딩 저하 warning 60초. 대상은
/// `targets`다. SDN 묶음(`sdn::default_rules`)과 따로 둔다 — SDN을 쓰지 않는 클러스터에도 링크는 있다.
pub fn link_default_rules(targets: &[String]) -> Vec<(&'static str, AlertRuleSpec)> {
    let rule = |condition, severity, for_secs| AlertRuleSpec {
        enabled: true,
        condition,
        for_secs,
        severity,
        targets: targets.to_vec(),
        repeat_secs: DEFAULT_REPEAT_SECS,
        send_resolved: true,
        nodes: Vec::new(),
        vms: Vec::new(),
    };
    vec![
        (
            "node-link-down",
            rule(
                AlertCondition::NodeLinkDown {
                    ports: None,
                    role: LinkRole::Uplink,
                    speed_drop: false,
                },
                Severity::Critical,
                30,
            ),
        ),
        (
            "bond-degraded",
            rule(AlertCondition::BondDegraded, Severity::Warning, 60),
        ),
    ]
}

/// "DR 경보 켜기"(계획 76 §3.4)의 권하는 규칙: 복구 계획의 RPO 넘음 warning(보호 상태는 1분마다 다시 세므로 지속 시간 0),
/// DR 실행 실패·멈춤 warning(이벤트), 재해 뒤 운영 쪽이 돌아옴 critical(두 벌 위험). 대상은 `targets`다. 모든 계획에 걸린다(`plans` 비움).
pub fn dr_default_rules(targets: &[String]) -> Vec<(&'static str, AlertRuleSpec)> {
    let rule = |condition| AlertRuleSpec {
        enabled: true,
        condition,
        for_secs: 0,
        severity: Severity::Warning,
        targets: targets.to_vec(),
        repeat_secs: DEFAULT_REPEAT_SECS,
        send_resolved: true,
        nodes: Vec::new(),
        vms: Vec::new(),
    };
    vec![
        (
            "dr-rpo-exceeded",
            rule(AlertCondition::DrRpoExceeded { plans: Vec::new() }),
        ),
        (
            "dr-run-failed",
            rule(AlertCondition::DrRunFailed { plans: Vec::new() }),
        ),
        (
            "dr-source-returned",
            AlertRuleSpec {
                severity: Severity::Critical,
                ..rule(AlertCondition::DrSourceReturned { plans: Vec::new() })
            },
        ),
    ]
}

/// 계획 79가 깐 기본 안전 규칙 이름(13개). 설정 표지가 이름 목록(`status.alerts.defaults`, 계획 82) 없이 `defaults_installed`만
/// 있으면 이것들을 깐 것으로 읽는다 — 뒤 판이 [`default_safety_rules`]에 더한 규칙만 한 번 더 깔린다.
pub const PLAN79_DEFAULT_RULES: &[&str] = &[
    "default-node-offline",
    "default-vm-failed",
    "default-dr-source-returned",
    "default-dr-rpo-exceeded",
    "default-dr-run-failed",
    "default-backup-suspicious",
    "default-backup-verify-failed",
    "default-backup-store-unavailable",
    "default-node-link-down",
    "default-bond-degraded",
    "default-certificate-expiring",
    "default-sdn-quorum-lost",
    "default-node-joined",
];

/// 계획 81이 따로 표지(`status.alerts.capacity_defaults_installed`)를 두고 깐 용량 기본 규칙 이름(2개). 그 표지가 있으면 이것들을
/// 깐 것으로 읽는다.
pub const PLAN81_DEFAULT_RULES: &[&str] = &[
    "default-ha-capacity-insufficient",
    "default-capacity-runway",
];

/// 기본 안전 규칙(계획 79 §2): 새 클러스터와 이 판으로 처음 올라온 클러스터에 리더가 한 번 깐다(대상 없음 — 화면에만 울리고,
/// "기본 규칙에 알림 대상 붙이기"로 대상을 더한다). 이름은 `default-<조건>`(`_` → `-`)이고 [`DEFAULT_RULE_LABEL`]을 붙인다.
/// 같은 VM 두 벌(`dr_source_returned`)·의심 백업·노드 꺼짐·SDN 정족수·업링크 끊김은 critical, 합류는 info가 아니라
/// warning(모르는 합류는 보안 일), 나머지는 warning이다. 설계 목록에 DR 실행 실패(`dr_run_failed`)를 더했다 — DR 계획
/// 경고(셋 가운데 빠진 것)가 새 클러스터에서 늘 나지 않게.
///
/// 용량 조건 둘(계획 81 — [`AlertCondition::is_capacity`])은 모든 노드가 `capacity-forecast`를 알 때만 깔고 따로 표지를
/// 둔다(`status.alerts.capacity_defaults_installed` — 이미 깔린 클러스터에도 한 번 더한다). HA 대비는 비우기·재시작 중
/// 잠깐 모자란 것으로 울리지 않게 5분, 용량 예측은 하루 값이라 하루마다 다시 알린다.
pub fn default_safety_rules() -> Vec<(&'static str, AlertRuleSpec)> {
    let rule = |condition, severity, for_secs| AlertRuleSpec {
        enabled: true,
        condition,
        for_secs,
        severity,
        targets: Vec::new(),
        repeat_secs: DEFAULT_REPEAT_SECS,
        send_resolved: true,
        nodes: Vec::new(),
        vms: Vec::new(),
    };
    let plans = Vec::new;
    vec![
        (
            "default-node-offline",
            rule(AlertCondition::NodeOffline, Severity::Critical, 60),
        ),
        (
            "default-vm-failed",
            rule(AlertCondition::VmFailed, Severity::Warning, 0),
        ),
        (
            "default-dr-source-returned",
            rule(
                AlertCondition::DrSourceReturned { plans: plans() },
                Severity::Critical,
                0,
            ),
        ),
        (
            "default-dr-rpo-exceeded",
            rule(
                AlertCondition::DrRpoExceeded { plans: plans() },
                Severity::Warning,
                0,
            ),
        ),
        (
            "default-dr-run-failed",
            rule(
                AlertCondition::DrRunFailed { plans: plans() },
                Severity::Warning,
                0,
            ),
        ),
        (
            "default-dr-replica-failed",
            rule(
                AlertCondition::DrReplicaFailed { plans: plans() },
                Severity::Warning,
                0,
            ),
        ),
        (
            "default-recovery-proof-failed",
            rule(AlertCondition::RecoveryProofFailed, Severity::Warning, 0),
        ),
        (
            "default-recovery-proof-overdue",
            rule(AlertCondition::RecoveryProofOverdue, Severity::Warning, 0),
        ),
        (
            "default-ransomware-suspected",
            rule(AlertCondition::RansomwareSuspected, Severity::Critical, 0),
        ),
        (
            "default-remediation-waiting",
            rule(AlertCondition::RemediationWaiting, Severity::Warning, 0),
        ),
        (
            "default-vm-trust-violated",
            rule(AlertCondition::VmTrustViolated, Severity::Critical, 0),
        ),
        (
            "default-backup-suspicious",
            rule(AlertCondition::BackupSuspicious, Severity::Critical, 0),
        ),
        (
            "default-backup-verify-failed",
            rule(AlertCondition::BackupVerifyFailed, Severity::Warning, 0),
        ),
        (
            "default-backup-store-unavailable",
            rule(
                AlertCondition::BackupStoreUnavailable,
                Severity::Warning,
                300,
            ),
        ),
        (
            "default-node-link-down",
            rule(
                AlertCondition::NodeLinkDown {
                    ports: None,
                    role: LinkRole::Uplink,
                    speed_drop: false,
                },
                Severity::Critical,
                30,
            ),
        ),
        (
            "default-bond-degraded",
            rule(AlertCondition::BondDegraded, Severity::Warning, 60),
        ),
        (
            "default-certificate-expiring",
            rule(
                AlertCondition::CertificateExpiring {
                    days: default_expiring_days(),
                },
                Severity::Warning,
                0,
            ),
        ),
        (
            "default-sdn-quorum-lost",
            rule(AlertCondition::SdnQuorumLost, Severity::Critical, 0),
        ),
        (
            "default-node-joined",
            AlertRuleSpec {
                // 한 번 울리고 정해진 시간 뒤 풀린다 — 다시 보내지도, 풀림을 알리지도 않는다.
                repeat_secs: 0,
                send_resolved: false,
                ..rule(AlertCondition::NodeJoined, Severity::Warning, 0)
            },
        ),
        (
            "default-ha-capacity-insufficient",
            rule(
                AlertCondition::HaCapacityInsufficient {
                    level: HaAlertLevel::Insufficient,
                },
                Severity::Warning,
                300,
            ),
        ),
        (
            "default-capacity-runway",
            AlertRuleSpec {
                repeat_secs: 86_400,
                ..rule(
                    AlertCondition::CapacityRunway {
                        days: default_runway_days(),
                        resources: Vec::new(),
                    },
                    Severity::Warning,
                    0,
                )
            },
        ),
        // 계획 86: 오버커밋 한도 넘침(기능 `overcommit` — 모든 노드가 알 때 깐다). 한도가 없으면 울리지 않는다. 비율을 바꾼 뒤
        // 잠깐 넘치는 것(옮기는 중)으로 울리지 않게 5분.
        (
            "default-overcommit-exceeded",
            rule(
                AlertCondition::OvercommitExceeded {
                    resource: OvercommitResource::Any,
                },
                Severity::Warning,
                300,
            ),
        ),
        // 계획 92: SDN 자동 관리 실패(기능 `sdn-builtin` — 모든 노드가 알 때 깐다). 자동 관리가 없으면 대상이 없어 울리지 않는다.
        // 둘째 실패·멈춤에서 곧바로.
        (
            "default-sdn-auto-failed",
            rule(AlertCondition::SdnAutoFailed, Severity::Warning, 0),
        ),
        // 계획 82 §7.5: 하드웨어(기능 `hardware-health` — 모든 노드가 알 때 깐다). 원천이 없는 노드에서는 늘 거짓이라 시끄럽지
        // 않다. 온도·팬은 BMC마다 문턱 품질이 달라 기본에서 뺀다(템플릿으로).
        (
            "default-hw-psu-redundancy-lost",
            rule(AlertCondition::HwPsuRedundancyLost, Severity::Warning, 60),
        ),
        (
            "default-hw-disk-failing",
            rule(
                AlertCondition::HwDiskFailing {
                    level: HwLevel::Warning,
                    wear_percent: default_wear_percent(),
                },
                Severity::Warning,
                0,
            ),
        ),
        (
            "default-hw-memory-errors",
            rule(
                AlertCondition::HwMemoryErrors {
                    corrected_per_hour: 0,
                },
                Severity::Critical,
                0,
            ),
        ),
        (
            "default-hw-raid-degraded",
            rule(AlertCondition::HwRaidDegraded, Severity::Warning, 60),
        ),
        // 계획 91-4 §9.6: 클러스터 안 sanlock host_id 겹침(기능 `lvm-shared-identity` — 모든 노드가 알 때 깐다). 공유 LVM
        // 풀이 없으면 늘 거짓이다.
        (
            "default-pool-lock-host-conflict",
            rule(AlertCondition::PoolLockHostConflict, Severity::Warning, 0),
        ),
        // 계획 181: 공유 LVM 풀의 끊긴 경로(기능 `san-connect` — 모든 노드가 알 때 깐다). 잠깐 다시 붙는 것으로 울리지 않게 1분.
        (
            "default-pool-path-down",
            rule(AlertCondition::PoolPathDown, Severity::Warning, 60),
        ),
        // 계획 93 §8.2: 깨우지 못한 대기 노드(기능 `dpm` — 모든 노드가 알 때 깐다). 대기 노드가 없으면 늘 거짓이다.
        (
            "default-node-wake-failed",
            rule(AlertCondition::NodeWakeFailed, Severity::Critical, 0),
        ),
        // 계획 94-6 §10.4: GPU(기능 `gpu` — 모든 노드가 알 때 깐다). GPU가 없는 클러스터에서는 대상이 없어 울리지 않는다. 온도는
        // 잠깐 오른 것으로 울리지 않게 5분 내내 넘을 때.
        (
            "default-gpu-xid",
            rule(
                AlertCondition::GpuXid {
                    critical_set: Vec::new(),
                },
                Severity::Critical,
                0,
            ),
        ),
        (
            "default-gpu-ecc-uncorrectable",
            rule(AlertCondition::GpuEccUncorrectable, Severity::Critical, 0),
        ),
        (
            "default-gpu-temperature",
            rule(
                AlertCondition::GpuTemperature { celsius: None },
                Severity::Warning,
                300,
            ),
        ),
        (
            "default-gpu-missing",
            rule(AlertCondition::GpuMissing, Severity::Critical, 0),
        ),
        (
            "default-gpu-pool-exhausted",
            rule(AlertCondition::GpuPoolExhausted, Severity::Warning, 0),
        ),
        // 계획 103-4: 노드가 키 공급자의 KEK를 갖지 못함(기능 `disk-encryption` — 모든 노드가 알 때 깐다). 새 노드가 합류해
        // 키를 받는 사이·KMS가 잠깐 끊긴 것으로 울리지 않게 1분 내내일 때.
        (
            "default-key-provider-unreachable",
            rule(
                AlertCondition::KeyProviderUnreachable,
                Severity::Critical,
                60,
            ),
        ),
        // 계획 104 §2.4: 잠금 모드를 따르지 않는 노드(기능 `lockdown` — 모든 노드가 알 때 깐다). 잠금이 꺼져 있으면 늘 거짓이다.
        (
            "default-node-lockdown-overridden",
            rule(AlertCondition::NodeLockdownOverridden, Severity::Warning, 0),
        ),
        // 계획 105 §3.5: 신뢰되지 않은 노드(critical)와 승인을 기다리는 노드(warning) — 기능 `host-trust`(모든 노드가 알 때
        // 깐다). 호스트 신뢰가 꺼져 있으면 늘 거짓이다.
        (
            "default-node-untrusted",
            rule(AlertCondition::NodeUntrusted, Severity::Critical, 0),
        ),
        (
            "default-node-trust-unapproved",
            rule(AlertCondition::NodeTrustUnapproved, Severity::Warning, 0),
        ),
        // 계획 171: 서명을 기다리는 노드 인증서(기능 `ca-lock`). 관리자가 바로 서명하면 울리지 않게 5분 내내일 때
        (
            "default-ca-request-waiting",
            rule(AlertCondition::CaRequestWaiting, Severity::Warning, 300),
        ),
        // 계획 172: 저장된 비밀을 푸는 키가 없는 노드(기능 `sealed-secrets`). 켜지거나 합류한 노드가 키를 받는 사이에 울리지 않게 1분
        // 내내일 때
        (
            "default-node-secrets-locked",
            rule(AlertCondition::NodeSecretsLocked, Severity::Critical, 60),
        ),
        // 계획 182: 노드 간 암호화가 막힌 노드(기능 `wire-encryption`). 켜는 동안과 노드가 재부팅한 뒤 키를 주고받는 사이에 울리지
        // 않게 3분 내내일 때. 꺼져 있으면 늘 거짓이다.
        (
            "default-wire-encryption-failed",
            rule(
                AlertCondition::WireEncryptionFailed,
                Severity::Critical,
                180,
            ),
        ),
        // 계획 183: 복사하지 못하는 포트 미러링이 있는 노드(기능 `port-mirror`). 대상 VM이 재시작하거나 옮겨 가는 사이에 울리지 않게
        // 5분 내내일 때
        (
            "default-port-mirror-failed",
            rule(AlertCondition::PortMirrorFailed, Severity::Warning, 300),
        ),
        // 계획 184: BGP 세션이 끊긴 라우터의 게이트웨이 노드(기능 `router-bgp`). 게이트웨이가 넘어가는 몇 초에는 울리지 않게 1분 내내일 때
        (
            "default-router-bgp-down",
            rule(AlertCondition::RouterBgpDown, Severity::Critical, 60),
        ),
        // 계획 185: EVPN 이웃과 하나도 연결되지 않은 노드(기능 `evpn-zone`). 데몬이 다시 시작하는 사이에는 울리지 않게 1분 내내일 때
        (
            "default-evpn-down",
            rule(AlertCondition::EvpnDown, Severity::Critical, 60),
        ),
        // 계획 170: 모르는 파일이 실행된 노드(기능 `exec-watch` — 모든 노드가 알 때 깐다). 꾸러미를 까는 도중에는 아직 rpm DB에
        // 없는 파일이 돌 수 있어 5분 내내일 때. 감시가 꺼져 있으면 늘 거짓이다.
        (
            "default-node-unknown-executable",
            rule(
                AlertCondition::NodeUnknownExecutable,
                Severity::Warning,
                300,
            ),
        ),
        // 계획 170-2: 실행 기록이 TPM과 맞지 않는 노드. 리더가 어긋남을 다시 받아 확인한 뒤에 적으므로 곧바로 울린다.
        (
            "default-node-exec-log-tampered",
            rule(AlertCondition::NodeExecLogTampered, Severity::Critical, 0),
        ),
        // 계획 107 §5.3: 내장 DHCP가 tap에 붙지 못한 노드(기능 `kernel-ipam` — 모든 노드가 알 때 깐다). VM이 켜지고 꺼지는
        // 사이의 잠깐 오류로 울리지 않게 5분 내내일 때.
        (
            "default-dhcp-failing",
            rule(AlertCondition::DhcpFailing, Severity::Warning, 300),
        ),
        // 계획 117 §b: 리스가 자꾸 끊겼다 붙는 노드(기능 `ha-flap` — 모든 노드가 알 때 깐다). 표시 자체가 창 안의 셈이므로
        // 곧바로 울린다.
        (
            "default-node-unstable",
            rule(AlertCondition::NodeUnstable, Severity::Warning, 0),
        ),
        // 계획 122 §5·§3.4: 원격 토큰이 곧 끝나는데 교체가 안 됨(warning)·토큰 재사용으로 계열 폐기(critical) — 기능
        // `api-token-policy`(모든 노드가 알 때 깐다). 원격·교체 계열이 없으면 늘 거짓이다.
        (
            "default-remote-token-expiring",
            rule(
                AlertCondition::RemoteTokenExpiring { days: 14 },
                Severity::Warning,
                0,
            ),
        ),
        // 계획 193: SAML 인증서나 SCIM 토큰이 곧 만료됨 — 기능 `saml-scim`. 그런 영역이 없으면 늘 거짓이다.
        (
            "default-realm-credential-expiring",
            rule(
                AlertCondition::RealmCredentialExpiring { days: 30 },
                Severity::Warning,
                0,
            ),
        ),
        (
            "default-token-reuse-detected",
            rule(AlertCondition::TokenReuseDetected, Severity::Critical, 0),
        ),
        // 계획 127-1: 감사 로그 해시 사슬이 깨진 노드(critical — 기능 `audit-chain`, 모든 노드가 알 때 깐다). 노드가 확인할 때만
        // 바뀌므로 곧바로 울린다.
        (
            "default-audit-chain-broken",
            rule(AlertCondition::AuditChainBroken, Severity::Critical, 0),
        ),
        // 계획 143-5b: 높음 이상 권고에 걸린 노드(warning — 기능 `security-advisories`, 모든 노드가 알 때 깐다). 권고 파일을
        // 가져오거나 노드 판이 바뀔 때만 바뀌므로 곧바로 울린다.
        (
            "default-security-advisory",
            rule(AlertCondition::SecurityAdvisory, Severity::Warning, 0),
        ),
        // 계획 151-2: 감사 로그를 쓰지 못하는 노드(critical — 기능 `audit-hardening`). 저장 실패 때 동작과 상관없이 울린다.
        (
            "default-audit-write-failed",
            rule(AlertCondition::AuditWriteFailed, Severity::Critical, 0),
        ),
        (
            "default-audit-retention-short",
            rule(AlertCondition::AuditRetentionShort, Severity::Warning, 0),
        ),
        // 계획 177: 보호되지 않은 채 도는 FT VM, 넘어감, 거듭 실패하는 다시 이중화(기능 `vm-ft`, 모든 노드가 알 때 깐다). 백업과 다시
        // 이중화가 끝날 틈을 준다.
        (
            "default-ft-unprotected",
            rule(AlertCondition::FtUnprotected, Severity::Warning, 300),
        ),
        (
            "default-ft-failover",
            AlertRuleSpec {
                repeat_secs: 0,
                send_resolved: false,
                ..rule(AlertCondition::FtFailover, Severity::Warning, 0)
            },
        ),
        (
            "default-ft-seed-failed",
            rule(AlertCondition::FtSeedFailed, Severity::Critical, 0),
        ),
        // 계획 187: 켜진 VM의 USB 장치가 5분 내내 이어지지 않음(기능 `usb-redirect`). 노드가 다시 켜지는 사이에는 울리지 않는다.
        (
            "default-usb-disconnected",
            rule(AlertCondition::UsbDisconnected, Severity::Warning, 300),
        ),
        // 계획 189: 링크가 있던 FC 포트가 1분 내내 끊김(기능 `fc-san`). 남은 경로로 계속 도는지는 `pool_path_down`이 본다.
        (
            "default-node-fc-port-down",
            rule(AlertCondition::NodeFcPortDown, Severity::Warning, 60),
        ),
        // 계획 194: CephFS의 active MDS가 1분, standby MDS가 5분 내내 없음(기능 `ceph-fs`). 데몬을 다시 켜는 사이에는 울리지 않는다.
        (
            "default-ceph-fs-down",
            rule(AlertCondition::CephFsDown, Severity::Critical, 60),
        ),
        (
            "default-ceph-fs-no-standby",
            rule(AlertCondition::CephFsNoStandby, Severity::Warning, 300),
        ),
        // 계획 195: 답하는 S3 게이트웨이가 1분 내내 없음, 하나가 5분 내내 답하지 않음(기능 `ceph-s3`). 다시 켜는 사이에는 울리지 않는다.
        (
            "default-s3-down",
            rule(AlertCondition::S3Down, Severity::Critical, 60),
        ),
        (
            "default-s3-gateway-down",
            rule(AlertCondition::S3GatewayDown, Severity::Warning, 300),
        ),
        // 계획 195 2부: 버킷이 제한의 90 %를 넘음, 접근 키의 기한이 7일 안(기능 `s3-buckets`)
        (
            "default-bucket-nearly-full",
            rule(AlertCondition::BucketNearlyFull, Severity::Warning, 0),
        ),
        (
            "default-bucket-key-expiring",
            rule(AlertCondition::BucketKeyExpiring, Severity::Warning, 0),
        ),
        // 계획 194 2부: 공유 폴더가 크기 제한의 90 %를 넘음, 켜진 VM의 공유 폴더 서비스가 끝남(기능 `shared-folders`)
        (
            "default-share-nearly-full",
            rule(AlertCondition::ShareNearlyFull, Severity::Warning, 0),
        ),
        (
            "default-share-failed",
            rule(AlertCondition::ShareFailed, Severity::Critical, 0),
        ),
        // 계획 188: 되찾은 메모리를 5분 내내 되읽는 VM(기능 `memory-reclaim`). 보장 메모리를 올리거나 옮길 때다.
        (
            "default-vm-memory-refault",
            rule(
                AlertCondition::VmMetric {
                    metric: VmAlertMetric::MemRefault,
                    op: AlertOp::Gt,
                    value: (10 << 20) as f64,
                },
                Severity::Warning,
                300,
            ),
        ),
        // 계획 188 §3: 회수로도 여유가 7 %에 못 미치는 노드. 곧 커널이 VM을 강제 종료할 수 있다.
        (
            "default-node-memory-low",
            rule(
                AlertCondition::NodeMetric {
                    metric: NodeAlertMetric::MemPercent,
                    op: AlertOp::Gt,
                    value: 93.0,
                },
                Severity::Critical,
                60,
            ),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 계획 127-1: 감사 사슬 조건은 리더가 노드마다 평가하고 기능 `audit-chain`이며, 기본 규칙은 critical이다.
    #[test]
    fn audit_chain_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "audit_chain_broken" })).unwrap();
        assert_eq!(c, AlertCondition::AuditChainBroken);
        assert_eq!(c.kind(), "audit_chain_broken");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_audit_chain() && !c.is_event() && !c.is_token_policy());
        assert!(!AlertCondition::NodeOffline.is_audit_chain());
        let rules = default_safety_rules();
        let (_, spec) = rules
            .iter()
            .find(|(n, _)| *n == "default-audit-chain-broken")
            .unwrap();
        assert_eq!(
            (spec.condition.clone(), spec.severity),
            (c, Severity::Critical)
        );
    }

    /// 계획 151-2: 저장 실패 조건은 리더가 노드마다 평가하고 기능 `audit-hardening`이며, 기본 규칙은 critical이다.
    #[test]
    fn audit_write_failed_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "audit_write_failed" })).unwrap();
        assert_eq!(c, AlertCondition::AuditWriteFailed);
        assert_eq!(c.kind(), "audit_write_failed");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_audit_hardening() && !c.is_event() && !c.is_audit_chain());
        assert!(
            default_safety_rules()
                .iter()
                .any(|(n, s)| *n == "default-audit-write-failed"
                    && (s.condition.clone(), s.severity) == (c.clone(), Severity::Critical))
        );
    }

    /// 계획 189: FC 포트 조건은 리더가 노드마다 보고 기능 `fc-san`이다. 기본 규칙은 warning, 1분.
    #[test]
    fn fc_port_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "node_fc_port_down" })).unwrap();
        assert_eq!(c.kind(), "node_fc_port_down");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_fc() && !c.is_usb() && !c.is_event());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-node-fc-port-down")
            .unwrap();
        assert_eq!((spec.severity, spec.for_secs), (Severity::Warning, 60));
    }

    /// 계획 194: CephFS 조건은 리더가 풀마다 보고 기능 `ceph-fs`이며 노드 거르기를 받지 않는다.
    #[test]
    fn ceph_fs_conditions() {
        for (kind, name, severity, secs) in [
            (
                "ceph_fs_down",
                "default-ceph-fs-down",
                Severity::Critical,
                60,
            ),
            (
                "ceph_fs_no_standby",
                "default-ceph-fs-no-standby",
                Severity::Warning,
                300,
            ),
        ] {
            let c: AlertCondition = serde_json::from_value(json!({ "kind": kind })).unwrap();
            assert_eq!(c.kind(), kind);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), SubjectKind::Pool);
            assert!(c.is_ceph_fs() && c.forbids_nodes() && !c.is_fc() && !c.is_event());
            let (_, spec) = default_safety_rules()
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap();
            assert_eq!((spec.severity, spec.for_secs), (severity, secs));
        }
    }

    /// 계획 195: S3 조건은 리더가 보고 기능 `ceph-s3`다. 하나가 답하지 않는 것은 그 노드의 일이라 노드 거르기를 받는다.
    #[test]
    fn s3_conditions() {
        for (kind, name, subject, severity, secs) in [
            (
                "s3_down",
                "default-s3-down",
                SubjectKind::Cluster,
                Severity::Critical,
                60,
            ),
            (
                "s3_gateway_down",
                "default-s3-gateway-down",
                SubjectKind::Node,
                Severity::Warning,
                300,
            ),
        ] {
            let c: AlertCondition = serde_json::from_value(json!({ "kind": kind })).unwrap();
            assert_eq!(c.kind(), kind);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), subject);
            assert!(c.is_ceph_s3() && !c.is_ceph_fs() && !c.is_event());
            assert_eq!(c.forbids_nodes(), subject == SubjectKind::Cluster);
            let (_, spec) = default_safety_rules()
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap();
            assert_eq!((spec.severity, spec.for_secs), (severity, secs));
        }
    }

    /// 계획 195 2부: 버킷 조건은 리더가 보고 기능 `s3-buckets`다. 노드 거르기를 받지 않는다.
    #[test]
    fn bucket_conditions() {
        for (kind, name) in [
            ("bucket_nearly_full", "default-bucket-nearly-full"),
            ("bucket_key_expiring", "default-bucket-key-expiring"),
        ] {
            let c: AlertCondition = serde_json::from_value(json!({ "kind": kind })).unwrap();
            assert_eq!(c.kind(), kind);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), SubjectKind::S3Bucket);
            assert!(c.is_bucket() && !c.is_ceph_s3() && !c.is_event() && c.forbids_nodes());
            let (_, spec) = default_safety_rules()
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap();
            assert_eq!((spec.severity, spec.for_secs), (Severity::Warning, 0));
        }
    }

    /// 계획 194 2부: 공유 폴더 조건은 리더가 보고 기능 `shared-folders`다. 꽉 참은 노드 거르기를 받지 않는다.
    #[test]
    fn share_conditions() {
        for (kind, name, subject, severity) in [
            (
                "share_nearly_full",
                "default-share-nearly-full",
                SubjectKind::SharedFolder,
                Severity::Warning,
            ),
            (
                "share_failed",
                "default-share-failed",
                SubjectKind::Vm,
                Severity::Critical,
            ),
        ] {
            let c: AlertCondition = serde_json::from_value(json!({ "kind": kind })).unwrap();
            assert_eq!(c.kind(), kind);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), subject);
            assert!(c.is_share() && !c.is_ceph_fs() && !c.is_event());
            assert_eq!(c.forbids_nodes(), subject == SubjectKind::SharedFolder);
            let (_, spec) = default_safety_rules()
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap();
            assert_eq!((spec.severity, spec.for_secs), (severity, 0));
        }
    }

    /// 계획 188: 되읽기 지표는 기능 `memory-reclaim`이다.
    #[test]
    fn memory_refaults_need_the_reclaim_feature() {
        let c: AlertCondition = serde_json::from_value(
            json!({ "kind": "vm_metric", "metric": "mem_refault", "op": "gt", "value": 1 }),
        )
        .unwrap();
        assert!(c.is_memory_reclaim() && !c.is_event());
    }

    /// 계획 187: USB 조건은 리더가 VM마다 보고 기능 `usb-redirect`다. 기본 규칙은 warning, 5분.
    #[test]
    fn usb_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "usb_disconnected" })).unwrap();
        assert_eq!(c.kind(), "usb_disconnected");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Vm);
        assert!(c.is_usb() && !c.is_ft() && !c.is_event());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-usb-disconnected")
            .unwrap();
        assert_eq!((spec.severity, spec.for_secs), (Severity::Warning, 300));
    }

    /// 계획 177: 이중화 조건은 리더가 VM마다 평가하고, 노드로는 거르지 않는다.
    #[test]
    fn ft_conditions() {
        let cases = [
            (AlertCondition::FtUnprotected, "ft_unprotected", 300),
            (AlertCondition::FtFailover, "ft_failover", 0),
            (AlertCondition::FtSeedFailed, "ft_seed_failed", 0),
        ];
        for (c, kind, for_secs) in cases {
            let json = json!({ "kind": kind });
            assert_eq!(serde_json::from_value::<AlertCondition>(json).unwrap(), c);
            assert_eq!(c.kind(), kind);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), SubjectKind::Vm);
            assert!(c.is_ft() && !c.is_event());
            let defaults = default_safety_rules();
            let (_, r) = defaults.iter().find(|(_, s)| s.condition == c).unwrap();
            assert_eq!(r.for_secs, for_secs);
            let mut r = rule(c);
            r.vms = vec!["web".into()];
            assert_eq!(r.validate(), Ok(()));
            r.nodes = vec!["n1".into()];
            assert_eq!(r.validate(), Err(AlertRuleError::NodesFilter(kind)));
        }
        assert!(!AlertCondition::VmFailed.is_ft());
    }

    /// 계획 143-5b: 권고 조건은 리더가 노드마다 평가하고 기능 `security-advisories`이며, 기본 규칙이 있다.
    #[test]
    fn security_advisory_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "security_advisory" })).unwrap();
        assert_eq!(c, AlertCondition::SecurityAdvisory);
        assert_eq!(c.kind(), "security_advisory");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_security_advisory() && !c.is_event() && !c.is_audit_chain());
        assert!(!AlertCondition::NodeOffline.is_security_advisory());
        assert!(
            default_safety_rules()
                .iter()
                .any(|(n, s)| *n == "default-security-advisory" && s.condition == c)
        );
    }

    /// 계획 193: 영역의 자격 만료 조건은 리더가 평가하고 기능 `saml-scim`이며, 기본 규칙은 30일 앞의 warning이다.
    #[test]
    fn realm_credential_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "realm_credential_expiring" })).unwrap();
        assert_eq!(c, AlertCondition::RealmCredentialExpiring { days: 30 });
        assert_eq!(c.kind(), "realm_credential_expiring");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Realm);
        assert!(c.is_realm_credential() && !c.is_event() && !c.is_token_policy());
        let rules = default_safety_rules();
        let (_, rule) = rules
            .iter()
            .find(|(n, _)| *n == "default-realm-credential-expiring")
            .unwrap();
        assert_eq!((&rule.condition, rule.severity), (&c, Severity::Warning));
    }

    /// 계획 122: 원격 토큰·재사용 조건은 리더가 평가하고 기능 `api-token-policy`이며, 기본 규칙은 warning·critical이다.
    #[test]
    fn token_policy_conditions() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "remote_token_expiring" })).unwrap();
        assert_eq!(c, AlertCondition::RemoteTokenExpiring { days: 14 });
        assert_eq!(c.kind(), "remote_token_expiring");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Remote);
        assert!(c.is_token_policy() && !c.is_event() && !c.is_k8s());
        let r: AlertCondition =
            serde_json::from_value(json!({ "kind": "token_reuse_detected" })).unwrap();
        assert_eq!(r.subject_kind(), SubjectKind::ApiToken);
        assert!(r.is_token_policy());
        assert!(!AlertCondition::TokenExpiring { days: 30 }.is_token_policy());
        let rules = default_safety_rules();
        let sev = |n: &str| rules.iter().find(|(x, _)| *x == n).unwrap().1.severity;
        assert_eq!(sev("default-remote-token-expiring"), Severity::Warning);
        assert_eq!(sev("default-token-reuse-detected"), Severity::Critical);
    }

    /// 계획 181: 끊긴 경로 조건은 리더가 풀마다 보고, 기능 `san-connect`다.
    #[test]
    fn pool_path_down_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "pool_path_down" })).unwrap();
        assert_eq!(c.kind(), "pool_path_down");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Pool);
        assert!(c.is_san_connect() && !c.is_lvm_shared_identity() && !c.is_event());
        assert!(!AlertCondition::PoolLockHostConflict.is_san_connect());
    }

    /// 계획 91-4: host_id 겹침 조건은 리더가 풀마다 보고, 노드 거르기를 받지 않으며, 기능 `lvm-shared-identity`다.
    #[test]
    fn pool_lock_host_conflict_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "pool_lock_host_conflict" })).unwrap();
        assert_eq!(c, AlertCondition::PoolLockHostConflict);
        assert_eq!(c.kind(), "pool_lock_host_conflict");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Pool);
        assert!(c.is_lvm_shared_identity() && !c.is_event() && !c.is_hardware());
        assert!(!AlertCondition::NodeOffline.is_lvm_shared_identity());
        let spec = AlertRuleSpec {
            enabled: true,
            condition: c,
            for_secs: 0,
            severity: Severity::Warning,
            targets: Vec::new(),
            repeat_secs: DEFAULT_REPEAT_SECS,
            send_resolved: true,
            nodes: vec!["n1".into()],
            vms: Vec::new(),
        };
        assert!(spec.validate().is_err());
    }

    /// 계획 93-6: 깨우기 실패 조건은 리더가 노드마다 보고, 기능 `dpm`이며, 기본 규칙은 critical이다.
    #[test]
    fn node_wake_failed_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "node_wake_failed" })).unwrap();
        assert_eq!(c, AlertCondition::NodeWakeFailed);
        assert_eq!(c.kind(), "node_wake_failed");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_dpm() && !c.is_event() && !c.is_hardware());
        assert!(!AlertCondition::NodeOffline.is_dpm());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-node-wake-failed")
            .unwrap();
        assert_eq!(spec.severity, Severity::Critical);
        assert_eq!(spec.for_secs, 0);
    }

    /// 계획 103-4: 키 공급자 조건은 리더가 노드마다 보고, 기능 `disk-encryption`이며, 기본 규칙은 critical·1분이다.
    #[test]
    fn key_provider_unreachable_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "key_provider_unreachable" })).unwrap();
        assert_eq!(c, AlertCondition::KeyProviderUnreachable);
        assert_eq!(c.kind(), "key_provider_unreachable");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_disk_encryption() && !c.is_event() && !c.is_hardware());
        assert!(!AlertCondition::NodeOffline.is_disk_encryption());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-key-provider-unreachable")
            .unwrap();
        assert_eq!(spec.severity, Severity::Critical);
        assert_eq!(spec.for_secs, 60);
    }

    /// 계획 107: 내장 DHCP 조건은 리더가 노드마다 보고, 기능 `kernel-ipam`이며, 기본 규칙은 warning·5분이다.
    #[test]
    fn dhcp_failing_condition() {
        let c: AlertCondition = serde_json::from_value(json!({ "kind": "dhcp_failing" })).unwrap();
        assert_eq!(c, AlertCondition::DhcpFailing);
        assert_eq!(c.kind(), "dhcp_failing");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_kernel_dhcp() && !c.is_event() && !c.is_lockdown());
        assert!(!AlertCondition::NodeOffline.is_kernel_dhcp());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-dhcp-failing")
            .unwrap();
        assert_eq!(spec.severity, Severity::Warning);
        assert_eq!(spec.for_secs, 300);
    }

    /// 계획 104: 잠금 조건은 리더가 노드마다 보고, 기능 `lockdown`이며, 기본 규칙은 warning·곧바로다.
    #[test]
    fn node_lockdown_overridden_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "node_lockdown_overridden" })).unwrap();
        assert_eq!(c, AlertCondition::NodeLockdownOverridden);
        assert_eq!(c.kind(), "node_lockdown_overridden");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_lockdown() && !c.is_event() && !c.is_disk_encryption());
        assert!(!AlertCondition::NodeOffline.is_lockdown());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-node-lockdown-overridden")
            .unwrap();
        assert_eq!(spec.severity, Severity::Warning);
        assert_eq!(spec.for_secs, 0);
    }

    /// 계획 117: 불안정 노드 조건은 리더가 노드마다 보고 기능 `ha-flap`이며, 기본 규칙은 warning·곧바로다.
    #[test]
    fn node_unstable_condition() {
        let c = AlertCondition::NodeUnstable;
        let json = json!({ "kind": "node_unstable" });
        assert_eq!(serde_json::to_value(&c).unwrap(), json);
        assert_eq!(serde_json::from_value::<AlertCondition>(json).unwrap(), c);
        assert!(c.is_ha_flap() && !c.is_event() && !c.is_host_trust());
        assert!(!AlertCondition::NodeOffline.is_ha_flap());
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(name, _)| *name == "default-node-unstable")
            .unwrap();
        assert_eq!(spec.condition, c);
        assert_eq!((spec.severity, spec.for_secs), (Severity::Warning, 0));
    }

    /// 계획 108: 복구 시험 실패 조건은 리더가 평가하고(이벤트가 아님 — 시험을 지우면 풀림), 대상은 복구 시험이며 노드·VM
    /// 거르기를 받지 않는다. 기본 규칙은 없다.
    #[test]
    fn recovery_check_failed_condition() {
        let c = AlertCondition::RecoveryCheckFailed;
        let json = json!({ "kind": "recovery_check_failed" });
        assert_eq!(serde_json::to_value(&c).unwrap(), json);
        assert_eq!(serde_json::from_value::<AlertCondition>(json).unwrap(), c);
        assert_eq!(c.kind(), "recovery_check_failed");
        assert!(c.is_recovery_check() && !c.is_event() && !c.is_dr() && !c.is_backup_suspicion());
        assert!(!AlertCondition::BackupSuspicious.is_recovery_check());
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::RecoveryCheck);
        assert_eq!(SubjectKind::RecoveryCheck.as_str(), "recovery_check");
        assert_eq!(
            serde_json::to_value(SubjectKind::RecoveryCheck).unwrap(),
            "recovery_check"
        );
        let mut r = rule(c.clone());
        assert_eq!(r.validate(), Ok(()));
        r.nodes = vec!["n1".into()];
        assert_eq!(
            r.validate(),
            Err(AlertRuleError::NodesFilter("recovery_check_failed"))
        );
        r.nodes.clear();
        r.vms = vec!["web".into()];
        assert_eq!(
            r.validate(),
            Err(AlertRuleError::VmsFilter("recovery_check_failed"))
        );
        assert!(
            default_safety_rules()
                .iter()
                .all(|(_, s)| !s.condition.is_recovery_check())
        );
    }

    /// 계획 202: 복구 증명 조건 둘은 리더가 일정마다 평가하고, 일정이 있으면 바로 쓸모가 있으므로 기본 규칙이 있다.
    #[test]
    fn recovery_proof_conditions() {
        for (c, kind) in [
            (AlertCondition::RecoveryProofFailed, "recovery_proof_failed"),
            (
                AlertCondition::RecoveryProofOverdue,
                "recovery_proof_overdue",
            ),
        ] {
            assert_eq!(serde_json::to_value(&c).unwrap(), json!({ "kind": kind }));
            assert_eq!(c.kind(), kind);
            assert!(c.is_recovery_proof() && !c.is_event());
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), SubjectKind::RecoveryProof);
            let rules = default_safety_rules();
            let rule = rules.iter().find(|(_, r)| r.condition == c);
            assert_eq!(rule.unwrap().1.severity, Severity::Warning);
        }
        assert_eq!(SubjectKind::RecoveryProof.as_str(), "recovery_proof");
    }

    /// 계획 203: 랜섬웨어 조건은 리더가 열린 사건이 있는 VM마다 평가하고, 기본 규칙이 critical이다.
    #[test]
    fn ransomware_condition() {
        let c = AlertCondition::RansomwareSuspected;
        let kind = "ransomware_suspected";
        assert_eq!(serde_json::to_value(&c).unwrap(), json!({ "kind": kind }));
        assert_eq!(c.kind(), kind);
        assert!(c.is_ransomware() && !c.is_event());
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Vm);
        assert!(c.about_vms() && c.forbids_nodes());
        let rules = default_safety_rules();
        let rule = rules.iter().find(|(_, r)| r.condition == c);
        assert_eq!(rule.unwrap().1.severity, Severity::Critical);
    }

    /// 계획 205: 신뢰 요구를 어긴 VM은 리더가 VM마다 평가하고, 기본 규칙은 critical이다.
    #[test]
    fn trust_placement_condition() {
        let c = AlertCondition::VmTrustViolated;
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            json!({ "kind": "vm_trust_violated" })
        );
        assert!(c.is_trust_placement() && !c.is_event());
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Vm);
        assert!(!c.about_vms() && c.forbids_nodes());
        let rules = default_safety_rules();
        let rule = rules.iter().find(|(_, r)| r.condition == c);
        assert_eq!(rule.unwrap().0, "default-vm-trust-violated");
        assert_eq!(rule.unwrap().1.severity, Severity::Critical);
    }

    /// 계획 204: 승인을 기다리는 조치 제안은 리더가 제안마다 평가하고, 조사 자신은 이 경보를 보지 않는다.
    #[test]
    fn remediation_condition() {
        let c = AlertCondition::RemediationWaiting;
        assert_eq!(c.kind(), crate::remediation::WAITING_CONDITION);
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            json!({ "kind": c.kind() })
        );
        assert!(c.is_remediation() && !c.is_event());
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Remediation);
        assert!(!c.about_vms() && c.forbids_nodes());
        let rules = default_safety_rules();
        let rule = rules.iter().find(|(_, r)| r.condition == c);
        assert_eq!(rule.unwrap().1.severity, Severity::Warning);
    }

    /// 계획 105: 호스트 신뢰 조건 둘은 리더가 노드마다 보고 기능 `host-trust`다. 기본 규칙은 untrusted가 critical,
    /// unapproved가 warning이고 곧바로다.
    #[test]
    fn host_trust_conditions() {
        for (kind, c) in [
            ("node_untrusted", AlertCondition::NodeUntrusted),
            ("node_trust_unapproved", AlertCondition::NodeTrustUnapproved),
        ] {
            let parsed: AlertCondition = serde_json::from_value(json!({ "kind": kind })).unwrap();
            assert_eq!(parsed, c);
            assert_eq!(c.kind(), kind);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), SubjectKind::Node);
            assert!(c.is_host_trust() && !c.is_lockdown() && !c.is_event());
        }
        assert!(!AlertCondition::NodeLockdownOverridden.is_host_trust());
        for (name, severity) in [
            ("default-node-untrusted", Severity::Critical),
            ("default-node-trust-unapproved", Severity::Warning),
        ] {
            let (_, spec) = default_safety_rules()
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap();
            assert_eq!(spec.severity, severity);
            assert_eq!(spec.for_secs, 0);
            assert!(spec.condition.is_host_trust());
        }
    }

    /// 계획 171: 서명을 기다리는 인증서 조건은 리더가 노드마다 보고 기능 `ca-lock`이다. 기본 규칙은 warning, 5분.
    #[test]
    fn ca_request_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "ca_request_waiting" })).unwrap();
        assert_eq!(c.kind(), "ca_request_waiting");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_ca_lock() && !c.is_exec_watch() && !c.is_event());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-ca-request-waiting")
            .unwrap();
        assert_eq!((spec.severity, spec.for_secs), (Severity::Warning, 300));
    }

    /// 계획 172: 비밀을 풀지 못하는 노드 조건은 리더가 노드마다 보고 기능 `sealed-secrets`다. 기본 규칙은 critical, 1분.
    #[test]
    fn node_secrets_locked_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "node_secrets_locked" })).unwrap();
        assert_eq!(c.kind(), "node_secrets_locked");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_sealed_secrets() && !c.is_disk_encryption() && !c.is_event());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-node-secrets-locked")
            .unwrap();
        assert_eq!((spec.severity, spec.for_secs), (Severity::Critical, 60));
    }

    /// 계획 182: 노드 간 암호화 조건은 리더가 노드마다 보고 기능 `wire-encryption`이다. 기본 규칙은 critical, 3분.
    #[test]
    fn wire_encryption_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "wire_encryption_failed" })).unwrap();
        assert_eq!(c.kind(), "wire_encryption_failed");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_wire_encryption() && !c.is_sdn() && !c.is_event());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-wire-encryption-failed")
            .unwrap();
        assert_eq!((spec.severity, spec.for_secs), (Severity::Critical, 180));
    }

    /// 계획 183: 포트 미러링 조건은 리더가 노드마다 보고 기능 `port-mirror`다. 기본 규칙은 warning, 5분.
    #[test]
    fn port_mirror_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "port_mirror_failed" })).unwrap();
        assert_eq!(c.kind(), "port_mirror_failed");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_port_mirror() && !c.is_sdn() && !c.is_event());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-port-mirror-failed")
            .unwrap();
        assert_eq!((spec.severity, spec.for_secs), (Severity::Warning, 300));
    }

    /// 계획 184: BGP 조건은 리더가 노드마다 보고 기능 `router-bgp`다. 기본 규칙은 critical, 1분.
    #[test]
    fn router_bgp_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "router_bgp_down" })).unwrap();
        assert_eq!(c.kind(), "router_bgp_down");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_router_bgp() && !c.is_sdn() && !c.is_event());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-router-bgp-down")
            .unwrap();
        assert_eq!((spec.severity, spec.for_secs), (Severity::Critical, 60));
    }

    /// 계획 185: EVPN 조건은 리더가 노드마다 보고 기능 `evpn-zone`이다. 기본 규칙은 critical, 1분.
    #[test]
    fn evpn_condition() {
        let c: AlertCondition = serde_json::from_value(json!({ "kind": "evpn_down" })).unwrap();
        assert_eq!(c.kind(), "evpn_down");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_evpn() && !c.is_router_bgp() && !c.is_event());
    }

    /// 계획 199: 보안 공지 조건은 리더가 노드마다 보고 기능 `os-patching`이다.
    #[test]
    fn os_security_updates_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "os_security_updates" })).unwrap();
        assert_eq!(c.kind(), "os_security_updates");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_os_patching() && !c.is_exec_watch() && !c.is_event());
    }

    /// 계획 170: 모르는 실행 파일 조건은 리더가 노드마다 보고 기능 `exec-watch`다. 기본 규칙은 warning, 5분.
    #[test]
    fn exec_watch_condition() {
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "node_unknown_executable" })).unwrap();
        assert_eq!(c, AlertCondition::NodeUnknownExecutable);
        assert_eq!(c.kind(), "node_unknown_executable");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_exec_watch() && !c.is_host_trust() && !c.is_event());
        let (_, spec) = default_safety_rules()
            .into_iter()
            .find(|(n, _)| *n == "default-node-unknown-executable")
            .unwrap();
        assert_eq!((spec.severity, spec.for_secs), (Severity::Warning, 300));
        let c: AlertCondition =
            serde_json::from_value(json!({ "kind": "node_exec_log_tampered" })).unwrap();
        assert_eq!(c.kind(), "node_exec_log_tampered");
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Node);
        assert!(c.is_exec_watch());
    }

    /// 계획 94-6: GPU 조건 다섯은 기능 `gpu`이고, Xid·ECC·온도는 노드가 GPU 표본으로, 사라짐·풀 다 참은 리더가 본다. 트리에
    /// 넣지 못하고, 기본 규칙 다섯이 목록 끝에 있다.
    #[test]
    fn gpu_conditions() {
        use crate::metrics::{GpuSample, XidCount};
        let parse = |v| serde_json::from_value::<AlertCondition>(v).unwrap();
        let xid = parse(json!({ "kind": "gpu_xid" }));
        assert_eq!(
            xid,
            AlertCondition::GpuXid {
                critical_set: vec![]
            }
        );
        assert_eq!(
            serde_json::to_value(&xid).unwrap(),
            json!({ "kind": "gpu_xid" })
        );
        let custom = parse(json!({ "kind": "gpu_xid", "critical_set": [13] }));
        let temp = parse(json!({ "kind": "gpu_temperature" }));
        let ecc = parse(json!({ "kind": "gpu_ecc_uncorrectable" }));
        let missing = parse(json!({ "kind": "gpu_missing" }));
        let exhausted = parse(json!({ "kind": "gpu_pool_exhausted" }));
        for c in [&xid, &temp, &ecc, &missing, &exhausted] {
            assert!(c.is_gpu() && !c.is_event() && !c.is_hardware(), "{c:?}");
        }
        assert!(!AlertCondition::NodeOffline.is_gpu());
        assert_eq!(xid.evaluator(), Evaluator::Node);
        assert_eq!(temp.evaluator(), Evaluator::Node);
        assert_eq!(missing.evaluator(), Evaluator::Leader);
        assert_eq!(missing.subject_kind(), SubjectKind::Node);
        assert_eq!(exhausted.evaluator(), Evaluator::Leader);
        assert_eq!(exhausted.subject_kind(), SubjectKind::GpuPool);

        let now = 10_000_000;
        let mut g = GpuSample {
            address: "0000:41:00.0".into(),
            temp_c: Some(80.0),
            ecc_uncorrected: Some(0),
            xids: vec![
                XidCount {
                    xid: 13,
                    count: 2,
                    last_t: now - 1000,
                },
                XidCount {
                    xid: 79,
                    count: 1,
                    last_t: now - GPU_XID_WINDOW_MS - 1,
                },
            ],
            ..Default::default()
        };
        // 79는 1시간이 지났고 13은 기본 표에 없다.
        assert_eq!(
            xid.observe_gpu(&g, now),
            Some(Observation::new(false, None))
        );
        assert_eq!(
            custom.observe_gpu(&g, now),
            Some(Observation::new(true, Some(13.0)))
        );
        g.xids[1].last_t = now - 5;
        assert_eq!(
            xid.observe_gpu(&g, now),
            Some(Observation::new(true, Some(79.0)))
        );
        assert_eq!(
            ecc.observe_gpu(&g, now),
            Some(Observation::new(false, Some(0.0)))
        );
        g.ecc_uncorrected = Some(3);
        assert!(ecc.observe_gpu(&g, now).unwrap().holds);
        // 문턱: 최대 동작 온도 − 5, 없으면 85
        assert!(!temp.observe_gpu(&g, now).unwrap().holds);
        g.max_temp_c = Some(83.0);
        assert!(temp.observe_gpu(&g, now).unwrap().holds);
        let fixed = AlertCondition::GpuTemperature {
            celsius: Some(90.0),
        };
        assert!(!fixed.observe_gpu(&g, now).unwrap().holds);
        g.temp_c = None;
        assert_eq!(temp.observe_gpu(&g, now), None);
        assert_eq!(missing.observe_gpu(&g, now), None);

        let spec = |condition| AlertRuleSpec {
            enabled: true,
            condition,
            for_secs: 0,
            severity: Severity::Warning,
            targets: Vec::new(),
            repeat_secs: DEFAULT_REPEAT_SECS,
            send_resolved: true,
            nodes: Vec::new(),
            vms: Vec::new(),
        };
        assert!(
            spec(AlertCondition::GpuTemperature {
                celsius: Some(500.0)
            })
            .validate()
            .is_err()
        );
        let tree = parse(json!({ "kind": "any", "of": [
            { "kind": "node_offline" }, { "kind": "gpu_missing" }] }));
        let err = spec(tree).validate().unwrap_err().to_string();
        assert!(err.contains("gpu_missing is a GPU check"), "{err}");

        let rules = default_safety_rules();
        let names: Vec<_> = rules
            .iter()
            .filter(|(_, s)| s.condition.is_gpu())
            .map(|(n, _)| *n)
            .collect();
        assert_eq!(
            names,
            [
                "default-gpu-xid",
                "default-gpu-ecc-uncorrectable",
                "default-gpu-temperature",
                "default-gpu-missing",
                "default-gpu-pool-exhausted"
            ]
        );
        let sev = |n: &str| rules.iter().find(|(x, _)| *x == n).unwrap().1.clone();
        assert_eq!(sev("default-gpu-xid").severity, Severity::Critical);
        assert_eq!(sev("default-gpu-temperature").for_secs, 300);
        assert_eq!(
            sev("default-gpu-pool-exhausted").severity,
            Severity::Warning
        );
    }

    /// 기본 안전 규칙(계획 79): 이름은 `default-<조건>`(지표 규칙 빼고), 대상 없음, 모두 검증을 지나고 이름이 겹치지 않는다.
    #[test]
    fn default_safety_rules_are_named_after_their_conditions() {
        let rules = default_safety_rules();
        let mut names = BTreeSet::new();
        for (name, spec) in &rules {
            spec.validate().unwrap();
            assert!(spec.targets.is_empty());
            // 지표 규칙(계획 188)은 조건이 아니라 재는 것이 이름이다.
            if !matches!(spec.condition.kind(), "vm_metric" | "node_metric") {
                assert_eq!(
                    *name,
                    format!("default-{}", spec.condition.kind().replace('_', "-"))
                );
            }
            assert!(names.insert(*name));
        }
        assert_eq!(rules.len(), 71);
        assert_eq!(
            rules
                .iter()
                .filter(|(_, s)| s.condition.is_hardware())
                .count(),
            4
        );
        assert!(rules.iter().all(|(n, s)| s.condition.is_hardware()
            || s.condition.is_overcommit()
            || s.condition.is_sdn_auto()
            || s.condition.is_lvm_shared_identity()
            || s.condition.is_san_connect()
            || s.condition.is_dpm()
            || s.condition.is_gpu()
            || s.condition.is_disk_encryption()
            || s.condition.is_lockdown()
            || s.condition.is_host_trust()
            || s.condition.is_exec_watch()
            || s.condition.is_ca_lock()
            || s.condition.is_sealed_secrets()
            || s.condition.is_wire_encryption()
            || s.condition.is_port_mirror()
            || s.condition.is_router_bgp()
            || s.condition.is_evpn()
            || s.condition.is_kernel_dhcp()
            || s.condition.is_ha_flap()
            || s.condition.is_token_policy()
            || s.condition.is_realm_credential()
            || s.condition.is_audit_chain()
            || s.condition.is_security_advisory()
            || s.condition.is_audit_hardening()
            || s.condition.is_ft()
            || s.condition.is_usb()
            || s.condition.is_fc()
            || s.condition.is_ceph_fs()
            || s.condition.is_ceph_s3()
            || s.condition.is_share()
            || s.condition.is_bucket()
            || s.condition.is_dr_replication()
            || s.condition.is_recovery_proof()
            || s.condition.is_ransomware()
            || s.condition.is_remediation()
            || s.condition.is_trust_placement()
            || s.condition.is_memory_reclaim()
            || *n == "default-node-memory-low"
            || PLAN79_DEFAULT_RULES.contains(n)
            || (s.condition.is_capacity() && PLAN81_DEFAULT_RULES.contains(n))));
        let sev = |n: &str| rules.iter().find(|(x, _)| *x == n).unwrap().1.severity;
        assert_eq!(sev("default-hw-memory-errors"), Severity::Critical);
        assert_eq!(sev("default-hw-disk-failing"), Severity::Warning);
        assert_eq!(sev("default-dr-source-returned"), Severity::Critical);
        assert_eq!(sev("default-backup-suspicious"), Severity::Critical);
        assert_eq!(sev("default-node-joined"), Severity::Warning);
        let joined = &rules
            .iter()
            .find(|(n, _)| *n == "default-node-joined")
            .unwrap()
            .1;
        assert_eq!(joined.condition.evaluator(), Evaluator::Leader);
        assert_eq!(joined.condition.subject_kind(), SubjectKind::Node);
        assert!(!joined.condition.is_event() && joined.condition.is_alert_safety());
        assert!(!joined.send_resolved && joined.repeat_secs == 0);
        assert_eq!(
            serde_json::to_value(&joined.condition).unwrap(),
            json!({"kind": "node_joined"})
        );
    }

    /// DR 묶음(계획 76): 세 조건, 이름·심각도(운영 쪽이 돌아옴만 critical), 모두 검증을 지난다.
    #[test]
    fn dr_default_rules_are_the_dr_conditions() {
        let rules = dr_default_rules(&["ops".into()]);
        let got: Vec<_> = rules
            .iter()
            .map(|(name, spec)| {
                spec.validate().unwrap();
                assert!(spec.condition.is_dr());
                assert_eq!(spec.condition.plans(), Some(&[][..]));
                assert_eq!(*name, spec.condition.kind().replace('_', "-"));
                (*name, spec.severity, spec.for_secs)
            })
            .collect();
        assert_eq!(
            got,
            [
                ("dr-rpo-exceeded", Severity::Warning, 0),
                ("dr-run-failed", Severity::Warning, 0),
                ("dr-source-returned", Severity::Critical, 0)
            ]
        );
    }

    fn rule(condition: AlertCondition) -> AlertRuleSpec {
        AlertRuleSpec {
            enabled: true,
            condition,
            for_secs: 0,
            severity: Severity::Warning,
            targets: vec!["ops-mail".into()],
            repeat_secs: DEFAULT_REPEAT_SECS,
            send_resolved: true,
            nodes: vec![],
            vms: vec![],
        }
    }

    /// 링크 묶음(계획 75): 두 조건, 이름·심각도·지속 시간, 모두 검증을 지난다.
    #[test]
    fn link_default_rules_are_the_two_link_conditions() {
        let rules = link_default_rules(&["ops".into()]);
        let got: Vec<_> = rules
            .iter()
            .map(|(name, spec)| {
                spec.validate().unwrap();
                assert!(spec.condition.is_link() && !spec.condition.is_sdn());
                assert_eq!(*name, spec.condition.kind().replace('_', "-"));
                (*name, spec.severity, spec.for_secs)
            })
            .collect();
        assert_eq!(
            got,
            [
                ("node-link-down", Severity::Critical, 30),
                ("bond-degraded", Severity::Warning, 60)
            ]
        );
        assert_eq!(
            rules[0].1.condition,
            AlertCondition::NodeLinkDown {
                ports: None,
                role: LinkRole::Uplink,
                speed_drop: false,
            }
        );
    }

    fn cpu_rule() -> AlertRuleSpec {
        rule(AlertCondition::NodeMetric {
            metric: NodeAlertMetric::Cpu,
            op: AlertOp::Gt,
            value: 90.0,
        })
    }

    #[test]
    fn kinds_are_named() {
        assert_eq!(AlertRuleSpec::KIND, Kind::AlertRule);
        assert_eq!(Kind::AlertRule.as_str(), "alert-rule");
        assert_eq!(serde_json::to_value(Kind::AlertRule).unwrap(), "alert-rule");
        assert_eq!(NotificationTargetSpec::KIND, Kind::NotificationTarget);
        assert_eq!(Kind::NotificationTarget.as_str(), "notification-target");
        assert_eq!(
            serde_json::to_value(Kind::NotificationTarget).unwrap(),
            "notification-target"
        );
    }

    /// 기본값은 쓰지 않는다.
    #[test]
    fn rule_json_is_minimal_and_round_trips() {
        let r = cpu_rule();
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(
            v,
            json!({
                "condition": {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90.0},
                "severity": "warning",
                "targets": ["ops-mail"]
            })
        );
        assert_eq!(serde_json::from_value::<AlertRuleSpec>(v).unwrap(), r);
        let full = AlertRuleSpec {
            enabled: false,
            for_secs: 300,
            repeat_secs: 0,
            send_resolved: false,
            nodes: vec!["n1".into()],
            vms: vec![],
            ..cpu_rule()
        };
        let v = serde_json::to_value(&full).unwrap();
        assert_eq!(v["enabled"], false);
        assert_eq!(v["for_secs"], 300);
        assert_eq!(v["repeat_secs"], 0);
        assert_eq!(v["send_resolved"], false);
        assert_eq!(v["nodes"], json!(["n1"]));
        assert_eq!(serde_json::from_value::<AlertRuleSpec>(v).unwrap(), full);
    }

    #[test]
    fn rule_rejects_unknown_fields() {
        let bad = json!({
            "condition": {"kind": "vm_failed"},
            "severity": "critical",
            "targets": ["a"],
            "extra": 1
        });
        assert!(serde_json::from_value::<AlertRuleSpec>(bad).is_err());
        let bad = json!({
            "condition": {"kind": "pool_usage", "percent": 1.0, "x": 1},
            "severity": "critical",
            "targets": ["a"]
        });
        assert!(serde_json::from_value::<AlertRuleSpec>(bad).is_err());
        let bad = json!({"condition": {"kind": "nope"}, "severity": "info", "targets": ["a"]});
        assert!(serde_json::from_value::<AlertRuleSpec>(bad).is_err());
    }

    /// 계획 89 `flow_denied`: 기본(막힘·1개·300초), 범위, VM 조건(VM 노드가 평가·`vms` 거르기), 기능 `flow-observe`, 트리에 넣지 않음.
    #[test]
    fn flow_denied_condition() {
        let c: AlertCondition = serde_json::from_value(json!({"kind": "flow_denied"})).unwrap();
        assert_eq!(
            c,
            AlertCondition::FlowDenied {
                verdict: FlowDeniedVerdict::Deny,
                min: 1,
                within_secs: 300
            }
        );
        assert_eq!(
            serde_json::to_value(AlertCondition::FlowDenied {
                verdict: FlowDeniedVerdict::WouldDeny,
                min: 5,
                within_secs: 60
            })
            .unwrap(),
            json!({"kind": "flow_denied", "verdict": "would_deny", "min": 5, "within_secs": 60})
        );
        assert_eq!(c.kind(), "flow_denied");
        assert!(c.is_flow() && !c.is_event() && !c.is_k8s());
        assert_eq!(c.evaluator(), Evaluator::Node);
        assert_eq!(c.subject_kind(), SubjectKind::Vm);
        assert_eq!(
            FlowDeniedVerdict::WouldDeny.verdict(),
            crate::flow::Verdict::WouldDeny
        );
        let with_vms = |condition: AlertCondition| AlertRuleSpec {
            vms: vec!["web".into()],
            ..rule(condition)
        };
        assert_eq!(with_vms(c.clone()).validate(), Ok(()));
        for (min, within_secs, field) in [
            (0, 300, "min"),
            (1, 59, "within_secs"),
            (1, 3601, "within_secs"),
        ] {
            let err = with_vms(AlertCondition::FlowDenied {
                verdict: FlowDeniedVerdict::Deny,
                min,
                within_secs,
            })
            .validate()
            .unwrap_err();
            assert!(err.to_string().contains(field), "{err}");
        }
        let tree = AlertCondition::Any {
            of: vec![Term::new(c), Term::new(AlertCondition::VmFailed)],
        };
        let err = with_vms(tree).validate().unwrap_err();
        assert!(err.to_string().contains("flow collector"), "{err}");
    }

    #[test]
    fn conditions_serialize_by_kind() {
        let cases = [
            (
                AlertCondition::VmMetric {
                    metric: VmAlertMetric::DiskReadIops,
                    op: AlertOp::Lt,
                    value: 1.5,
                },
                json!({"kind": "vm_metric", "metric": "disk_read_iops", "op": "lt", "value": 1.5}),
            ),
            (
                AlertCondition::PoolUsage { percent: 85.0 },
                json!({"kind": "pool_usage", "percent": 85.0}),
            ),
            (AlertCondition::NodeOffline, json!({"kind": "node_offline"})),
            (AlertCondition::VmFailed, json!({"kind": "vm_failed"})),
            (
                AlertCondition::TaskFailed { ops: vec![] },
                json!({"kind": "task_failed"}),
            ),
            (
                AlertCondition::TaskFailed {
                    ops: vec!["vm-start".into()],
                },
                json!({"kind": "task_failed", "ops": ["vm-start"]}),
            ),
            (AlertCondition::HaRecovery, json!({"kind": "ha_recovery"})),
            (
                AlertCondition::BackupJobFailed,
                json!({"kind": "backup_job_failed"}),
            ),
        ];
        for (c, want) in cases {
            assert_eq!(serde_json::to_value(&c).unwrap(), want);
            assert_eq!(want["kind"], c.kind());
            assert_eq!(serde_json::from_value::<AlertCondition>(want).unwrap(), c);
        }
    }

    /// 계획 67: SDN 조건 여덟은 리더가 평가하고, 대상 종류와 노드 거르기가 맞고, 옛 규칙 JSON은 그대로다.
    #[test]
    fn sdn_conditions() {
        let all = [
            (
                AlertCondition::SdnQuorumLost,
                "sdn_quorum_lost",
                SubjectKind::Sdn,
            ),
            (
                AlertCondition::SdnCentralDown,
                "sdn_central_down",
                SubjectKind::Node,
            ),
            (
                AlertCondition::SdnChassisDown,
                "sdn_chassis_down",
                SubjectKind::Node,
            ),
            (
                AlertCondition::SdnGatewayUnavailable,
                "sdn_gateway_unavailable",
                SubjectKind::Router,
            ),
            (
                AlertCondition::SdnGatewayFailover,
                "sdn_gateway_failover",
                SubjectKind::Router,
            ),
            (
                AlertCondition::SdnSyncFailed,
                "sdn_sync_failed",
                SubjectKind::Sdn,
            ),
            (
                AlertCondition::SdnPhysnetNotReady,
                "sdn_physnet_not_ready",
                SubjectKind::Node,
            ),
            (
                AlertCondition::SdnLbMemberDown,
                "sdn_lb_member_down",
                SubjectKind::LoadBalancer,
            ),
            (
                AlertCondition::SdnLbNoMembers,
                "sdn_lb_no_members",
                SubjectKind::LoadBalancer,
            ),
            (
                AlertCondition::SdnLbAutoscaleMax,
                "sdn_lb_autoscale_max",
                SubjectKind::LoadBalancer,
            ),
            (
                AlertCondition::SdnAutoFailed,
                "sdn_auto_failed",
                SubjectKind::Node,
            ),
        ];
        for percent in [0, 101] {
            let c = AlertCondition::SdnLbServerErrors { percent };
            assert!(c.validate_leaf().is_err(), "{percent}");
        }
        for (c, kind, subject) in all {
            let json = json!({ "kind": kind });
            assert_eq!(serde_json::to_value(&c).unwrap(), json);
            assert_eq!(serde_json::from_value::<AlertCondition>(json).unwrap(), c);
            assert_eq!(c.kind(), kind);
            assert!(c.is_sdn());
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), subject);
            assert_eq!(c.is_event(), c == AlertCondition::SdnGatewayFailover);
            let mut r = rule(c.clone());
            assert_eq!(r.validate(), Ok(()));
            r.nodes = vec!["n1".into()];
            if subject == SubjectKind::Node {
                assert_eq!(r.validate(), Ok(()));
            } else {
                assert_eq!(r.validate(), Err(AlertRuleError::NodesFilter(kind)));
            }
            r.nodes.clear();
            r.vms = vec!["web".into()];
            assert_eq!(r.validate(), Err(AlertRuleError::VmsFilter(kind)));
        }
        assert!(!AlertCondition::NodeOffline.is_sdn());
        assert!(!cpu_rule().condition.is_sdn());
        for (k, s) in [
            (SubjectKind::Sdn, "sdn"),
            (SubjectKind::Router, "router"),
            (SubjectKind::LoadBalancer, "load_balancer"),
        ] {
            assert_eq!(k.as_str(), s);
            assert_eq!(serde_json::to_value(k).unwrap(), s);
            assert_eq!(serde_json::from_value::<SubjectKind>(json!(s)).unwrap(), k);
        }
        // 옛 규칙 JSON은 바이트까지 같다.
        let old = r#"{"condition":{"kind":"node_offline"},"for_secs":60,"severity":"critical","targets":["ops"],"nodes":["n1"]}"#;
        let r: AlertRuleSpec = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&r).unwrap(), old);
    }

    /// 계획 68: 백업 조건 둘은 리더가 평가하고(이벤트가 아님), 대상은 백업·저장소이며 노드·VM 거르기를 받지 않는다.
    #[test]
    fn backup_store_conditions() {
        for (c, kind, subject) in [
            (
                AlertCondition::BackupVerifyFailed,
                "backup_verify_failed",
                SubjectKind::Backup,
            ),
            (
                AlertCondition::BackupStoreUnavailable,
                "backup_store_unavailable",
                SubjectKind::BackupStore,
            ),
        ] {
            let json = json!({ "kind": kind });
            assert_eq!(serde_json::to_value(&c).unwrap(), json);
            assert_eq!(serde_json::from_value::<AlertCondition>(json).unwrap(), c);
            assert_eq!(c.kind(), kind);
            assert!(c.is_backup_store());
            assert!(!c.is_sdn());
            assert!(!c.is_event());
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), subject);
            let mut r = rule(c.clone());
            r.for_secs = 600;
            assert_eq!(r.validate(), Ok(()));
            r.nodes = vec!["n1".into()];
            assert_eq!(r.validate(), Err(AlertRuleError::NodesFilter(kind)));
            r.nodes.clear();
            r.vms = vec!["web".into()];
            assert_eq!(r.validate(), Err(AlertRuleError::VmsFilter(kind)));
        }
        assert!(!AlertCondition::BackupJobFailed.is_backup_store());
        assert!(!AlertCondition::BackupVerifyFailed.is_backup_suspicion());
        for (k, s) in [
            (SubjectKind::Backup, "backup"),
            (SubjectKind::BackupStore, "backup_store"),
        ] {
            assert_eq!(k.as_str(), s);
            assert_eq!(serde_json::to_value(k).unwrap(), s);
            assert_eq!(serde_json::from_value::<SubjectKind>(json!(s)).unwrap(), k);
        }
    }

    /// 계획 78: 의심 백업 조건은 리더가 평가하고(이벤트가 아님), 대상은 백업이며 노드·VM 거르기를 받지 않는다.
    #[test]
    fn backup_suspicious_condition() {
        let c = AlertCondition::BackupSuspicious;
        let json = json!({ "kind": "backup_suspicious" });
        assert_eq!(serde_json::to_value(&c).unwrap(), json);
        assert_eq!(serde_json::from_value::<AlertCondition>(json).unwrap(), c);
        assert_eq!(c.kind(), "backup_suspicious");
        assert!(c.is_backup_suspicion());
        assert!(!c.is_backup_store());
        assert!(!c.is_sdn());
        assert!(!c.is_event());
        assert_eq!(c.evaluator(), Evaluator::Leader);
        assert_eq!(c.subject_kind(), SubjectKind::Backup);
        let mut r = rule(c);
        r.severity = Severity::Critical;
        assert_eq!(r.validate(), Ok(()));
        r.nodes = vec!["n1".into()];
        assert_eq!(
            r.validate(),
            Err(AlertRuleError::NodesFilter("backup_suspicious"))
        );
        r.nodes.clear();
        r.vms = vec!["web".into()];
        assert_eq!(
            r.validate(),
            Err(AlertRuleError::VmsFilter("backup_suspicious"))
        );
    }

    /// 계획 73: 인증서 조건 둘과 드리프트 조건. 만료는 노드가(대상 노드 — 노드 거르기를 받음), 나머지는 리더가 평가한다.
    #[test]
    fn certificate_and_drift_conditions() {
        let cases = [
            (
                json!({ "kind": "certificate_expiring" }),
                AlertCondition::CertificateExpiring { days: 14 },
                json!({ "kind": "certificate_expiring", "days": 14 }),
                Evaluator::Node,
                SubjectKind::Node,
            ),
            (
                json!({ "kind": "certificate_renew_failed" }),
                AlertCondition::CertificateRenewFailed { failures: 3 },
                json!({ "kind": "certificate_renew_failed", "failures": 3 }),
                Evaluator::Leader,
                SubjectKind::Certificate,
            ),
            (
                json!({ "kind": "apply_set_drift" }),
                AlertCondition::ApplySetDrift,
                json!({ "kind": "apply_set_drift" }),
                Evaluator::Leader,
                SubjectKind::ApplySet,
            ),
        ];
        for (short, c, full, evaluator, subject) in cases {
            assert_eq!(serde_json::from_value::<AlertCondition>(short).unwrap(), c);
            assert_eq!(serde_json::to_value(&c).unwrap(), full);
            assert_eq!(c.evaluator(), evaluator);
            assert_eq!(c.subject_kind(), subject);
            assert!(!c.is_event() && !c.is_sdn() && !c.is_backup_store());
            assert_eq!(c.is_acme(), subject != SubjectKind::ApplySet);
            assert_eq!(c.is_declarative(), subject == SubjectKind::ApplySet);
            let mut r = rule(c.clone());
            assert_eq!(r.validate(), Ok(()));
            r.nodes = vec!["n1".into()];
            assert_eq!(r.validate().is_ok(), subject == SubjectKind::Node, "{c:?}");
        }
        let r = rule(AlertCondition::CertificateExpiring { days: 0 });
        assert!(matches!(
            r.validate(),
            Err(AlertRuleError::Range("days", _))
        ));
        let r = rule(AlertCondition::CertificateRenewFailed { failures: 0 });
        assert!(matches!(
            r.validate(),
            Err(AlertRuleError::Range("failures", _))
        ));
        for (k, s) in [
            (SubjectKind::Certificate, "certificate"),
            (SubjectKind::ApplySet, "apply_set"),
        ] {
            assert_eq!(k.as_str(), s);
            assert_eq!(serde_json::to_value(k).unwrap(), s);
        }
    }

    /// 계획 75: 링크 조건 둘. 리더가 노드 상태로 평가하고(대상 노드 — 노드 거르기를 받음), 해제가 있는 지속 조건이다.
    #[test]
    fn link_conditions() {
        let cases = [
            (
                json!({ "kind": "node_link_down" }),
                AlertCondition::NodeLinkDown {
                    ports: None,
                    role: LinkRole::Uplink,
                    speed_drop: false,
                },
                json!({ "kind": "node_link_down", "role": "uplink" }),
            ),
            (
                json!({ "kind": "node_link_down", "ports": "eno*", "role": "any" }),
                AlertCondition::NodeLinkDown {
                    ports: Some("eno*".into()),
                    role: LinkRole::Any,
                    speed_drop: false,
                },
                json!({ "kind": "node_link_down", "ports": "eno*", "role": "any" }),
            ),
            (
                json!({ "kind": "bond_degraded" }),
                AlertCondition::BondDegraded,
                json!({ "kind": "bond_degraded" }),
            ),
        ];
        for (short, c, full) in cases {
            assert_eq!(serde_json::from_value::<AlertCondition>(short).unwrap(), c);
            assert_eq!(serde_json::to_value(&c).unwrap(), full);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), SubjectKind::Node);
            assert!(c.is_link());
            assert!(!c.is_event() && !c.is_sdn() && !c.is_backup_store() && !c.is_acme());
            let mut r = rule(c.clone());
            r.for_secs = 30;
            assert_eq!(r.validate(), Ok(()));
            r.nodes = vec!["n1".into()];
            assert_eq!(r.validate(), Ok(()));
            r.vms = vec!["web".into()];
            assert_eq!(r.validate(), Err(AlertRuleError::VmsFilter(c.kind())));
        }
        assert_eq!(AlertCondition::BondDegraded.kind(), "bond_degraded");
        assert!(!AlertCondition::NodeOffline.is_link());
        for bad in ["", "eno 1", "a/b", &"x".repeat(MAX_PORTS_PATTERN + 1)] {
            let r = rule(AlertCondition::NodeLinkDown {
                ports: Some(bad.to_string()),
                role: LinkRole::Uplink,
                speed_drop: false,
            });
            assert_eq!(r.validate(), Err(AlertRuleError::Ports(bad.to_string())));
        }
        assert!(
            serde_json::from_value::<AlertCondition>(
                json!({ "kind": "node_link_down", "role": "trunk" })
            )
            .is_err()
        );
    }

    /// 계획 81: 용량 조건 둘. 리더가 평가하고 기본값이 채워지며(`level: insufficient`, `days: 30`), 노드로 거를 수 있지만 VM은
    /// 아니다. `days`는 1~365, 판정 문턱은 `insufficient`면 못 켬만, `degraded`면 넘침도.
    #[test]
    fn capacity_conditions() {
        use crate::simulate::ReadinessLevel;
        let cases = [
            (
                json!({ "kind": "ha_capacity_insufficient" }),
                json!({ "kind": "ha_capacity_insufficient", "level": "insufficient" }),
                AlertCondition::HaCapacityInsufficient {
                    level: HaAlertLevel::Insufficient,
                },
                SubjectKind::Node,
            ),
            (
                json!({ "kind": "capacity_runway" }),
                json!({ "kind": "capacity_runway", "days": 30 }),
                AlertCondition::CapacityRunway {
                    days: 30,
                    resources: vec![],
                },
                SubjectKind::Cluster,
            ),
            (
                json!({ "kind": "capacity_runway", "days": 7, "resources": ["pool_provisioned", "vcpus_alloc"] }),
                json!({ "kind": "capacity_runway", "days": 7, "resources": ["pool_provisioned", "vcpus_alloc"] }),
                AlertCondition::CapacityRunway {
                    days: 7,
                    resources: vec![RunwayResource::PoolProvisioned, RunwayResource::VcpusAlloc],
                },
                SubjectKind::Cluster,
            ),
        ];
        for (given, stored, c, subject) in cases {
            assert_eq!(serde_json::from_value::<AlertCondition>(given).unwrap(), c);
            assert_eq!(serde_json::to_value(&c).unwrap(), stored);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), subject);
            assert!(c.is_capacity() && !c.is_event() && !c.is_alert_safety() && !c.is_dr());
            let mut r = rule(c.clone());
            r.nodes = vec!["n1".into()];
            assert_eq!(r.validate(), Ok(()));
            r.vms = vec!["web".into()];
            assert_eq!(r.validate(), Err(AlertRuleError::VmsFilter(c.kind())));
        }
        for days in [0, 366] {
            let r = rule(AlertCondition::CapacityRunway {
                days,
                resources: vec![],
            });
            assert_eq!(
                r.validate(),
                Err(AlertRuleError::Range("days", "use 1-365"))
            );
        }
        assert!(
            serde_json::from_value::<AlertCondition>(
                json!({ "kind": "capacity_runway", "resources": ["disk"] })
            )
            .is_err()
        );
        let (ins, deg) = (HaAlertLevel::Insufficient, HaAlertLevel::Degraded);
        assert!(!ins.holds(ReadinessLevel::Ok) && !ins.holds(ReadinessLevel::Degraded));
        assert!(ins.holds(ReadinessLevel::Insufficient));
        assert!(!deg.holds(ReadinessLevel::Ok) && deg.holds(ReadinessLevel::Degraded));
        assert!(deg.holds(ReadinessLevel::Insufficient));
        assert_eq!(SubjectKind::Cluster.as_str(), "cluster");
        // 트리에는 넣지 못한다(계획 82 — 리더가 따로 정한 때에 보는 판정).
        let tree: AlertCondition = serde_json::from_value(json!({"kind": "any", "of": [
            {"kind": "node_offline"}, {"kind": "ha_capacity_insufficient"}]}))
        .unwrap();
        assert_eq!(
            rule(tree).validate().unwrap_err().to_string(),
            "condition.of[1]: ha_capacity_insufficient is a capacity check the leader runs on its own schedule; it cannot go in a condition tree, keep it as its own rule"
        );
    }

    /// 계획 76: DR 조건 둘. 리더가 계획 상태·실행으로 평가하고(대상 복구 계획), `plans`로 거른다. 실행 실패는 이벤트다.
    #[test]
    fn dr_conditions() {
        let cases = [
            (
                json!({ "kind": "dr_rpo_exceeded" }),
                AlertCondition::DrRpoExceeded { plans: vec![] },
                false,
            ),
            (
                json!({ "kind": "dr_run_failed", "plans": ["web-tier"] }),
                AlertCondition::DrRunFailed {
                    plans: vec!["web-tier".into()],
                },
                true,
            ),
        ];
        for (j, c, event) in cases {
            assert_eq!(
                serde_json::from_value::<AlertCondition>(j.clone()).unwrap(),
                c
            );
            assert_eq!(serde_json::to_value(&c).unwrap(), j);
            assert_eq!(c.evaluator(), Evaluator::Leader);
            assert_eq!(c.subject_kind(), SubjectKind::RecoveryPlan);
            assert!(c.is_dr());
            assert_eq!(c.is_event(), event);
            assert!(!c.is_sdn() && !c.is_link() && !c.is_backup_store() && !c.is_acme());
            let mut r = rule(c.clone());
            assert_eq!(r.validate(), Ok(()));
            r.nodes = vec!["n1".into()];
            assert_eq!(r.validate(), Err(AlertRuleError::NodesFilter(c.kind())));
            r.nodes.clear();
            r.vms = vec!["web".into()];
            assert_eq!(r.validate(), Err(AlertRuleError::VmsFilter(c.kind())));
        }
        assert_eq!(
            AlertCondition::DrRpoExceeded { plans: vec![] }.kind(),
            "dr_rpo_exceeded"
        );
        assert_eq!(
            AlertCondition::DrRunFailed { plans: vec![] }.kind(),
            "dr_run_failed"
        );
        let all = AlertCondition::DrRpoExceeded { plans: vec![] };
        assert!(all.applies_to_plan("any"));
        let one = AlertCondition::DrRunFailed {
            plans: vec!["web-tier".into()],
        };
        assert!(one.applies_to_plan("web-tier") && !one.applies_to_plan("db"));
        assert!(!AlertCondition::NodeOffline.applies_to_plan("web-tier"));
        assert_eq!(AlertCondition::NodeOffline.plans(), None);
        let r = rule(AlertCondition::DrRpoExceeded {
            plans: vec!["Bad".into()],
        });
        assert!(matches!(r.validate(), Err(AlertRuleError::SubjectName(_))));
        let r = rule(AlertCondition::DrRpoExceeded {
            plans: (0..=MAX_RULE_SUBJECTS).map(|i| format!("p{i}")).collect(),
        });
        assert_eq!(r.validate(), Err(AlertRuleError::TooManySubjects));
        let mut r = rule(AlertCondition::DrRunFailed { plans: vec![] });
        r.for_secs = 30;
        assert_eq!(r.validate(), Err(AlertRuleError::EventFor("dr_run_failed")));
        assert_eq!(SubjectKind::RecoveryPlan.as_str(), "recovery_plan");
        assert_eq!(
            serde_json::to_value(SubjectKind::RecoveryPlan).unwrap(),
            "recovery_plan"
        );
    }

    /// 계획 82-6: 하드웨어 조건·지표는 기능 `hardware-health`(트리면 잎 가운데 하나라도), `hw_*`는 리더(하나짜리)·노드
    /// 대상·자리 `either`, `node_power_off`는 리더, `hw_event`만 이벤트다. 새 지표는 표본의 칸을 읽는다.
    #[test]
    fn hardware_conditions() {
        let c = |v: serde_json::Value| -> AlertCondition { serde_json::from_value(v).unwrap() };
        let psu = c(json!({"kind": "hw_psu_failed"}));
        assert!(psu.is_hw() && psu.is_hardware() && !psu.is_event());
        assert_eq!(psu.evaluator(), Evaluator::Leader);
        assert_eq!(psu.subject_kind(), SubjectKind::Node);
        assert_eq!(psu.locality(), Locality::Either);
        let off = c(json!({"kind": "node_power_off"}));
        assert!(!off.is_hw() && off.is_hardware());
        assert_eq!(off.locality(), Locality::Leader);
        assert!(c(json!({"kind": "hw_event"})).is_event());
        assert!(
            c(json!({"kind": "node_metric", "metric": "temp_max", "op": "gt", "value": 80}))
                .is_hardware()
        );
        assert!(c(json!({"kind": "node_link_down", "speed_drop": true})).is_hardware());
        // 계획 93-2: 전력 지표는 기능 `power-metrics`(트리 잎도), 하드웨어 조건은 아님
        let power =
            c(json!({"kind": "node_metric", "metric": "power_w", "op": "gt", "value": 500}));
        assert!(power.is_power() && !power.is_hardware());
        assert_eq!(power.evaluator(), Evaluator::Node);
        assert!(
            !c(json!({"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 5})).is_power()
        );
        let tree = c(json!({"kind": "any", "of": [
            {"kind": "node_offline"},
            {"kind": "node_metric", "metric": "power_w", "op": "gt", "value": 500}
        ]}));
        assert!(tree.is_power());
        let mut s = node_sample();
        assert_eq!(NodeAlertMetric::PowerW.read(&s), None);
        s.power_w = Some(512.5);
        assert_eq!(
            power.observe_node(&s),
            Some(Observation::new(true, Some(512.5)))
        );
        assert!(!c(json!({"kind": "node_link_down"})).is_hardware());
        assert!(c(json!({"kind": "any", "of": [{"kind": "node_offline"}, {"kind": "hw_raid_degraded"}]})).is_hardware());
        // 기본값·범위
        assert_eq!(
            c(json!({"kind": "hw_disk_failing"})),
            AlertCondition::HwDiskFailing {
                level: HwLevel::Critical,
                wear_percent: 90
            }
        );
        let rule = |condition: AlertCondition| AlertRuleSpec {
            enabled: true,
            condition,
            for_secs: 0,
            severity: Severity::Warning,
            targets: vec![],
            repeat_secs: DEFAULT_REPEAT_SECS,
            send_resolved: true,
            nodes: vec![],
            vms: vec![],
        };
        assert!(
            rule(c(json!({"kind": "hw_disk_failing", "wear_percent": 0})))
                .validate()
                .is_err()
        );
        assert!(
            rule(c(
                json!({"kind": "hw_memory_errors", "corrected_per_hour": 100001})
            ))
            .validate()
            .is_err()
        );
        assert!(
            rule(c(json!({"kind": "hw_sensor", "kinds": ["fan", "fan"]})))
                .validate()
                .is_err()
        );
        assert!(
            rule(c(
                json!({"kind": "hw_sensor", "kinds": ["fan"], "level": "warning"})
            ))
            .validate()
            .is_ok()
        );
        // 이벤트는 지속 시간을 받지 않는다.
        let mut ev = rule(c(json!({"kind": "hw_event"})));
        ev.for_secs = 60;
        assert!(ev.validate().is_err());
        let mut s = node_sample();
        s.temp_max_c = Some(81.5);
        s.net_errors = Some(2.0);
        assert_eq!(NodeAlertMetric::TempMax.read(&s), Some(81.5));
        assert_eq!(NodeAlertMetric::NetErrors.read(&s), Some(2.0));
        // 부품 키·이름
        let mut subject = AlertSubject {
            kind: SubjectKind::Node,
            id: Uuid::nil(),
            name: "svc01".into(),
            node: None,
            port: None,
            component: Some("PSU2".into()),
        };
        assert_eq!(subject.label(), "svc01/PSU2");
        assert!(
            subject
                .key(Uuid::nil())
                .ends_with("/node/00000000-0000-0000-0000-000000000000/hw/PSU2")
        );
        subject.component = None;
        assert_eq!(subject.label(), "svc01");
    }

    #[test]
    fn condition_classes() {
        assert!(AlertCondition::HaRecovery.is_event());
        assert!(AlertCondition::BackupJobFailed.is_event());
        assert!(AlertCondition::TaskFailed { ops: vec![] }.is_event());
        assert!(!AlertCondition::VmFailed.is_event());
        assert!(!cpu_rule().condition.is_event());
        assert_eq!(AlertCondition::NodeOffline.evaluator(), Evaluator::Leader);
        assert_eq!(
            AlertCondition::BackupJobFailed.evaluator(),
            Evaluator::Leader
        );
        assert_eq!(AlertCondition::VmFailed.evaluator(), Evaluator::Node);
        assert_eq!(
            AlertCondition::PoolUsage { percent: 1.0 }.evaluator(),
            Evaluator::Node
        );
        assert_eq!(AlertCondition::HaRecovery.subject_kind(), SubjectKind::Task);
        assert_eq!(cpu_rule().condition.threshold(), Some(90.0));
        assert_eq!(AlertCondition::VmFailed.threshold(), None);
    }

    #[test]
    fn validates_rules() {
        assert_eq!(cpu_rule().validate(), Ok(()));
        let r = |f: fn(&mut AlertRuleSpec)| {
            let mut r = cpu_rule();
            f(&mut r);
            r.validate()
        };
        // 대상 없는 규칙은 화면에만 울린다(계획 79).
        assert_eq!(r(|r| r.targets.clear()), Ok(()));
        assert_eq!(
            r(|r| r.targets = (0..17).map(|i| format!("t{i}")).collect()),
            Err(AlertRuleError::Targets(17))
        );
        assert_eq!(
            r(|r| r.targets = vec!["a".into(), "a".into()]),
            Err(AlertRuleError::DuplicateTarget("a".into()))
        );
        assert!(matches!(
            r(|r| r.targets = vec!["Bad".into()]),
            Err(AlertRuleError::TargetName(_))
        ));
        assert_eq!(r(|r| r.for_secs = 86_400), Ok(()));
        assert_eq!(
            r(|r| r.for_secs = 86_401),
            Err(AlertRuleError::ForSecs(86_401))
        );
        assert_eq!(r(|r| r.repeat_secs = 0), Ok(()));
        assert_eq!(r(|r| r.repeat_secs = 59), Err(AlertRuleError::Repeat(59)));
        assert_eq!(
            r(|r| r.repeat_secs = MAX_REPEAT_SECS + 1),
            Err(AlertRuleError::Repeat(MAX_REPEAT_SECS + 1))
        );
        assert_eq!(
            r(|r| r.condition = AlertCondition::NodeMetric {
                metric: NodeAlertMetric::Cpu,
                op: AlertOp::Gt,
                value: f64::NAN
            }),
            Err(AlertRuleError::Value)
        );
        assert_eq!(
            r(|r| r.condition = AlertCondition::VmMetric {
                metric: VmAlertMetric::Cpu,
                op: AlertOp::Gt,
                value: f64::INFINITY
            }),
            Err(AlertRuleError::Value)
        );
        assert_eq!(
            r(|r| r.condition = AlertCondition::PoolUsage { percent: 101.0 }),
            Err(AlertRuleError::Percent(101.0))
        );
        assert_eq!(
            r(|r| {
                r.condition = AlertCondition::HaRecovery;
                r.for_secs = 10;
            }),
            Err(AlertRuleError::EventFor("ha_recovery"))
        );
        assert_eq!(
            r(|r| r.vms = vec!["web".into()]),
            Err(AlertRuleError::VmsFilter("node_metric"))
        );
        assert_eq!(
            r(|r| {
                r.condition = AlertCondition::VmFailed;
                r.vms = vec!["web".into()];
            }),
            Ok(())
        );
        assert_eq!(
            r(|r| {
                r.condition = AlertCondition::BackupJobFailed;
                r.nodes = vec!["n1".into()];
            }),
            Err(AlertRuleError::NodesFilter("backup_job_failed"))
        );
        assert_eq!(
            r(|r| r.nodes = (0..257).map(|i| format!("n{i}")).collect()),
            Err(AlertRuleError::TooManySubjects)
        );
        assert!(matches!(
            r(|r| r.nodes = vec!["N 1".into()]),
            Err(AlertRuleError::SubjectName(_))
        ));
        assert_eq!(
            r(|r| r.condition = AlertCondition::TaskFailed {
                ops: vec!["vm start".into()]
            }),
            Err(AlertRuleError::Op("vm start".into()))
        );
    }

    #[test]
    fn filters() {
        let mut r = rule(AlertCondition::TaskFailed {
            ops: vec!["vm-start".into()],
        });
        assert!(r.applies_to_node("any"));
        assert!(r.applies_to_vm("any"));
        assert!(r.applies_to_op("vm-start"));
        assert!(!r.applies_to_op("vm-stop"));
        r.nodes = vec!["n1".into()];
        assert!(r.applies_to_node("n1") && !r.applies_to_node("n2"));
        r.condition = AlertCondition::TaskFailed { ops: vec![] };
        assert!(r.applies_to_op("vm-stop"));
        assert!(!cpu_rule().applies_to_op("vm-stop"));
    }

    fn node_sample() -> NodeSample {
        NodeSample {
            t: 0,
            cpu: Some(95.0),
            mem_used_mib: Some(750),
            mem_total_mib: Some(1000),
            disk_read_bps: None,
            disk_write_bps: Some(f64::NAN),
            net_rx_bps: Some(10.0),
            net_tx_bps: None,
            fs_used_mib: Some(1),
            fs_total_mib: Some(0),
            interfaces: Vec::new(),
            temp_max_c: None,
            net_errors: None,
            power_w: None,
            power_source: None,
            power_age_s: None,
            power_estimated: false,
            co2_rate: None,
            gpus: Vec::new(),
            power_gpu_w: None,
            cpu_steal: None,
            cpu_iowait: None,
            disk_latency_ms: None,
        }
    }

    #[test]
    fn reads_metrics_from_samples() {
        let s = node_sample();
        assert_eq!(NodeAlertMetric::Cpu.read(&s), Some(95.0));
        assert_eq!(NodeAlertMetric::MemPercent.read(&s), Some(75.0));
        assert_eq!(NodeAlertMetric::FsPercent.read(&s), None);
        assert_eq!(NodeAlertMetric::DiskRead.read(&s), None);
        assert_eq!(NodeAlertMetric::DiskWrite.read(&s), None);
        assert_eq!(
            cpu_rule().condition.observe_node(&s),
            Some(Observation::new(true, Some(95.0)))
        );
        let lt = AlertCondition::NodeMetric {
            metric: NodeAlertMetric::MemPercent,
            op: AlertOp::Lt,
            value: 50.0,
        };
        assert_eq!(
            lt.observe_node(&s),
            Some(Observation::new(false, Some(75.0)))
        );
        let none = AlertCondition::NodeMetric {
            metric: NodeAlertMetric::DiskRead,
            op: AlertOp::Gt,
            value: 0.0,
        };
        assert_eq!(none.observe_node(&s), None);
        assert_eq!(AlertCondition::VmFailed.observe_node(&s), None);
        let vm = VmSample {
            t: 0,
            cpu: None,
            mem_rss_mib: Some(2048),
            disk_read_bps: None,
            disk_write_bps: None,
            disk_read_iops: Some(3.0),
            disk_write_iops: None,
            net_rx_bps: None,
            net_tx_bps: None,
            power_w: None,
            gpus: Vec::new(),
            cpu_wait: None,
            memory: None,
            disk_latency_ms: None,
        };
        let rss = AlertCondition::VmMetric {
            metric: VmAlertMetric::MemRss,
            op: AlertOp::Gt,
            value: 1024.0,
        };
        assert_eq!(
            rss.observe_vm(&vm),
            Some(Observation::new(true, Some(2048.0)))
        );
        assert_eq!(VmAlertMetric::Cpu.read(&vm), None);
        assert_eq!(VmAlertMetric::MemRefault.read(&vm), None);
        let vm = VmSample {
            memory: Some(crate::metrics::VmReclaimSample {
                refault_bps: Some(5.0),
                ..Default::default()
            }),
            ..vm
        };
        assert_eq!(VmAlertMetric::MemRefault.read(&vm), Some(5.0));
        let pool = AlertCondition::PoolUsage { percent: 80.0 };
        assert_eq!(
            pool.observe_pool(100, 10),
            Some(Observation::new(true, Some(90.0)))
        );
        assert_eq!(
            pool.observe_pool(100, 30),
            Some(Observation::new(false, Some(70.0)))
        );
        assert_eq!(pool.observe_pool(0, 0), None);
    }

    fn subject() -> AlertSubject {
        AlertSubject {
            kind: SubjectKind::Node,
            id: Uuid::from_u128(7),
            name: "n1".into(),
            node: Some("n1".into()),
            port: None,
            component: None,
        }
    }

    const RULE: Uuid = Uuid::from_u128(1);

    /// 상태 기계 표: (지금, 본 것) → 알림. 경보가 없어지면 `gone`.
    fn run(
        spec: &AlertRuleSpec,
        steps: &[(i64, Option<bool>)],
    ) -> Vec<(Option<Notice>, Option<AlertState>)> {
        let mut cur = None;
        let mut out = vec![];
        for &(now, seen) in steps {
            let seen = seen.map(|h| Observation::new(h, Some(1.0)));
            let (next, notice) = advance(RULE, spec, &subject(), cur, seen, now, RESOLVE_AFTER_MS);
            out.push((notice, next.as_ref().map(|a| a.state)));
            cur = next;
        }
        out
    }

    #[test]
    fn pending_firing_repeat_resolved() {
        let spec = AlertRuleSpec {
            for_secs: 10,
            repeat_secs: 60,
            ..cpu_rule()
        };
        use AlertState::*;
        let got = run(
            &spec,
            &[
                (0, Some(false)),
                (5_000, Some(true)),
                (10_000, Some(true)),
                (15_000, Some(true)),
                (20_000, None),
                (60_000, Some(true)),
                (75_000, Some(true)),
                (80_000, Some(false)),
                (100_000, Some(true)),
                (110_000, Some(false)),
                (130_000, None),
                (169_999, Some(false)),
                (170_000, Some(false)),
                (175_000, Some(false)),
            ],
        );
        assert_eq!(
            got,
            vec![
                (None, None),
                (None, Some(Pending)),
                (None, Some(Pending)),
                (Some(Notice::Fire), Some(Firing)),
                (None, Some(Firing)),
                (None, Some(Firing)),
                (Some(Notice::Repeat), Some(Firing)),
                (None, Some(Firing)),
                // 해제 대기 중 다시 참이면 처음부터
                (None, Some(Firing)),
                (None, Some(Firing)),
                // 값을 모르면 그대로(반복은 아직)
                (None, Some(Firing)),
                (None, Some(Firing)),
                (Some(Notice::Resolve), None),
                (None, None),
            ]
        );
    }

    #[test]
    fn pending_that_clears_is_dropped_silently() {
        let spec = AlertRuleSpec {
            for_secs: 60,
            ..cpu_rule()
        };
        let got = run(&spec, &[(0, Some(true)), (5_000, Some(false))]);
        assert_eq!(got, vec![(None, Some(AlertState::Pending)), (None, None)]);
    }

    #[test]
    fn for_zero_fires_at_once_and_repeat_works_while_unknown() {
        let spec = AlertRuleSpec {
            repeat_secs: 60,
            send_resolved: false,
            ..cpu_rule()
        };
        let got = run(
            &spec,
            &[
                (0, Some(true)),
                (60_000, None),
                (61_000, Some(false)),
                (121_000, Some(false)),
            ],
        );
        assert_eq!(
            got,
            vec![
                (Some(Notice::Fire), Some(AlertState::Firing)),
                (Some(Notice::Repeat), Some(AlertState::Firing)),
                (None, Some(AlertState::Firing)),
                // send_resolved가 꺼져 있으면 알림 없이 해제
                (None, None),
            ]
        );
        // repeat_secs = 0이면 다시 보내지 않는다
        let spec = AlertRuleSpec {
            repeat_secs: 0,
            ..cpu_rule()
        };
        let got = run(&spec, &[(0, Some(true)), (1_000_000_000, Some(true))]);
        assert_eq!(got[1].0, None);
    }

    #[test]
    fn active_alert_json_and_key() {
        let a = ActiveAlert {
            rule: RULE,
            subject: subject(),
            state: AlertState::Firing,
            since: 5,
            value: Some(91.5),
            last_sent: Some(6),
            clear_since: None,
            matched: Vec::new(),
        };
        assert_eq!(a.key(), format!("{RULE}/node/{}", Uuid::from_u128(7)));
        let v = serde_json::to_value(&a).unwrap();
        assert!(v.get("clear_since").is_none());
        assert_eq!(v["subject"]["kind"], "node");
        assert_eq!(v["state"], "firing");
        assert_eq!(serde_json::from_value::<ActiveAlert>(v).unwrap(), a);
        // 빈 상태는 `{}`
        assert_eq!(
            serde_json::to_value(AlertRuleStatus::default()).unwrap(),
            json!({})
        );
        let status = AlertRuleStatus {
            active: vec![a],
            ..Default::default()
        };
        let v = serde_json::to_value(&status).unwrap();
        assert_eq!(
            serde_json::from_value::<AlertRuleStatus>(v).unwrap(),
            status
        );
    }

    fn smtp() -> SmtpTarget {
        SmtpTarget {
            host: "mail.example.com".into(),
            port: 587,
            tls: SmtpTls::Starttls,
            user: Some("ops".into()),
            password: Some("hunter2-secret".into()),
            from: "orbivisor@example.com".into(),
            to: vec!["ops@example.com".into()],
        }
    }

    fn webhook() -> WebhookTarget {
        WebhookTarget {
            url: "https://hooks.slack.com/services/T000/B000/SECRETPATH?x=1".into(),
            format: WebhookFormat::Slack,
            headers: BTreeMap::from([("X-Api-Key".into(), "header-secret".into())]),
            token: None,
            ca_pem: None,
        }
    }

    #[test]
    fn target_json_round_trips() {
        let t = NotificationTargetSpec {
            target: TargetConfig::Smtp(smtp()),
            enabled: true,
        };
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(
            v,
            json!({"target": {
                "kind": "smtp", "host": "mail.example.com", "port": 587, "tls": "starttls",
                "user": "ops", "password": "hunter2-secret", "from": "orbivisor@example.com",
                "to": ["ops@example.com"]
            }})
        );
        assert_eq!(
            serde_json::from_value::<NotificationTargetSpec>(v).unwrap(),
            t
        );
        let w = NotificationTargetSpec {
            target: TargetConfig::Webhook(WebhookTarget {
                format: WebhookFormat::Json,
                headers: BTreeMap::new(),
                ..webhook()
            }),
            enabled: false,
        };
        let v = serde_json::to_value(&w).unwrap();
        assert_eq!(v["enabled"], false);
        assert!(v["target"].get("headers").is_none());
        assert_eq!(v["target"]["format"], "json");
        assert_eq!(
            serde_json::from_value::<NotificationTargetSpec>(v).unwrap(),
            w
        );
        // 기본 형식은 json, 기본 TLS는 starttls
        let w: WebhookTarget = serde_json::from_value(json!({"url": "http://h/"})).unwrap();
        assert_eq!(w.format, WebhookFormat::Json);
        let bad = json!({"target": {"kind": "webhook", "url": "http://h/", "x": 1}});
        assert!(serde_json::from_value::<NotificationTargetSpec>(bad).is_err());
        let bad = json!({"target": {"kind": "webhook", "url": "http://h/"}, "x": 1});
        assert!(serde_json::from_value::<NotificationTargetSpec>(bad).is_err());
        let bad = json!({"target": {"kind": "sms"}});
        assert!(serde_json::from_value::<NotificationTargetSpec>(bad).is_err());
    }

    /// 비밀은 `Debug`에 나오지 않는다.
    #[test]
    fn debug_hides_secrets() {
        let t = NotificationTargetSpec {
            target: TargetConfig::Smtp(smtp()),
            enabled: true,
        };
        let s = format!("{t:?}");
        assert!(!s.contains("hunter2"), "{s}");
        assert!(s.contains("mail.example.com"));
        let w = WebhookTarget {
            format: WebhookFormat::Ntfy,
            token: Some("tok-secret".into()),
            ca_pem: Some("-----BEGIN CERTIFICATE-----\nAAAA".into()),
            ..webhook()
        };
        let s = format!("{w:?}");
        for secret in ["SECRETPATH", "x=1", "header-secret", "tok-secret", "AAAA"] {
            assert!(!s.contains(secret), "{secret} in {s}");
        }
        assert!(s.contains("https://hooks.slack.com/…"), "{s}");
        assert!(s.contains("X-Api-Key"), "{s}");
    }

    #[test]
    fn redacts_urls() {
        assert_eq!(
            redact_url("https://hooks.slack.com/services/T/B/X"),
            "https://hooks.slack.com/…"
        );
        assert_eq!(
            redact_url("http://user:pw@10.0.0.1:8080/?q=1"),
            "http://10.0.0.1:8080/…"
        );
        assert_eq!(redact_url("https://ntfy.sh"), "https://ntfy.sh/");
        assert_eq!(redact_url("https://[::1]:9/"), "https://[::1]:9/");
        assert_eq!(redact_url("not a url"), "<invalid url>");
    }

    #[test]
    fn validates_smtp() {
        let t = |f: fn(&mut SmtpTarget)| {
            let mut s = smtp();
            f(&mut s);
            s.validate()
        };
        assert_eq!(t(|_| {}), Ok(()));
        assert_eq!(
            t(|s| {
                s.user = None;
                s.password = None;
                s.tls = SmtpTls::None;
            }),
            Ok(())
        );
        assert!(matches!(
            t(|s| s.host = "".into()),
            Err(TargetError::Host(_))
        ));
        assert!(matches!(
            t(|s| s.host = "a b".into()),
            Err(TargetError::Host(_))
        ));
        assert_eq!(t(|s| s.port = 0), Err(TargetError::Port));
        assert_eq!(t(|s| s.user = None), Err(TargetError::PasswordWithoutUser));
        assert_eq!(t(|s| s.user = Some("a\nb".into())), Err(TargetError::User));
        assert!(matches!(
            t(|s| s.from = "nobody".into()),
            Err(TargetError::Address(_))
        ));
        assert!(matches!(
            t(|s| s.to = vec!["a@b\r\nBcc: x@y".into()]),
            Err(TargetError::Address(_))
        ));
        assert_eq!(t(|s| s.to.clear()), Err(TargetError::Recipients(0)));
        assert_eq!(
            t(|s| s.to = (0..21).map(|i| format!("u{i}@example.com")).collect()),
            Err(TargetError::Recipients(21))
        );
    }

    #[test]
    fn validates_webhooks() {
        let t = |f: fn(&mut WebhookTarget)| {
            let mut w = webhook();
            f(&mut w);
            w.validate()
        };
        assert_eq!(t(|_| {}), Ok(()));
        assert_eq!(t(|w| w.url = "http://10.0.0.5:8080/hook".into()), Ok(()));
        // 오류 문구에 경로(비밀)가 없다
        let err = t(|w| w.url = "ftp://h/SECRETPATH".into()).unwrap_err();
        assert!(!err.to_string().contains("SECRETPATH"), "{err}");
        assert!(matches!(
            t(|w| w.url = "nonsense".into()),
            Err(TargetError::Url(_))
        ));
        assert!(matches!(
            t(|w| {
                w.headers.insert("Host".into(), "x".into());
            }),
            Err(TargetError::Header(_))
        ));
        assert!(matches!(
            t(|w| {
                w.headers.insert("Bad Name".into(), "x".into());
            }),
            Err(TargetError::Header(_))
        ));
        assert!(matches!(
            t(|w| {
                w.headers.insert("X-A".into(), "a\r\nb".into());
            }),
            Err(TargetError::Header(_))
        ));
        assert_eq!(
            t(|w| w.headers = (0..17).map(|i| (format!("X-{i}"), "v".into())).collect()),
            Err(TargetError::TooManyHeaders)
        );
        assert_eq!(
            t(|w| w.token = Some("t".into())),
            Err(TargetError::TokenUnused("slack"))
        );
        assert_eq!(
            t(|w| {
                w.format = WebhookFormat::Gotify;
                w.token = Some("t".into());
            }),
            Ok(())
        );
        assert_eq!(
            t(|w| {
                w.format = WebhookFormat::Ntfy;
                w.token = Some(String::new());
            }),
            Err(TargetError::Token)
        );
        assert_eq!(
            t(|w| w.ca_pem = Some("junk".into())),
            Err(TargetError::CaPem)
        );
    }

    #[test]
    fn records_round_trip() {
        let r = NotificationRecord {
            at: 1,
            node: "n1".into(),
            rule: None,
            subject: None,
            state: NotificationState::Test,
            target: "ops-mail".into(),
            ok: true,
            error: None,
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(
            v,
            json!({"at": 1, "node": "n1", "state": "test", "target": "ops-mail", "ok": true})
        );
        assert_eq!(serde_json::from_value::<NotificationRecord>(v).unwrap(), r);
    }
}
