//! 원인 찾기(계획 138-3): `GET /diagnose`의 답과 **증상 고르기**·**점검 표**(규칙은 여기 코드 표에 둔다). 점검은 지금 클러스터
//! 상태와 이미 있는 기록만 읽는다(새 측정·새 쓰기 없음). 점검 함수 자체는 `orbivisor-api`의 `diagnose`에 있다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 사건 시각 앞뒤로 보는 길이(15분)
pub const WINDOW_MS: u64 = 15 * 60 * 1000;
/// 시간표에 넣는 노드 로그 줄(오류, 대상이 적힌 경고)의 최대 수
pub const MAX_LOG_LINES: usize = 50;
/// 시간표의 출처마다 최대 줄 수(로그 빼고)
pub const MAX_PER_SOURCE: usize = 100;

/// 원인 찾기 대상의 종류
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DiagnoseKind {
    #[default]
    Vm,
    Node,
    Task,
    Alert,
}

impl DiagnoseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vm => "vm",
            Self::Node => "node",
            Self::Task => "task",
            Self::Alert => "alert",
        }
    }
}

/// 대상과 상태로 고른 증상
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Symptom {
    /// 꺼진 VM + 실패한 켜기 작업
    VmWontStart,
    /// 켜 두기로 한 VM이 꺼졌거나 `failed`
    VmStoppedUnexpectedly,
    MigrationFailed,
    NodeOffline,
    /// HA가 VM을 다시 켬(다른 노드로 옮김)
    HaRestart,
    BackupFailed,
    StorageProblem,
    NetworkProblem,
    /// 용량 예측 경보(`capacity_runway` — 가득 찰 날이 가까움)
    CapacityRunway,
    /// 모름 — 일반 점검
    General,
}

impl Symptom {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VmWontStart => "vm_wont_start",
            Self::VmStoppedUnexpectedly => "vm_stopped_unexpectedly",
            Self::MigrationFailed => "migration_failed",
            Self::NodeOffline => "node_offline",
            Self::HaRestart => "ha_restart",
            Self::BackupFailed => "backup_failed",
            Self::StorageProblem => "storage_problem",
            Self::NetworkProblem => "network_problem",
            Self::CapacityRunway => "capacity_runway",
            Self::General => "general",
        }
    }
}

/// 점검 하나(순서는 [`checks_for`])
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CheckId {
    /// 실패한 작업의 까닭(코드·첫 줄)
    TaskFailure,
    /// QEMU 로그 지난 실행의 오류 줄(계획 138-2 VM 로그)
    QemuLog,
    /// 노드 메모리 여유·배치 오류
    NodeCapacity,
    /// 디스크 볼륨의 풀 상태(준비·오류·가득)
    DiskPools,
    /// NIC가 붙을 네트워크(있는지·노드에 브리지가 있는지)
    Networks,
    /// 노드 온라인·유지보수
    NodeState,
    /// 라이선스 상태
    License,
    /// 노드를 마지막으로 본 때·펜싱 기록
    LastSeen,
    /// 정족수(투표 노드 가운데 온라인이 절반 넘음)
    Quorum,
    /// 같은 때 다른 노드의 경보
    OtherNodeAlerts,
    /// 전원(꺼짐 표시·전원 작업·전원 경보)
    NodePower,
    /// 네트워크 링크 경보
    LinkAlerts,
    /// 마이그레이션 대상 노드의 여유
    TargetCapacity,
    /// 이동 네트워크(원본·대상 노드 링크 경보)
    MigrationNetwork,
    /// CPU 모델 호환
    CpuCompat,
    /// 로컬 ISO·GPU·기밀 VM
    MigrationBlockers,
    /// VM HA 상태
    HaStatus,
    /// 백업 저장소
    BackupTarget,
    /// 노드의 풀 상태
    PoolState,
    /// 창 안의 실패한 작업
    RecentFailures,
    /// 지금 울리는 경보
    FiringAlerts,
    /// 경보 대상(클러스터·노드·풀)의 용량 예측 — 가장 먼저 가득 차는 자원
    CapacityForecast,
}

impl CheckId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TaskFailure => "task_failure",
            Self::QemuLog => "qemu_log",
            Self::NodeCapacity => "node_capacity",
            Self::DiskPools => "disk_pools",
            Self::Networks => "networks",
            Self::NodeState => "node_state",
            Self::License => "license",
            Self::LastSeen => "last_seen",
            Self::Quorum => "quorum",
            Self::OtherNodeAlerts => "other_node_alerts",
            Self::NodePower => "node_power",
            Self::LinkAlerts => "link_alerts",
            Self::TargetCapacity => "target_capacity",
            Self::MigrationNetwork => "migration_network",
            Self::CpuCompat => "cpu_compat",
            Self::MigrationBlockers => "migration_blockers",
            Self::HaStatus => "ha_status",
            Self::BackupTarget => "backup_target",
            Self::PoolState => "pool_state",
            Self::RecentFailures => "recent_failures",
            Self::FiringAlerts => "firing_alerts",
            Self::CapacityForecast => "capacity_forecast",
        }
    }
}

/// 점검 순서(규칙 표 — 설계 §3, 계획 138-3 표)
pub fn checks_for(symptom: Symptom) -> &'static [CheckId] {
    use CheckId::*;
    match symptom {
        Symptom::VmWontStart => &[
            TaskFailure,
            QemuLog,
            NodeCapacity,
            DiskPools,
            Networks,
            NodeState,
            License,
        ],
        Symptom::VmStoppedUnexpectedly => &[
            QemuLog,
            NodeState,
            NodeCapacity,
            HaStatus,
            FiringAlerts,
            RecentFailures,
        ],
        Symptom::MigrationFailed => &[
            TaskFailure,
            TargetCapacity,
            MigrationNetwork,
            CpuCompat,
            MigrationBlockers,
        ],
        Symptom::NodeOffline => &[LastSeen, Quorum, OtherNodeAlerts, NodePower, LinkAlerts],
        Symptom::HaRestart => &[HaStatus, LastSeen, TaskFailure, NodeCapacity, Quorum],
        Symptom::BackupFailed => &[TaskFailure, BackupTarget, DiskPools, NodeState],
        Symptom::StorageProblem => &[PoolState, TaskFailure, FiringAlerts, NodeState],
        Symptom::NetworkProblem => &[Networks, LinkAlerts, FiringAlerts, NodeState],
        Symptom::CapacityRunway => &[CapacityForecast, PoolState, FiringAlerts],
        Symptom::General => &[
            TaskFailure,
            NodeState,
            FiringAlerts,
            RecentFailures,
            PoolState,
        ],
    }
}

/// 증상 고르기에 드는 사실(대상 종류마다 쓰는 칸이 다르다)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SymptomFacts {
    /// 작업 대상: 그 작업의 op 종류(`vm-start` …)와 실패했는지
    pub task: Option<(String, bool)>,
    /// 경보 대상: 조건 종류(`node_offline` …). `task_failed`면 `task`도 채운다.
    pub alert: Option<String>,
    /// 노드 대상: 온라인인지
    pub node_online: Option<bool>,
    /// 노드 대상: 준비되지 않은 풀이 있는지
    pub node_pool_problem: bool,
    /// 노드 대상: 링크 경보가 있는지
    pub node_link_alert: bool,
    /// VM 대상: 창 안 작업들(op 종류, 실패했는지)
    pub vm_tasks: Vec<(String, bool)>,
    /// VM 대상: 지금 꺼져 있는지(`stopped`·`failed`)
    pub vm_stopped: bool,
    /// VM 대상: 상태가 `failed`인지
    pub vm_failed: bool,
    /// VM 대상: 켜 두기로 했는지(`power: on`)
    pub vm_wants_running: bool,
    /// VM 대상: 상태 오류가 켜기 실패(`failed to start: …` — 작업 없이 설정으로 켠 때도 남는다)인지
    pub vm_start_error: bool,
}

/// 작업 op 종류와 실패로 고른 증상(맞는 것이 없으면 None)
fn task_symptom(op: &str, failed: bool) -> Option<Symptom> {
    match op {
        "vm-ha-recover" => Some(Symptom::HaRestart),
        _ if !failed => None,
        "vm-start" => Some(Symptom::VmWontStart),
        "vm-migrate" | "vm-fleet-migrate" => Some(Symptom::MigrationFailed),
        "vm-backup" | "backup-copy" | "backup-replicate" | "backup-restore" => {
            Some(Symptom::BackupFailed)
        }
        "network-migrate" => Some(Symptom::NetworkProblem),
        _ if op.starts_with("volume-") || op.starts_with("snapshot-") => {
            Some(Symptom::StorageProblem)
        }
        _ => None,
    }
}

fn alert_symptom(condition: &str) -> Option<Symptom> {
    Some(match condition {
        "node_offline" | "node_power_off" | "node_unstable" => Symptom::NodeOffline,
        "vm_failed" => Symptom::VmStoppedUnexpectedly,
        "ha_recovery" | "ha_capacity_insufficient" => Symptom::HaRestart,
        "backup_job_failed" | "backup_verify_failed" | "backup_store_unavailable" => {
            Symptom::BackupFailed
        }
        "pool_usage"
        | "pool_lock_host_conflict"
        | "pool_path_down"
        | "node_fc_port_down"
        | "ceph_fs_down"
        | "ceph_fs_no_standby"
        | "s3_down"
        | "s3_gateway_down"
        | "bucket_nearly_full"
        | "share_nearly_full"
        | "share_failed"
        | "hw_disk_failing"
        | "hw_raid_degraded" => Symptom::StorageProblem,
        "node_link_down" | "bond_degraded" | "dhcp_failing" => Symptom::NetworkProblem,
        "capacity_runway" => Symptom::CapacityRunway,
        c if c.starts_with("sdn_") => Symptom::NetworkProblem,
        _ => return None,
    })
}

/// 증상 고르기(계획 138-3 표 — 앞의 조건이 먼저)
pub fn select_symptom(f: &SymptomFacts) -> Symptom {
    if let Some(s) = f.alert.as_deref().and_then(alert_symptom) {
        return s;
    }
    if let Some((op, failed)) = &f.task {
        return task_symptom(op, *failed).unwrap_or(Symptom::General);
    }
    if f.alert.is_some() {
        return Symptom::General;
    }
    if let Some(online) = f.node_online {
        return if !online {
            Symptom::NodeOffline
        } else if f.node_pool_problem {
            Symptom::StorageProblem
        } else if f.node_link_alert {
            Symptom::NetworkProblem
        } else {
            Symptom::General
        };
    }
    let has = |ops: &[&str], failed: bool| {
        f.vm_tasks
            .iter()
            .any(|(op, fail)| ops.contains(&op.as_str()) && (*fail || !failed))
    };
    if f.vm_stopped && (has(&["vm-start"], true) || f.vm_start_error) {
        return Symptom::VmWontStart;
    }
    if has(&["vm-migrate", "vm-fleet-migrate"], true) {
        return Symptom::MigrationFailed;
    }
    if has(&["vm-ha-recover"], false) {
        return Symptom::HaRestart;
    }
    if f.vm_failed || (f.vm_stopped && f.vm_wants_running) {
        return Symptom::VmStoppedUnexpectedly;
    }
    if has(
        &[
            "vm-backup",
            "backup-copy",
            "backup-replicate",
            "backup-restore",
        ],
        true,
    ) {
        return Symptom::BackupFailed;
    }
    Symptom::General
}

/// 원인 찾기 대상
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DiagnoseTarget {
    pub kind: DiagnoseKind,
    /// 대상 id(경보는 경보 키)
    pub id: String,
    pub name: String,
}

/// 보는 창(유닉스 ms, 둘 다 포함)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DiagnoseWindow {
    pub from: u64,
    pub to: u64,
}

impl DiagnoseWindow {
    /// `at` 앞뒤 [`WINDOW_MS`]
    pub fn around(at: u64) -> Self {
        Self {
            from: at.saturating_sub(WINDOW_MS),
            to: at.saturating_add(WINDOW_MS),
        }
    }

    pub fn contains(&self, at: u64) -> bool {
        (self.from..=self.to).contains(&at)
    }
}

/// 시간표 줄의 출처(웹 갈래: 경보·작업·변경(감사·설정)·노드·로그)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TimelineSource {
    Alert,
    Task,
    Audit,
    Config,
    NodeState,
    Log,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TimelineLevel {
    Error,
    Warning,
    Info,
}

/// 시간표 한 줄. 문구는 웹이 `title_code`·`params`로 만든다(`text`는 원문 — 로그 줄·작업 오류 첫 줄·감사 동작).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TimelineEntry {
    /// 유닉스 ms
    pub at: u64,
    pub source: TimelineSource,
    pub level: TimelineLevel,
    /// 문구 코드(`task_failed`·`alert_firing`·`config_changed` …)
    pub title_code: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub params: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub text: Option<String>,
    /// 웹 주소(작업 서랍·노드 로그 탭의 그 시각 …)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub href: Option<String>,
}

/// 점검 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DiagnoseCheckState {
    Ok,
    Problem,
    /// 읽지 못함(까닭은 `detail_code`·`text`)
    Unknown,
    /// 증상·대상에 맞지 않거나 권한이 없음
    Skipped,
}

/// 점검 하나의 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DiagnoseCheck {
    pub id: CheckId,
    /// 제목 문구 코드(지금은 `id`와 같다)
    pub title_code: String,
    pub state: DiagnoseCheckState,
    /// 한 줄 까닭 문구 코드(`node_offline`·`memory_short` …)
    pub detail_code: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub params: BTreeMap<String, String>,
    /// 원문(작업 오류 첫 줄 등)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub text: Option<String>,
    /// "보기" 링크(웹 주소)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub href: Option<String>,
    /// 찾은 문제가 생긴 때(유닉스 ms). 여럿이면 가장 이른 것, 기록이 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub at: Option<u64>,
    /// 사건 시각 앞뒤(`window`)의 기록을 봤다. 거짓이면 점검한 때(`checked_at`)의 상태를 봤다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub around_incident: bool,
}

impl DiagnoseCheck {
    pub fn new(id: CheckId, state: DiagnoseCheckState, detail_code: &str) -> Self {
        Self {
            id,
            title_code: id.as_str().to_string(),
            state,
            detail_code: detail_code.to_string(),
            params: BTreeMap::new(),
            text: None,
            href: None,
            at: None,
            around_incident: matches!(
                id,
                CheckId::TaskFailure | CheckId::RecentFailures | CheckId::OtherNodeAlerts
            ),
        }
    }

    pub fn at(mut self, at: Option<u64>) -> Self {
        self.at = at;
        self
    }

    pub fn param(mut self, key: &str, value: impl ToString) -> Self {
        self.params.insert(key.to_string(), value.to_string());
        self
    }

    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    pub fn href(mut self, href: impl Into<String>) -> Self {
        self.href = Some(href.into());
        self
    }
}

/// `GET /diagnose`의 답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Diagnosis {
    pub target: DiagnoseTarget,
    pub symptom: Symptom,
    /// 사건 시각(유닉스 ms). 대상에 사건이 없으면 `checked_at`과 같다.
    pub at: u64,
    /// 점검한 때(유닉스 ms). 진단은 물을 때마다 한 번 돌고, 결과를 저장하지 않는다.
    pub checked_at: u64,
    pub window: DiagnoseWindow,
    /// 이른 것부터
    pub timeline: Vec<TimelineEntry>,
    /// 점검 순서대로
    pub checks: Vec<DiagnoseCheck>,
    /// 대상이 경보면 그 규칙의 조건 종류(`node_metric`, `node_offline` …). 경보가 풀렸어도 원인·조치 글을 고를 수 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub condition: Option<String>,
    /// 대상에 지금 울리는 경보(점검 `firing_alerts`가 센 것). 대상이 경보면 그것이 맨 앞이다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub alerts: Vec<crate::alert::AlertView>,
    /// 읽지 못한 시간표 출처(`node_logs_rate_limited` …). 권한이 없어 노드 로그를 뺐으면 `node_logs_admin_only`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub notes: Vec<String>,
}

/// v7 UUID의 시각(유닉스 ms). 작업 id가 v7이라 시작 시각이 없는 작업의 만든 때로 쓴다.
pub fn uuid_time_ms(id: Uuid) -> Option<u64> {
    (id.get_version_num() == 7).then(|| {
        let b = id.as_bytes();
        b[..6]
            .iter()
            .fold(0u64, |acc, x| (acc << 8) | u64::from(*x))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(op: &str, failed: bool) -> SymptomFacts {
        SymptomFacts {
            task: Some((op.into(), failed)),
            ..Default::default()
        }
    }

    #[test]
    fn task_symptoms_follow_the_table() {
        for (op, failed, want) in [
            ("vm-start", true, Symptom::VmWontStart),
            ("vm-start", false, Symptom::General),
            ("vm-migrate", true, Symptom::MigrationFailed),
            ("vm-fleet-migrate", true, Symptom::MigrationFailed),
            ("vm-ha-recover", false, Symptom::HaRestart),
            ("vm-backup", true, Symptom::BackupFailed),
            ("backup-restore", true, Symptom::BackupFailed),
            ("volume-resize", true, Symptom::StorageProblem),
            ("snapshot-create", true, Symptom::StorageProblem),
            ("network-migrate", true, Symptom::NetworkProblem),
            ("node-upgrade", true, Symptom::General),
        ] {
            assert_eq!(select_symptom(&task(op, failed)), want, "{op} {failed}");
        }
    }

    #[test]
    fn alert_symptoms_follow_the_table() {
        for (condition, want) in [
            ("node_offline", Symptom::NodeOffline),
            ("node_power_off", Symptom::NodeOffline),
            ("vm_failed", Symptom::VmStoppedUnexpectedly),
            ("ha_recovery", Symptom::HaRestart),
            ("backup_job_failed", Symptom::BackupFailed),
            ("pool_usage", Symptom::StorageProblem),
            ("node_link_down", Symptom::NetworkProblem),
            ("sdn_central_down", Symptom::NetworkProblem),
            ("capacity_runway", Symptom::CapacityRunway),
            ("certificate_expiring", Symptom::General),
        ] {
            let f = SymptomFacts {
                alert: Some(condition.into()),
                ..Default::default()
            };
            assert_eq!(select_symptom(&f), want, "{condition}");
        }
        // 작업 실패 경보는 그 작업의 증상
        let f = SymptomFacts {
            alert: Some("task_failed".into()),
            task: Some(("vm-start".into(), true)),
            ..Default::default()
        };
        assert_eq!(select_symptom(&f), Symptom::VmWontStart);
    }

    #[test]
    fn node_and_vm_symptoms() {
        let node = |online, pool, link| SymptomFacts {
            node_online: Some(online),
            node_pool_problem: pool,
            node_link_alert: link,
            ..Default::default()
        };
        assert_eq!(
            select_symptom(&node(false, true, true)),
            Symptom::NodeOffline
        );
        assert_eq!(
            select_symptom(&node(true, true, true)),
            Symptom::StorageProblem
        );
        assert_eq!(
            select_symptom(&node(true, false, true)),
            Symptom::NetworkProblem
        );
        assert_eq!(select_symptom(&node(true, false, false)), Symptom::General);

        // 작업 없이(설정으로) 켜다 실패: 상태 오류만 남는다
        let start_error = SymptomFacts {
            vm_stopped: true,
            vm_failed: true,
            vm_wants_running: true,
            vm_start_error: true,
            ..Default::default()
        };
        assert_eq!(select_symptom(&start_error), Symptom::VmWontStart);

        let vm = |tasks: &[(&str, bool)], stopped, failed, wants| SymptomFacts {
            vm_tasks: tasks.iter().map(|(o, f)| (o.to_string(), *f)).collect(),
            vm_stopped: stopped,
            vm_failed: failed,
            vm_wants_running: wants,
            ..Default::default()
        };
        assert_eq!(
            select_symptom(&vm(&[("vm-start", true)], true, false, true)),
            Symptom::VmWontStart
        );
        // 켜기는 실패했지만 지금 돌고 있으면 켜지지 않음이 아니다
        assert_eq!(
            select_symptom(&vm(&[("vm-start", true)], false, false, true)),
            Symptom::General
        );
        assert_eq!(
            select_symptom(&vm(&[("vm-migrate", true)], false, false, true)),
            Symptom::MigrationFailed
        );
        assert_eq!(
            select_symptom(&vm(&[("vm-ha-recover", false)], false, false, true)),
            Symptom::HaRestart
        );
        assert_eq!(
            select_symptom(&vm(&[], true, true, false)),
            Symptom::VmStoppedUnexpectedly
        );
        assert_eq!(
            select_symptom(&vm(&[], true, false, true)),
            Symptom::VmStoppedUnexpectedly
        );
        assert_eq!(
            select_symptom(&vm(&[("vm-backup", true)], false, false, true)),
            Symptom::BackupFailed
        );
        assert_eq!(
            select_symptom(&vm(&[], true, false, false)),
            Symptom::General
        );
    }

    #[test]
    fn every_symptom_has_checks_without_repeats() {
        for s in [
            Symptom::VmWontStart,
            Symptom::VmStoppedUnexpectedly,
            Symptom::MigrationFailed,
            Symptom::NodeOffline,
            Symptom::HaRestart,
            Symptom::BackupFailed,
            Symptom::StorageProblem,
            Symptom::NetworkProblem,
            Symptom::CapacityRunway,
            Symptom::General,
        ] {
            let checks = checks_for(s);
            assert!(!checks.is_empty(), "{s:?}");
            let set: std::collections::HashSet<_> = checks.iter().collect();
            assert_eq!(set.len(), checks.len(), "{s:?}");
        }
        // 규칙이 없는 작업의 실패도 그 까닭부터 보인다
        assert_eq!(checks_for(Symptom::General)[0], CheckId::TaskFailure);
        // 켜지지 않음의 순서(설계 §3 ①~⑦)
        assert_eq!(
            checks_for(Symptom::VmWontStart)
                .iter()
                .map(|c| c.as_str())
                .collect::<Vec<_>>(),
            [
                "task_failure",
                "qemu_log",
                "node_capacity",
                "disk_pools",
                "networks",
                "node_state",
                "license"
            ]
        );
    }

    #[test]
    fn serde_names_match_as_str() {
        assert_eq!(
            serde_json::to_value(CheckId::OtherNodeAlerts).unwrap(),
            "other_node_alerts"
        );
        assert_eq!(
            serde_json::to_value(Symptom::VmStoppedUnexpectedly).unwrap(),
            Symptom::VmStoppedUnexpectedly.as_str()
        );
        assert_eq!(
            serde_json::to_value(TimelineSource::NodeState).unwrap(),
            "node_state"
        );
    }

    #[test]
    fn window_and_uuid_time() {
        let w = DiagnoseWindow::around(1_000_000_000);
        assert_eq!(w.to - w.from, 2 * WINDOW_MS);
        assert!(w.contains(1_000_000_000 + WINDOW_MS));
        assert!(!w.contains(1_000_000_000 + WINDOW_MS + 1));
        assert_eq!(DiagnoseWindow::around(5).from, 0);
        let id: Uuid = "0193c5d6-1e00-7000-8000-000000000000".parse().unwrap();
        assert_eq!(uuid_time_ms(id), Some(0x0193_c5d6_1e00));
        assert_eq!(uuid_time_ms(Uuid::nil()), None);
    }
}
