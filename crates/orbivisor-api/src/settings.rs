//! 클러스터 설정 `GET/PATCH /api/v1/settings`. 리소스가 없으면 기본값으로 보고 처음 PATCH가 만든다.
//! 구독 키 문자열은 API로 내보내지 않는다([`public`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::energy::CarbonSettings;
use orbivisor_types::history::HistorySettings;
use orbivisor_types::host_trust::{HostTrustMode, HostTrustSettings, check_exec_keys, check_pcrs};
use orbivisor_types::lockdown::{LockdownMode, LockdownSettings, check_exception_users};
use orbivisor_types::metering::MeteringSettings;
use orbivisor_types::node::{
    CPU_MODELS, FAST_HA, HA_PLACEMENT, HOST_TRUST, LOCKDOWN, METRICS_HISTORY, Node, NodeSpec,
    PLACEMENT, TWO_FACTOR,
};
use orbivisor_types::overcommit::{MemoryRiskAck, OvercommitError, OvercommitSettings};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::settings::{
    Channel, DEFAULT_DR_PARALLEL, DEFAULT_HA_START_CONCURRENCY, HaReserve, MAX_DR_PARALLEL,
    MAX_HA_RESERVE_NODES, MAX_HA_RESERVE_PERCENT, MAX_HA_START_CONCURRENCY,
    MAX_PLACEMENT_THRESHOLD, PlacementMode, PlacementPolicy, PlacementSettings, PrometheusSettings,
    SETTINGS_NAME, Settings, SettingsSpec, SettingsStatus, ShutdownPolicy, TelemetrySettings,
    VOTER_LIMITS,
};
use orbivisor_types::storage_balance::StorageBalanceSettings;
use orbivisor_types::subscription::SubscriptionState;
use orbivisor_types::version::TELEMETRY_URL;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::error::{ApiError, Json};
use crate::resources::if_match;
use crate::state::AppState;

/// 저장된 설정. 없으면 기본값을 담은 리소스(id는 nil UUID, revision 0)다.
pub fn current(cluster: &Cluster) -> Result<Settings, ClusterError> {
    Ok(cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .unwrap_or_else(|| Resource {
            id: Uuid::nil(),
            ..Resource::new(SETTINGS_NAME, SettingsSpec::default())
        }))
}

/// API로 내보내는 설정: 구독 키 문자열을 뺀다.
pub(crate) fn public(mut settings: Settings) -> Settings {
    settings.spec.subscription = None;
    settings.spec.licenses.clear();
    settings
}

/// 설정에서 바꿀 값. 주어진 필드만 바꾼다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub updates: Option<UpdateSettingsPatch>,
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub telemetry: Option<TelemetryPatch>,
    /// 쿠키 요청을 받는 다른 출처(`https://portal.example.com`) 전체. `[]`는 지워 같은 출처만 받는다.
    /// `https://`만 받는다(개발용 `http://localhost`·`127.0.0.1`·`[::1]`은 예외).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub web_origins: Option<Vec<String>>,
    /// 노드 API 인증서에 더할 이름(DNS 이름·IP) 전체. `[]`는 지워 노드 이름만 쓴다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub api_names: Option<Vec<String>>,
    /// 투표 멤버 상한: 3 또는 5(위트니스도 센다). 리더가 learner를 올리거나 투표 멤버를 learner로 내려 맞춘다.
    /// 투표 멤버는 늘 홀수다(노드 2대 이하면 상한과 상관없이 1 — 대기 노드가 넘겨받는다, 계획 142).
    #[serde(default)]
    #[schema(nullable = false, default, minimum = 3, maximum = 5)]
    pub voters: Option<u8>,
    /// 호스트가 꺼지는 중(재부팅·전원 끄기)일 때 노드가 HA VM을 다루는 방법. `conditional`(기본: 재부팅이면
    /// `freeze`, 끄기면 `failover`), `freeze`, `failover`, `migrate`. `systemctl stop`에는 쓰지 않는다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub shutdown_policy: Option<ShutdownPolicy>,
    /// HA 복구를 위해 비워 둘 용량: `{"nodes": N}`(메모리가 가장 큰 노드 N대, 1~8), `{"percent": P}`(1~90),
    /// `"none"`(예약 없음). HA VM을 켤 때 넘으면 409 `ha_capacity`다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub ha_reserve: Option<HaReservePatch>,
    /// HA 복구 때 대상 노드 하나에 한꺼번에 옮겨 켜는 VM 수(1~32, 기본 4)
    #[serde(default)]
    #[schema(nullable = false, default, minimum = 1, maximum = 32)]
    pub ha_start_concurrency: Option<u8>,
    /// 플랩 감지(계획 117): 창(`window_secs`, 60~86400) 안의 리스 끊김이 `count`(2~20) 이상이면 노드를 불안정으로 표시하고,
    /// `premigrate`면 그 노드의 HA VM을 미리 옮긴다. 통째로 둔다(기본값이면 지운다). 모든 노드가 `ha-flap`을 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub ha_flap: Option<orbivisor_types::settings::HaFlap>,
    /// 최적 배치: 점수 정책, 균형 조정기의 동작, 불균형 문턱. 준 값만 바꾼다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub placement: Option<PlacementPatch>,
    /// Prometheus 끝점(`GET /api/v1/metrics`). 모든 노드가 `metrics-history`를 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub prometheus: Option<PrometheusPatch>,
    /// 2단계 인증 정책(계획 62) 전체: 전역 역할(`roles`)·영역(`realms`, 로컬 사용자는 `local`)에 요구하고, 패스키의
    /// RP ID(`rp_id`)를 정한다. `{}`는 정책을 지운다. OIDC 영역은 400(IdP가 MFA를 맡는다). 모든 노드가
    /// `two-factor`를 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub two_factor: Option<orbivisor_types::two_factor::TwoFactorPolicy>,
    /// 게스트 CPU(계획 63): 클러스터 기준 모드·고정 기준·자동 플래그·숨김 목록. 준 칸만 바꾼다. 실행 중 VM은 다음 전원
    /// 껐다 켜기까지 그대로이고 응답의 `affected_running_vms`가 그 수다. 모든 노드가 `cpu-models`를 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub cpu: Option<crate::cpu::CpuSettingsPatch>,
    /// ACME(계획 73 §11.3): 포트 80 리스너의 https 리다이렉트·갱신 시각 흩뜨리기. 준 칸만 바꾼다. 모든 노드가 `acme`를
    /// 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub acme: Option<AcmeSettingsPatch>,
    /// 설정 이력 보존 한도(계획 73 §7.3): 리소스당 줄 수(10~1000)·나이(일, 7~3650)·전체 크기(MiB, 8~512). 준 칸만 바꾼다.
    /// 모든 노드가 `config-history`를 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub history: Option<HistorySettingsPatch>,
    /// DR 실행 하나가 동시에 진행하는 복원·시작 수(계획 76, 1~32, 기본 4). 새 실행부터 쓴다. 모든 노드가 `dr-plans`를
    /// 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default, minimum = 1, maximum = 32)]
    pub dr_max_parallel: Option<u8>,
    /// VM 사용량 계량(계획 87): 켜기·끄기와 보존(시간 칸 31~1100일, 날 합·사건 1~10년). 준 칸만 바꾼다. 끄면 그동안의
    /// 사용은 장부에 없다. 모든 노드가 `metering`을 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub metering: Option<MeteringSettingsPatch>,
    /// 오버커밋률(계획 86): `null`이면 한도 없는 옛 동작으로 되돌린다. 객체면 준 칸만 바꾼다(아직 없으면 추천값 ×4.0·×1.0에
    /// 얹는다) — `cpu_pct`(100~1600), `memory_pct`(50~150), `nodes`(노드 id → 덮어쓰기, `null`이면 그 노드의 덮어쓰기를
    /// 지움, 덮어쓰기의 칸이 `null`이면 그 칸을 지움). 범위 밖은 400 `invalid_overcommit`, 없는 노드·위트니스는 400.
    /// 메모리 비율이 어디서든 100을 넘으면 `acknowledge_memory_risk`가 있거나 이미 그만큼 확인했어야 한다(아니면 409
    /// `memory_risk_unacknowledged`). 모든 노드가 `overcommit`을 알아야 한다.
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<OvercommitPatch>, nullable, default)]
    pub overcommit: Option<Option<OvercommitPatch>>,
    /// 메모리 비율 ×1.0 초과의 위험(메모리를 되찾는 장치가 없어 실제로 넘치면 VM이 강제 종료될 수 있음)을 안다고
    /// 확인한다. 서버가 누가·언제·몇 %를 `overcommit.memory_ack`에 적고 감사에 남긴다.
    #[serde(default)]
    #[schema(default)]
    pub acknowledge_memory_risk: bool,
    /// 에너지(계획 93). 준 칸만 바꾼다. 모든 노드가 그 칸의 기능을 알아야 한다(`carbon`은 `power-metrics`, `dpm`은 `dpm`).
    /// `dpm`은 DPM 설정의 준 칸만 바꾸고(범위 밖 400), 모드를 `off`로 바꾸면 리더의 전원 관리자가 대기 노드를 모두 깨운다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub energy: Option<EnergyPatch>,
    /// GPU VM을 라이브로 옮길 수 없을 때(비우기·DPM·되돌아가기)의 클러스터 기본 정책(`block`·`restart`·`stop`, 계획 94).
    /// VM의 `gpu_policy`가 먼저다. `block`(기본)은 설정에서 지운다. 모든 노드가 `gpu-default-policy`를 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub gpu_policy: Option<orbivisor_types::gpu::GpuMovePolicy>,
    /// 메모리 회수(계획 188): 노드의 메모리가 모자랄 때 VM의 덜 쓰는 메모리를 되찾는다. 모든 노드가 `memory-reclaim`을 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub memory_reclaim: Option<orbivisor_types::reclaim::MemoryReclaimSettings>,
    /// 스토리지 균형(계획 192): 모드(`off`·`recommend`·`auto`), 사용률 문턱(50~95), 가득 차기 전에 볼 날 수(0~90), 서로
    /// 대신하는 풀의 묶음(`groups`, 전체를 바꾼다). 준 칸만 바꾼다. 모든 노드가 `storage-balance`를 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub storage_balance: Option<StorageBalancePatch>,
    /// 노드 OS 패치의 원본(계획 199): `source`에 준비된 ISO 볼륨의 이름이나 id를 주면 모든 노드가 저장소 대신 그 패치 파일을 쓰고, `""`이면
    /// 노드의 저장소로 돌아간다. 노드들은 곧 다시 확인한다. 클러스터 업그레이드가 도는 동안은 409 `upgrade_in_progress`, 모든 노드가
    /// `os-patching`을 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub os_patches: Option<OsPatchesPatch>,
    /// 역할마다 웹 화면의 메뉴에서 숨길 항목. 통째로 바꾼다(빈 값이면 모두 보인다). 권한은 바뀌지 않는다. `dashboard`와 관리자의
    /// `users`는 숨길 수 없다. 모든 노드가 기능 `role-menus`를 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub hidden_menus: Option<orbivisor_types::settings::HiddenMenus>,
    /// 잠금 모드(계획 104 §2) 전체: `mode`(`off`·`normal`·`strict`)와 SSH 예외 사용자(`exception_users`, 16개까지, `root`는
    /// 400). `strict`는 로컬 콘솔 로그인까지 막으므로 `confirm: "strict"`가 있어야 한다(없으면 400
    /// `confirmation_required`). `off`가 아니면 모든 노드가 `lockdown`을 알아야 한다(409 `feature_unavailable`).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub lockdown: Option<LockdownPatch>,
    /// 호스트 신뢰(계획 105 §3.5): `mode`(`off`·`audit`·`enforce`)와 quote에 넣을 PCR(`pcrs` — 0~23, 겹침 없이. 빼면 지금
    /// 값). PCR이 맞지 않으면 400. `off`가 아니면 위트니스 아닌 모든 노드가 `host-trust`를 알아야 한다(409
    /// `feature_unavailable`). `enforce`면 VM이 도는 노드가 모두 신뢰돼야 한다(아니면 400 `untrusted_nodes` —
    /// `details.nodes`에 노드·판정·까닭). `force: true`면 받는다(도는 VM은 그대로, 그 노드는 VM을 새로 받지 않는다).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub host_trust: Option<HostTrustPatch>,
    /// 이미지 라이브러리(계획 116): 이미지 저장소 풀(`pool` — 있는 풀 이름, `""`는 지움)·폐쇄망(`offline`). 준 칸만 바꾼다.
    /// 없는 풀은 400. 모든 노드가 `image-library`를 알아야 한다(409 `cluster_upgrading`).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub images: Option<ImageSettingsPatch>,
    /// 라이브 마이그레이션 입장 제어(계획 118) 전체: 이동망 CIDR, 링크 속도, 노드당 보내기·받기 수, 클러스터 동시 수, 대역폭
    /// 비율. 값이 맞지 않으면 400, 모든 노드가 `cluster-upgrade`를 알아야 한다(409 `cluster_upgrading`). 모두 기본이면 지운다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub migration: Option<orbivisor_types::admission::MigrationSettings>,
    /// API 토큰 정책(계획 122 §1) 전체: `max_days`(1~3650), `allow_no_expiry`, `rotation_max_days`(0~3650, 0은 제한 없음).
    /// 범위 밖은 400, 모든 노드가 `api-token-policy`를 알아야 한다(409 `cluster_upgrading`). 모두 기본이면 지운다. 이미 있는
    /// 토큰은 바꾸지 않는다(새로 만들 때·교체할 때 걸린다).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub api_tokens: Option<orbivisor_types::settings::ApiTokenPolicy>,
    /// 비밀번호 정책(계획 127) 전체: `min_length`(8~128)·`min_classes`(1~4)·`history`(0~24)·`max_age_days`(0~3650)·
    /// `lockout_threshold`(0, 3~100)·`lockout_minutes`(0~1440). 범위 밖은 400, 모든 노드가 `login-policy`를 알아야 한다(409
    /// `cluster_upgrading`). 모두 기본이면 지운다. 이미 정한 비밀번호는 바꾸지 않는다(새로 정할 때 걸린다).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub passwords: Option<orbivisor_types::settings::PasswordPolicy>,
    /// 세션 정책(계획 127) 전체: `idle_minutes`(0 = 끔, 5~1440). 범위 밖은 400, 모든 노드가 `login-policy`를 알아야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub sessions: Option<orbivisor_types::settings::SessionPolicy>,
    /// 로그인 경고문(계획 127): `null`이면 지운다. 객체면 통째로 바꾼다(`text` 최대 2000자·제어 문자는 줄바꿈·탭만,
    /// `require_ack`, `nodes`). 모든 노드가 `login-policy`를 알아야 한다.
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<orbivisor_types::settings::LoginNotice>, nullable, default)]
    pub login_notice: Option<Option<orbivisor_types::settings::LoginNotice>>,
    /// 감사 기록(계획 151)에서 바꿀 것. 모든 노드가 `audit-hardening`을 알아야 한다(409 `cluster_upgrading`).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub audit: Option<AuditSettingsPatch>,
}

/// 감사 기록 설정에서 바꿀 것(계획 151)
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AuditSettingsPatch {
    /// 노드가 감사 로그를 쓰지 못할 때: `continue`(계속) 또는 `block`(그 노드의 감사에 남는 요청을 503 `audit_unavailable`로
    /// 거절). 지금 쓰지 못하거나 감사 로그를 끈 노드가 있으면 `block`은 409 `audit_not_ready`다. 막힌 노드에서도
    /// `{"audit":{"on_failure":"continue"}}`만 담은 요청은 받는다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub on_failure: Option<orbivisor_types::settings::AuditOnFailure>,
    /// 감사 기록을 남기는 기간(일, 90~3650). 한 번 정하면 없앨 수 없다(`null`은 400).
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<u32>, nullable = false, default, minimum = 90, maximum = 3650)]
    pub retention_days: Option<Option<u32>>,
}

/// 보존 기간은 범위 안의 수여야 한다. 짧게 하거나 없애 최근 증거를 지우는 길을 막는다.
fn check_audit_retention(days: Option<u32>) -> Result<(), ApiError> {
    use orbivisor_types::settings::{MAX_AUDIT_RETENTION_DAYS, MIN_AUDIT_RETENTION_DAYS};
    match days {
        Some(MIN_AUDIT_RETENTION_DAYS..=MAX_AUDIT_RETENTION_DAYS) => Ok(()),
        Some(_) => Err(ApiError::bad_request(format!(
            "audit.retention_days must be between {MIN_AUDIT_RETENTION_DAYS} and {MAX_AUDIT_RETENTION_DAYS}"
        ))),
        None => Err(ApiError::bad_request(
            "audit.retention_days cannot be removed; give a number of days",
        )),
    }
}

/// `block`으로 막힌 노드에서도 받는 단 하나의 바꿈: 본문이 정확히 `{"audit":{"on_failure":"continue"}}`인 `PATCH /settings`.
/// 이것이 없으면 모든 노드가 쓰지 못할 때 설정을 되돌릴 길이 없다.
pub(crate) fn is_audit_unblock(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .is_ok_and(|v| v == serde_json::json!({ "audit": { "on_failure": "continue" } }))
}

/// `block`을 켜기 전에 모든 노드가 감사 로그를 쓰고 있는지 본다.
fn check_audit_ready(cluster: &Cluster) -> Result<(), ApiError> {
    let mut bad: Vec<String> = cluster
        .list::<orbivisor_types::node::NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| !n.spec.witness)
        .filter(|n| n.status.audit.as_ref().is_none_or(|a| a.failing.is_some()))
        .map(|n| n.name)
        .collect();
    if bad.is_empty() {
        return Ok(());
    }
    bad.sort();
    Err(ApiError::conflict(
        "audit_not_ready",
        format!(
            "these nodes are not writing an audit log, so blocking would refuse their requests at once: {}",
            bad.join(", ")
        ),
    ))
}

/// 이미지 라이브러리 설정에서 바꿀 것(계획 116)
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageSettingsPatch {
    /// 이미지 저장소 풀 이름. `""`이면 지운다(화면이 추천 차례로 고른다).
    #[serde(default)]
    #[schema(nullable = false)]
    pub pool: Option<String>,
    /// 폐쇄망이면 참(인터넷 카탈로그를 감춘다)
    #[serde(default)]
    #[schema(nullable = false)]
    pub offline: Option<bool>,
}

/// 호스트 신뢰에서 바꿀 것(계획 105)
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HostTrustPatch {
    pub mode: HostTrustMode,
    /// quote에 넣을 PCR. 빼면 지금 값 그대로다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub pcrs: Option<Vec<u8>>,
    /// 신뢰할 TPM 제조사 CA(PEM 묶음, 계획 168). 빈 글이면 지우고, 빼면 지금 값 그대로다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub tpm_ca_pem: Option<String>,
    /// 제조사가 확인된 TPM만 승인한다(CA가 있어야 켠다). 빼면 지금 값 그대로다. 이미 승인한 노드는 그대로다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub require_tpm_cert: Option<bool>,
    /// 실행 파일 감시(계획 170)가 믿는 RPM 서명 키의 지문. 빈 목록이면 감시를 끄고, 빼면 지금 값 그대로다. 켜면 노드가 커널에 IMA 측정
    /// 규칙을 쓰고, 그 규칙은 감시를 꺼도 노드를 다시 켤 때까지 남는다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub exec_watch_keys: Option<Vec<String>>,
    /// `enforce`로 바꿀 때 신뢰되지 않은 노드에 VM이 돌아도, `off`로 바꿀 때 신뢰된 노드를 요구하는 VM이 있어도(그 VM은 켜지지 않는다)
    /// 받는다.
    #[serde(default)]
    #[schema(default)]
    pub force: bool,
}

impl HostTrustPatch {
    /// `now`에 이 바꾸기를 더한 설정(뺀 칸은 지금 값)
    fn apply(&self, now: HostTrustSettings) -> HostTrustSettings {
        HostTrustSettings {
            mode: self.mode,
            pcrs: self.pcrs.clone().unwrap_or(now.pcrs),
            tpm_ca_pem: match &self.tpm_ca_pem {
                Some(pem) => Some(pem.trim().to_string()).filter(|p| !p.is_empty()),
                None => now.tpm_ca_pem,
            },
            require_tpm_cert: self.require_tpm_cert.unwrap_or(now.require_tpm_cert),
            exec_watch_keys: (self.exec_watch_keys.clone()).unwrap_or(now.exec_watch_keys),
        }
    }
}

/// TPM 제조사 확인(계획 168)의 설정: CA 묶음(400), CA 없이 필수(400), 위트니스까지 모든 노드의 기능 `tpm-identity`(409).
fn check_tpm_policy(cluster: &Cluster, patch: &HostTrustPatch) -> Result<(), ApiError> {
    let next = patch.apply(current(cluster)?.spec.host_trust());
    if let Some(pem) = patch.tpm_ca_pem.as_ref().and(next.tpm_ca_pem.as_ref()) {
        crate::tpm_cert::parse_ca_pem(pem)
            .map_err(|e| ApiError::bad_request(format!("host_trust.tpm_ca_pem: {e}")))?;
    }
    if next.require_tpm_cert && next.tpm_ca_pem.is_none() {
        return Err(ApiError::bad_request(
            "host_trust.require_tpm_cert needs at least one TPM manufacturer CA (tpm_ca_pem)",
        ));
    }
    if next.require_tpm_cert || next.tpm_ca_pem.is_some() {
        crate::host_trust::require_tpm_identity(cluster)?;
    }
    Ok(())
}

/// 호스트 신뢰 바꾸기를 검사한다: PCR(400), `off`가 아니면 위트니스 아닌 모든 노드의 기능 `host-trust`(409), `enforce`면
/// VM이 도는 노드의 판정(400 `untrusted_nodes`, `force`면 넘김).
fn check_host_trust(cluster: &Cluster, patch: &HostTrustPatch) -> Result<(), ApiError> {
    if let Some(pcrs) = &patch.pcrs {
        check_pcrs(pcrs).map_err(|e| ApiError::bad_request(format!("host_trust.pcrs: {e}")))?;
    }
    check_tpm_policy(cluster, patch)?;
    if let Some(keys) = &patch.exec_watch_keys {
        check_exec_keys(keys)
            .map_err(|e| ApiError::bad_request(format!("host_trust.exec_watch_keys: {e}")))?;
        if !keys.is_empty() {
            crate::host_trust::require_exec_watch(cluster)?;
        }
    }
    if patch.mode == HostTrustMode::Off {
        return crate::trust_placement::refuse_off(cluster, patch.force);
    }
    let nodes = cluster.list::<NodeSpec>()?.1;
    // 옛 노드는 challenge에 답하지 못한다(위트니스는 VM을 돌리지 않아 보지 않는다).
    let mut old: Vec<&str> = nodes
        .iter()
        .filter(|n| !n.spec.witness && !n.status.features.iter().any(|f| f == HOST_TRUST))
        .map(|n| n.name.as_str())
        .collect();
    if !old.is_empty() {
        old.sort();
        return Err(ApiError::conflict(
            "feature_unavailable",
            format!(
                "some nodes do not support host trust yet ({}); upgrade them first",
                old.join(", ")
            ),
        ));
    }
    if patch.mode != HostTrustMode::Enforce || patch.force {
        return Ok(());
    }
    let untrusted = crate::host_trust::untrusted_nodes(cluster, HostTrustMode::Enforce, &nodes)?;
    let (_, vms) = cluster.list::<orbivisor_types::vm::VmSpec>()?;
    let busy: Vec<&Node> = nodes
        .iter()
        .filter(|n| untrusted.contains_key(&n.id))
        .filter(|n| {
            vms.iter().any(|v| {
                v.status.node == Some(n.id)
                    && matches!(
                        v.status.phase,
                        orbivisor_types::vm::VmPhase::Running
                            | orbivisor_types::vm::VmPhase::Starting
                            | orbivisor_types::vm::VmPhase::Migrating
                    )
            })
        })
        .collect();
    if busy.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = busy.iter().map(|n| n.name.as_str()).collect();
    let mut e = ApiError::bad_request(format!(
        "VMs run on nodes that are not trusted ({}); they would keep running but these nodes would take no new VMs. \
         Approve the nodes first (node trust approve) or use force",
        names.join(", ")
    ))
    .with_code("untrusted_nodes");
    e.details = Some(serde_json::json!({
        "nodes": busy
            .iter()
            .map(|n| serde_json::json!({ "name": n.name, "reason": untrusted[&n.id] }))
            .collect::<Vec<_>>()
    }));
    Err(e)
}

/// 잠금 모드에서 바꿀 것(계획 104): 준 값 전체로 바꾼다.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LockdownPatch {
    pub mode: LockdownMode,
    #[serde(default)]
    #[schema(default)]
    pub exception_users: Vec<String>,
    /// `mode`가 `strict`일 때 `"strict"`로 확인한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub confirm: Option<String>,
}

/// 잠금 모드 바꾸기를 검사한다: 예외 사용자(400), `strict` 확인(400), `off`가 아니면 모든 노드의 기능 `lockdown`(409).
fn check_lockdown(cluster: &Cluster, patch: &LockdownPatch) -> Result<(), ApiError> {
    check_exception_users(&patch.exception_users).map_err(ApiError::bad_request)?;
    if patch.mode == LockdownMode::Strict && patch.confirm.as_deref() != Some("strict") {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "confirmation_required",
            "strict lockdown also blocks local console logins; confirm it with \"confirm\": \"strict\" (recovery then needs the boot loader's rescue mode)",
        ));
    }
    if patch.mode == LockdownMode::Off {
        return Ok(());
    }
    // 옛 노드는 설정의 `lockdown`을 풀지 못하고 따르지도 않는다.
    let old = crate::cluster::missing_feature(cluster, LOCKDOWN)?;
    if !old.is_empty() {
        return Err(ApiError::conflict(
            "feature_unavailable",
            format!(
                "some nodes do not support lockdown yet ({}); upgrade them first",
                old.join(", ")
            ),
        ));
    }
    Ok(())
}

/// 에너지 설정에서 바꿀 것(계획 93)
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EnergyPatch {
    /// 탄소(계획 93-2) 전체: 기본 강도(g CO2e/kWh, 0~2000)·시간대(IANA)·주간 일정(64줄까지, 겹치면 뒤가 이김)·PUE(1.0~3.0).
    /// `null`이면 지운다(탄소는 모름). 바꾸면 앞으로의 기록부터 그 강도다(지난 기록은 `GET /energy/history?recompute=current`로
    /// 다시 본다). 맞지 않으면 400이다.
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<CarbonSettings>, nullable, default)]
    pub carbon: Option<Option<CarbonSettings>>,
    /// DPM 설정(`orbivisor_types::dpm::DpmSettings`)의 준 칸(예: `{"mode": "auto", "target_low_pct": 40}`). 기본값으로 돌아간
    /// 칸은 쓰지 않는다.
    #[serde(default)]
    #[schema(value_type = Option<Object>, nullable = false, default)]
    pub dpm: Option<serde_json::Map<String, serde_json::Value>>,
}

/// 감사 설명: `settings energy carbon 424 g/kWh tz=Asia/Seoul schedule=2 pue=1.4` 또는 `settings energy carbon off`
fn carbon_note(c: Option<&CarbonSettings>) -> String {
    match c {
        None => "settings energy carbon off".to_string(),
        Some(c) => format!(
            "settings energy carbon {} g/kWh tz={} schedule={} pue={}",
            c.intensity_g_per_kwh,
            if c.timezone.is_empty() {
                "UTC"
            } else {
                &c.timezone
            },
            c.schedule.len(),
            c.pue()
        ),
    }
}

/// 오버커밋률에서 바꿀 값(계획 86)
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OvercommitPatch {
    #[serde(default)]
    #[schema(nullable = false, minimum = 100, maximum = 1600)]
    pub cpu_pct: Option<u16>,
    #[serde(default)]
    #[schema(nullable = false, minimum = 50, maximum = 150)]
    pub memory_pct: Option<u16>,
    /// 노드 id → 덮어쓰기. 준 노드만 바꾼다. `null`이나 두 칸 모두 `null`인 덮어쓰기는 그 노드의 덮어쓰기를 지운다.
    #[serde(default)]
    #[schema(value_type = BTreeMap<String, NodeOvercommitPatch>, nullable = false, default)]
    pub nodes: BTreeMap<Uuid, Option<NodeOvercommitPatch>>,
}

/// 노드 하나의 덮어쓰기에서 바꿀 값. `null`인 칸은 지운다(클러스터 값을 따름), 없는 칸은 그대로.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeOvercommitPatch {
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<u16>, nullable, default, minimum = 100, maximum = 1600)]
    pub cpu_pct: Option<Option<u16>>,
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<u16>, nullable, default, minimum = 50, maximum = 150)]
    pub memory_pct: Option<Option<u16>>,
}

impl OvercommitPatch {
    /// 준 값만 `current`(없으면 추천값)에 합친다. 덮어쓰기가 모두 비면 그 노드 항목을 지운다.
    fn apply(&self, current: Option<&OvercommitSettings>) -> OvercommitSettings {
        let mut next = current.cloned().unwrap_or_default();
        if let Some(p) = self.cpu_pct {
            next.cpu_pct = p;
        }
        if let Some(p) = self.memory_pct {
            next.memory_pct = p;
        }
        for (id, patch) in &self.nodes {
            let Some(patch) = patch else {
                next.nodes.remove(id);
                continue;
            };
            let entry = next.nodes.entry(*id).or_default();
            if let Some(p) = patch.cpu_pct {
                entry.cpu_pct = p;
            }
            if let Some(p) = patch.memory_pct {
                entry.memory_pct = p;
            }
            if entry.is_empty() {
                next.nodes.remove(id);
            }
        }
        next
    }
}

/// 오버커밋 설정 `next`의 메모리 위험 확인을 정한다(설계 §4.3): 모든 메모리 %가 100 이하이면 지우고, 요청이 확인했으면
/// 새로 적고(`by`·지금·가장 큰 %), 이미 있는 확인이 그만큼을 덮으면 그대로 두며, 아니면 409 `memory_risk_unacknowledged`.
/// 새로 적었으면 true다. 이미 있는 확인이 덮으면 확인을 다시 보내도 새로 적지 않는다(리뷰 M9 — 메모리를 올리지 않은
/// 바꿈이 누가·언제를 덮어쓰지 않게).
fn settle_memory_ack(
    next: &mut OvercommitSettings,
    previous: Option<&OvercommitSettings>,
    acknowledged: bool,
    by: &str,
) -> Result<bool, ApiError> {
    let max = next.max_memory_pct();
    if max <= 100 {
        next.memory_ack = None;
        return Ok(false);
    }
    if let Some(ack) = previous
        .and_then(|p| p.memory_ack.clone())
        .filter(|a| a.max_pct >= max)
    {
        next.memory_ack = Some(ack);
        return Ok(false);
    }
    if acknowledged {
        next.memory_ack = Some(MemoryRiskAck {
            by: by.to_string(),
            at: crate::auth::unix_now(),
            max_pct: max,
        });
        return Ok(true);
    }
    Err(ApiError::conflict(
        "memory_risk_unacknowledged",
        format!(
            "a memory ratio of {} needs acknowledge_memory_risk: this build cannot take memory back from VMs (free page reporting returns only what guests free, KSM is off by default), so if VMs really use more than the node has, the kernel kills VMs",
            orbivisor_types::overcommit::ratio_text(max)
        ),
    ))
}

/// 오버커밋 설정을 검증한다(400 `invalid_overcommit`).
pub(crate) fn check_overcommit(next: &OvercommitSettings, nodes: &[Node]) -> Result<(), ApiError> {
    next.validate(nodes).map_err(|e| match e {
        OvercommitError::Range(m) => {
            ApiError::new(StatusCode::BAD_REQUEST, "invalid_overcommit", m)
        }
        OvercommitError::Node(m) => ApiError::bad_request(m),
    })
}

/// 감사 설명: `overcommit cpu ×4.0 memory ×1.0 nodes=1` 또는 `overcommit off`
fn overcommit_note(next: Option<&OvercommitSettings>) -> String {
    use orbivisor_types::overcommit::ratio_text;
    match next {
        None => "settings overcommit off".to_string(),
        Some(s) => format!(
            "settings overcommit cpu {} memory {} nodes={}",
            ratio_text(s.cpu_pct),
            ratio_text(s.memory_pct),
            s.nodes.len()
        ),
    }
}

/// 지운 노드의 덮어쓰기를 걷어 낸다(`nodes`에 없는 id).
fn drop_gone_nodes(spec: &mut SettingsSpec, nodes: &[Node]) {
    if let Some(o) = spec.overcommit.as_mut() {
        drop_gone_overrides(o, nodes);
    }
}

/// 지운 노드(`nodes`에 없는 id)의 덮어쓰기를 뺀다 — 미리 보기가 지금 설정에 남은 낡은 항목으로 400을 내지 않게(리뷰 M3).
pub(crate) fn drop_gone_overrides(o: &mut OvercommitSettings, nodes: &[Node]) {
    o.nodes.retain(|id, _| nodes.iter().any(|n| n.id == *id));
}

/// 노드를 지우면 그 노드의 오버커밋 덮어쓰기를 지운다(`DELETE /nodes/{key}`). 없으면 쓰지 않는다.
pub(crate) async fn forget_overcommit_node(cluster: &Cluster, node: Uuid) -> Result<(), ApiError> {
    let has = current(cluster)?
        .spec
        .overcommit
        .is_some_and(|o| o.nodes.contains_key(&node));
    if has {
        write(cluster, None, |spec| {
            if let Some(o) = spec.overcommit.as_mut() {
                o.nodes.remove(&node);
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

/// 계량 설정에서 바꿀 값
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MeteringSettingsPatch {
    #[serde(default)]
    #[schema(nullable = false)]
    pub enabled: Option<bool>,
    #[serde(default)]
    #[schema(nullable = false, minimum = 31, maximum = 1100)]
    pub hourly_retention_days: Option<u32>,
    #[serde(default)]
    #[schema(nullable = false, minimum = 1, maximum = 10)]
    pub retention_years: Option<u32>,
}

impl MeteringSettingsPatch {
    /// 준 값만 `current`에 합친다.
    fn apply(&self, mut current: MeteringSettings) -> MeteringSettings {
        if let Some(v) = self.enabled {
            current.enabled = v;
        }
        if let Some(n) = self.hourly_retention_days {
            current.hourly_retention_days = n;
        }
        if let Some(n) = self.retention_years {
            current.retention_years = n;
        }
        current
    }
}

/// 설정 이력 보존 한도에서 바꿀 값
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HistorySettingsPatch {
    #[serde(default)]
    #[schema(nullable = false, minimum = 10, maximum = 1000)]
    pub max_per_resource: Option<u32>,
    #[serde(default)]
    #[schema(nullable = false, minimum = 7, maximum = 3650)]
    pub max_age_days: Option<u32>,
    #[serde(default)]
    #[schema(nullable = false, minimum = 8, maximum = 512)]
    pub max_total_mib: Option<u32>,
}

impl HistorySettingsPatch {
    /// 준 값만 `current`에 합친다.
    fn apply(&self, mut current: HistorySettings) -> HistorySettings {
        if let Some(n) = self.max_per_resource {
            current.max_per_resource = n;
        }
        if let Some(n) = self.max_age_days {
            current.max_age_days = n;
        }
        if let Some(n) = self.max_total_mib {
            current.max_total_mib = n;
        }
        current
    }
}

/// ACME 동작에서 바꿀 값
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AcmeSettingsPatch {
    #[serde(default)]
    #[schema(nullable = false)]
    pub http_redirect: Option<bool>,
    #[serde(default)]
    #[schema(nullable = false)]
    pub renew_jitter: Option<bool>,
}

/// `PATCH /settings`의 응답: 저장한 설정과, `cpu`를 바꿨으면 다음 전원 껐다 켜기에 CPU가 바뀌는 실행 중 VM 수
#[derive(Debug, Serialize)]
pub struct SettingsPatched {
    #[serde(flatten)]
    pub settings: Settings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affected_running_vms: Option<u32>,
}

// 제네릭 리소스를 펼친 모양은 derive가 이름을 잘못 잇는다(다른 `Resource`를 가리킴). 손으로 allOf로 적는다.
impl utoipa::PartialSchema for SettingsPatched {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        use utoipa::openapi::schema::{AllOfBuilder, ObjectBuilder, Type};
        let extra = ObjectBuilder::new().property(
            "affected_running_vms",
            ObjectBuilder::new()
                .schema_type(Type::Integer)
                .format(Some(utoipa::openapi::SchemaFormat::KnownFormat(
                    utoipa::openapi::KnownFormat::Int32,
                )))
                .minimum(Some(0))
                .description(Some(
                    "running VMs whose CPU changes at their next power cycle (only when cpu was given)",
                )),
        );
        AllOfBuilder::new()
            .item(<Resource<SettingsSpec, SettingsStatus> as utoipa::PartialSchema>::schema())
            .item(extra)
            .into()
    }
}

impl ToSchema for SettingsPatched {}

/// Prometheus 끝점에서 바꿀 값
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PrometheusPatch {
    /// 켜면 각 노드가 `GET /api/v1/metrics`로 지표를 내보낸다(Node·Vm 읽기 권한 토큰). 끄면 404다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub enabled: Option<bool>,
}

/// 최적 배치에서 바꿀 값
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlacementPatch {
    /// `balance`(고르게, 기본)나 `pack`(적은 노드에 모음)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub policy: Option<PlacementPolicy>,
    /// 균형 조정기: `off`, `recommend`(추천만, 기본), `auto`(스스로 옮김)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub mode: Option<PlacementMode>,
    /// 불균형 문턱(백분율 1~50, 기본 15)
    #[serde(default)]
    #[schema(nullable = false, default, minimum = 1, maximum = 50)]
    pub threshold: Option<u8>,
}

impl PlacementPatch {
    /// 준 값만 `current`에 합친다.
    fn apply(&self, mut current: PlacementSettings) -> PlacementSettings {
        if let Some(policy) = self.policy {
            current.policy = policy;
        }
        if let Some(mode) = self.mode {
            current.mode = mode;
        }
        if let Some(threshold) = self.threshold {
            current.threshold = threshold;
        }
        current
    }
}

/// 스토리지 균형에서 바꿀 값(계획 192)
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StorageBalancePatch {
    /// `off`, `recommend`(추천만, 기본), `auto`(스스로 옮김)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub mode: Option<PlacementMode>,
    /// 풀 사용률이 이것(%) 이상이면 옮길 디스크를 찾는다.
    #[serde(default)]
    #[schema(nullable = false, default, minimum = 50, maximum = 95)]
    pub threshold: Option<u8>,
    /// 풀이 이 날 수 안에 가득 찰 것 같으면 옮길 디스크를 찾는다. 0이면 사용률만 본다.
    #[serde(default)]
    #[schema(nullable = false, default, minimum = 0, maximum = 90)]
    pub days: Option<u8>,
    /// 서로 대신하는 풀의 묶음 전체
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub groups: Option<Vec<orbivisor_types::storage_balance::StorageBalanceGroup>>,
}

impl StorageBalancePatch {
    fn apply(&self, mut current: StorageBalanceSettings) -> StorageBalanceSettings {
        if let Some(mode) = self.mode {
            current.mode = mode;
        }
        if let Some(threshold) = self.threshold {
            current.threshold = threshold;
        }
        if let Some(days) = self.days {
            current.days = days;
        }
        if let Some(groups) = &self.groups {
            current.groups.clone_from(groups);
        }
        current
    }
}

/// 노드 OS 패치의 원본 바꾸기
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OsPatchesPatch {
    /// ISO 볼륨의 이름이나 id. `""`이면 노드의 저장소
    pub source: String,
}

/// 고른 패치 파일의 볼륨 id. 준비된 ISO가 아니면 400, 업그레이드가 도는 동안은 409(노드마다 다른 패치가 깔리지 않게)
fn check_os_patches(
    cluster: &Cluster,
    patch: &OsPatchesPatch,
) -> Result<Option<uuid::Uuid>, ApiError> {
    use orbivisor_types::storage::{VolumeContent, VolumePhase, VolumeSpec};
    crate::cluster::require_feature(cluster, orbivisor_types::node::OS_PATCHING)?;
    let (_, upgrades) = cluster.list::<orbivisor_types::upgrade::ClusterUpgradeSpec>()?;
    if let Some(u) = upgrades.iter().find(|u| u.status.state.is_active()) {
        return Err(ApiError::conflict(
            "upgrade_in_progress",
            format!(
                "cluster upgrade {:?} is running; change the patch file when it ends",
                u.name
            ),
        ));
    }
    let key = patch.source.trim();
    if key.is_empty() {
        return Ok(None);
    }
    let volume = crate::resources::lookup::<VolumeSpec>(cluster, key)?;
    if volume.spec.content != VolumeContent::Iso || volume.status.phase != VolumePhase::Ready {
        return Err(ApiError::bad_request(format!(
            "os_patches.source: volume {:?} is not a ready ISO image",
            volume.name
        )));
    }
    Ok(Some(volume.id))
}

/// 옛 노드는 설정 `storage_balance`를 풀지 못한다(검증보다 먼저). 새로 넣는 풀은 있어야 한다 — 묶은 뒤 지운 풀은 그대로 두어
/// 다른 칸이나 묶음을 바꿀 수 있게 한다.
fn check_storage_balance(cluster: &Cluster, patch: &StorageBalancePatch) -> Result<(), ApiError> {
    crate::cluster::require_feature(cluster, orbivisor_types::node::STORAGE_BALANCE)?;
    let before = current(cluster)?.spec.storage_balance();
    patch
        .apply(before.clone())
        .check()
        .map_err(ApiError::bad_request)?;
    let known: Vec<&String> = before.groups.iter().flat_map(|g| &g.pools).collect();
    for pool in patch.groups.iter().flatten().flat_map(|g| &g.pools) {
        if !known.contains(&pool)
            && cluster
                .get_by_name::<orbivisor_types::storage::StoragePoolSpec>(pool)?
                .is_none()
        {
            return Err(ApiError::bad_request(format!(
                "storage_balance.groups: storage pool {pool:?} does not exist"
            )));
        }
    }
    Ok(())
}

/// HA 용량 예약 바꾸기: `"none"`이나 예약
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum HaReservePatch {
    Off(HaReserveOff),
    Set(HaReserve),
}

/// 예약을 지운다.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum HaReserveOff {
    None,
}

/// API 이름은 이만큼까지 둔다.
const MAX_API_NAMES: usize = 32;

/// API 이름(DNS 이름이나 IP)을 비교할 모양으로 바꾼다: IP는 표준 표기, 이름은 소문자. 와일드카드·포트·
/// 숫자만 있는 이름은 None.
pub(crate) fn normalize_api_name(name: &str) -> Option<String> {
    if let Ok(ip) = name.parse::<std::net::IpAddr>() {
        return Some(ip.to_string());
    }
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix('.').unwrap_or(&name);
    let label_ok = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    // 숫자로만 된 끝 라벨은 IP로 잘못 쓴 것이다(`10.0.0`).
    let ok = name.len() <= 253
        && name.split('.').all(label_ok)
        && !name.rsplit('.').next()?.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| name.to_string())
}

/// API 이름 목록을 검사하고 비교할 모양으로 바꾼다(겹친 것은 하나로).
fn api_names(names: &[String]) -> Result<Vec<String>, ApiError> {
    if names.len() > MAX_API_NAMES {
        return Err(ApiError::bad_request(format!(
            "api_names can have at most {MAX_API_NAMES} names"
        )));
    }
    let mut out = Vec::new();
    for name in names {
        let normalized = normalize_api_name(name).ok_or_else(|| {
            ApiError::bad_request(format!(
                "api_names: {name:?} is not a DNS name or an IP address"
            ))
        })?;
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    Ok(out)
}

/// 허용 출처는 이만큼까지 둔다.
const MAX_WEB_ORIGINS: usize = 32;

/// 출처(`scheme://host[:port]`)를 비교할 모양으로 바꾼다: 소문자로, 기본 포트(443·80)는 뺀다(브라우저의
/// `Origin`처럼). http(s)가 아니거나 경로·사용자 정보가 있으면 None.
pub(crate) fn normalize_origin(origin: &str) -> Option<String> {
    let lower = origin.to_ascii_lowercase();
    let (scheme, authority) = lower.split_once("://")?;
    let default_port = match scheme {
        "https" => ":443",
        "http" => ":80",
        _ => return None,
    };
    if authority.contains(['/', '?', '#', '@']) {
        return None;
    }
    let parsed: axum::http::uri::Authority = authority.parse().ok()?;
    if parsed.host().is_empty() {
        return None;
    }
    let authority = authority.strip_suffix(default_port).unwrap_or(authority);
    Some(format!("{scheme}://{authority}"))
}

/// 허용 출처로 둘 수 있다: `https://`, 또는 개발용 `http://localhost`·`127.0.0.1`·`[::1]`(포트는 아무것).
/// `normalized`는 [`normalize_origin`]의 결과다.
fn secure_origin(normalized: &str) -> bool {
    if normalized.starts_with("https://") {
        return true;
    }
    normalized
        .strip_prefix("http://")
        .and_then(|a| a.parse::<axum::http::uri::Authority>().ok())
        .is_some_and(|a| matches!(a.host(), "localhost" | "127.0.0.1" | "[::1]"))
}

/// 허용 출처 목록을 검사하고 비교할 모양으로 바꾼다(겹친 것은 하나로). 쿠키를 `SameSite=None; Secure`로
/// 주므로 `https://`만 받는다(개발용 루프백 `http://`는 예외).
fn web_origins(origins: &[String]) -> Result<Vec<String>, ApiError> {
    if origins.len() > MAX_WEB_ORIGINS {
        return Err(ApiError::bad_request(format!(
            "web_origins can have at most {MAX_WEB_ORIGINS} origins"
        )));
    }
    let mut out = Vec::new();
    for origin in origins {
        let normalized = normalize_origin(origin).ok_or_else(|| {
            ApiError::bad_request(format!(
                "web_origins: {origin:?} is not an origin like https://portal.example.com"
            ))
        })?;
        if !secure_origin(&normalized) {
            return Err(ApiError::bad_request(format!(
                "web_origins: {origin:?} must use https:// (http:// only for localhost)"
            )));
        }
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    Ok(out)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateSettingsPatch {
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub channel: Option<Channel>,
}

/// 텔레메트리에서 바꿀 값
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TelemetryPatch {
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub enabled: Option<bool>,
    /// 보낼 `https://` 주소. `""`는 지워 빌드 기본 끝점을 쓴다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub endpoint: Option<String>,
}

/// 텔레메트리 끝점은 호스트가 있는 `https://` 주소여야 한다.
fn check_endpoint(endpoint: &str) -> Result<(), ApiError> {
    // 설정은 로그인한 누구나 읽으므로 끝점에 사용자 정보를 두지 않는다.
    let authority = endpoint.split_once("://").map_or("", |(_, rest)| {
        rest.split(['/', '?', '#']).next().unwrap_or("")
    });
    if authority.contains('@') {
        return Err(ApiError::bad_request(
            "telemetry.endpoint must not contain credentials",
        ));
    }
    let ok = endpoint.starts_with("https://")
        && endpoint.parse::<Uri>().is_ok_and(|uri| {
            uri.scheme_str() == Some("https") && uri.host().is_some_and(|h| !h.is_empty())
        });
    if ok {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "telemetry.endpoint must be an https:// URL",
        ))
    }
}

/// 텔레메트리 패치를 `telemetry`에 적용한다. 켜져 있는데 끝점도 빌드 기본 끝점도 없으면 400.
fn apply_telemetry(
    telemetry: &mut TelemetrySettings,
    patch: &TelemetryPatch,
) -> Result<(), ApiError> {
    if let Some(enabled) = patch.enabled {
        telemetry.enabled = enabled;
    }
    match patch.endpoint.as_deref() {
        Some("") => telemetry.endpoint = None,
        Some(endpoint) => telemetry.endpoint = Some(endpoint.to_string()),
        None => {}
    }
    if telemetry.enabled && telemetry.endpoint.is_none() && TELEMETRY_URL.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "telemetry_endpoint_required",
            "set telemetry.endpoint; this build has no default endpoint",
        ));
    }
    Ok(())
}

/// 클러스터 설정. 로그인한 누구나 읽는다. 관리자(설정 쓰기 권한)가 아니면 이미지 카탈로그의 URL을 가린다.
#[utoipa::path(get, path = "/settings", tag = "settings",
    responses((status = 200, body = Resource<SettingsSpec, SettingsStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<Settings>, ApiError> {
    state.authorize(&principal, Action::Read, SettingsSpec::KIND)?;
    let mut settings = public(current(&state.cluster)?);
    if !crate::images::writes_settings(&state, &principal) {
        settings
            .spec
            .image_catalog
            .iter_mut()
            .for_each(crate::images::redact_image);
    }
    Ok(Json(settings))
}

/// 설정의 주어진 값을 바꾼다. 아무것도 없으면 400. 설정이 아직 없으면 만든다(`If-Match`는 0).
/// `If-Match`가 없으면 읽은 revision에 쓰고, 그 사이 바뀌었으면 다시 읽어 바꾼다. 같은 값이면 쓰지
/// 않고 그대로 200이다. enterprise 채널은 모든 노드가 이 빌드 이상이고 구독이 active일 때만 고른다
/// (이미 enterprise여도 다시 보내면 검사한다). 텔레메트리도 모든 노드가 이 빌드 이상일 때만 바꾸고,
/// 켤 때 id가 없으면 만든다. Prometheus 끝점은 모든 노드가 `metrics-history`를 알 때만 바꾸고(409
/// `cluster_upgrading`), 끄면 설정에서 지운다.
#[utoipa::path(patch, path = "/settings", tag = "settings",
    params(("If-Match" = Option<u64>, Header)),
    request_body = SettingsPatch,
    responses((status = 200, body = SettingsPatched), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    headers: HeaderMap,
    Json(req): Json<SettingsPatch>,
) -> Result<Json<SettingsPatched>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    if req.updates.is_none()
        && req.telemetry.is_none()
        && req.web_origins.is_none()
        && req.api_names.is_none()
        && req.voters.is_none()
        && req.shutdown_policy.is_none()
        && req.ha_reserve.is_none()
        && req.ha_start_concurrency.is_none()
        && req.ha_flap.is_none()
        && req.placement.is_none()
        && req.prometheus.is_none()
        && req.two_factor.is_none()
        && req.cpu.is_none()
        && req.acme.is_none()
        && req.history.is_none()
        && req.dr_max_parallel.is_none()
        && req.metering.is_none()
        && req.overcommit.is_none()
        && req.energy.is_none()
        && req.gpu_policy.is_none()
        && req.memory_reclaim.is_none()
        && req.storage_balance.is_none()
        && req.os_patches.is_none()
        && req.hidden_menus.is_none()
        && req.lockdown.is_none()
        && req.host_trust.is_none()
        && req.images.is_none()
        && req.migration.is_none()
        && req.api_tokens.is_none()
        && req.passwords.is_none()
        && req.sessions.is_none()
        && req.login_notice.is_none()
        && req.audit.is_none()
    {
        return Err(ApiError::bad_request(
            "give updates, telemetry, web_origins, api_names, voters, shutdown_policy, ha_reserve, ha_start_concurrency, ha_flap, placement, prometheus, two_factor, cpu, acme, history, dr_max_parallel, metering, overcommit, energy, gpu_policy, memory_reclaim, storage_balance, lockdown, host_trust, images, migration, api_tokens, passwords, sessions, login_notice, audit or hidden_menus",
        ));
    }
    // 옛 노드는 설정 `images`를 풀지 못한다(계획 116, 검증보다 먼저).
    if let Some(patch) = &req.images {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::IMAGE_LIBRARY)?;
        if let Some(pool) = patch.pool.as_deref().filter(|p| !p.is_empty())
            && state
                .cluster
                .get_by_name::<orbivisor_types::storage::StoragePoolSpec>(pool)?
                .is_none()
        {
            return Err(ApiError::bad_request(format!(
                "images.pool: storage pool {pool:?} does not exist"
            )));
        }
    }
    if let Some(patch) = &req.lockdown {
        check_lockdown(&state.cluster, patch)?;
    }
    // 옛 노드는 설정 `api_tokens`를 풀지 못한다(계획 122, 검증보다 먼저).
    if let Some(p) = &req.api_tokens {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::API_TOKEN_POLICY)?;
        p.check().map_err(ApiError::bad_request)?;
    }
    if let Some(patch) = &req.host_trust {
        check_host_trust(&state.cluster, patch)?;
    }
    // 옛 노드는 설정 `passwords`·`sessions`·`login_notice`를 풀지 못한다(계획 127, 검증보다 먼저).
    if req.passwords.is_some() || req.sessions.is_some() || req.login_notice.is_some() {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::LOGIN_POLICY)?;
    }
    if let Some(p) = &req.passwords {
        p.check().map_err(ApiError::bad_request)?;
    }
    if let Some(p) = &req.sessions {
        p.check().map_err(ApiError::bad_request)?;
    }
    if let Some(Some(n)) = &req.login_notice {
        n.check().map_err(ApiError::bad_request)?;
    }
    // 옛 노드는 설정 `audit`을 풀지 못한다(계획 151, 검증보다 먼저).
    if let Some(p) = &req.audit {
        // 막힌 클러스터를 푸는 바꿈은 옛 판으로 내린 노드가 섞여도 받는다(이미 `audit`이 저장돼 있다).
        use orbivisor_types::settings::AuditOnFailure::{Block, Continue};
        let unblock = p.on_failure == Some(Continue)
            && p.retention_days.is_none()
            && current(&state.cluster)?.spec.audit().on_failure == Block;
        if !unblock {
            crate::cluster::require_feature(
                &state.cluster,
                orbivisor_types::node::AUDIT_HARDENING,
            )?;
        }
        if p.on_failure == Some(Block) {
            check_audit_ready(&state.cluster)?;
        }
        if let Some(days) = p.retention_days {
            check_audit_retention(days)?;
        }
    }
    // 옛 노드는 설정 `migration`을 풀지 못한다(계획 118, 검증보다 먼저).
    if let Some(m) = &req.migration {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::CLUSTER_UPGRADE)?;
        m.validate()
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    // 옛 노드는 설정 `memory_reclaim`을 풀지 못한다(계획 188).
    if req.memory_reclaim.is_some() {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::MEMORY_RECLAIM)?;
    }
    if let Some(patch) = &req.storage_balance {
        check_storage_balance(&state.cluster, patch)?;
    }
    // 옛 노드는 설정 `hidden_menus`를 버린다.
    let hidden_menus = match &req.hidden_menus {
        Some(menus) => {
            crate::cluster::require_feature(&state.cluster, orbivisor_types::node::ROLE_MENUS)?;
            Some(menus.clone().checked().map_err(ApiError::bad_request)?)
        }
        None => None,
    };
    let os_source = match &req.os_patches {
        Some(patch) => check_os_patches(&state.cluster, patch)?,
        None => None,
    };
    // 옛 노드는 설정 `gpu_policy`를 풀지 못한다(계획 94 남은 것).
    if req.gpu_policy.is_some() {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::GPU_DEFAULT_POLICY)?;
    }
    // 옛 노드는 설정 `energy.carbon`을 풀지 못한다(계획 93-2, 검증보다 먼저).
    let carbon = req.energy.as_ref().and_then(|e| e.carbon.clone());
    if let Some(next) = &carbon {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::POWER_METRICS)?;
        if let Some(c) = next {
            c.validate()
                .map_err(|e| ApiError::bad_request(format!("energy.carbon: {e}")))?;
        }
    }
    // 옛 노드는 설정 `energy.dpm`을 풀지 못한다(계획 93, 검증보다 먼저). 검증은 쓰기 안에서 지금 설정에 합쳐 한다.
    let dpm_patch = req.energy.as_ref().and_then(|e| e.dpm.as_ref());
    if dpm_patch.is_some() {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::DPM)?;
    }
    // 옛 노드는 설정 `metering`을 풀지 못한다(계획 87, 검증보다 먼저).
    if let Some(patch) = req.metering {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::METERING)?;
        if !patch.apply(MeteringSettings::default()).valid() {
            return Err(ApiError::bad_request(
                "metering: hourly_retention_days must be 31-1100 and retention_years 1-10",
            ));
        }
    }
    // 옛 노드는 설정 `overcommit`을 풀지 못한다(계획 86, 검증보다 먼저). 검증·확인은 쓰기 안에서 지금 설정에 합쳐 한다.
    if req.overcommit.is_some() || req.acknowledge_memory_risk {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::OVERCOMMIT)?;
    }
    let overcommit_nodes = match &req.overcommit {
        Some(_) => state.cluster.list::<NodeSpec>()?.1,
        None => Vec::new(),
    };
    let overcommit_notes = std::sync::Mutex::new(Vec::new());
    // 옛 노드는 설정 `dr_max_parallel`을 풀지 못한다(계획 76, 검증보다 먼저).
    if let Some(n) = req.dr_max_parallel {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::DR_PLANS)?;
        if !(1..=MAX_DR_PARALLEL).contains(&n) {
            return Err(ApiError::bad_request(format!(
                "dr_max_parallel must be between 1 and {MAX_DR_PARALLEL} (got {n})"
            )));
        }
    }
    // 옛 노드는 설정 `history`를 풀지 못한다(계획 73, 검증보다 먼저).
    if req.history.is_some() {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::CONFIG_HISTORY)?;
    }
    if let Some(patch) = req.history
        && !patch.apply(HistorySettings::default()).valid()
    {
        return Err(ApiError::bad_request(
            "history: max_per_resource must be 10-1000, max_age_days 7-3650 and max_total_mib 8-512",
        ));
    }
    // 옛 노드는 설정 `acme`를 풀지 못한다(계획 73).
    if req.acme.is_some() {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::ACME)?;
    }
    // 옛 노드는 설정 `cpu`를 풀지 못한다(계획 63, 검증보다 먼저). 검증·별칭 고정은 쓰기 안에서 지금 설정에 합쳐 한다.
    let cpu_inv = match &req.cpu {
        Some(_) => {
            crate::cluster::require_feature(&state.cluster, CPU_MODELS)?;
            Some(crate::scheduler::Inventory::load(&state.cluster)?)
        }
        None => None,
    };
    let cpu_notes = std::sync::Mutex::new(Vec::new());
    let affected = std::sync::Mutex::new(None);
    // 옛 노드는 2단계 인증 정책을 풀지 못하고 대기 세션을 모른다.
    if let Some(policy) = &req.two_factor {
        crate::cluster::require_feature(&state.cluster, TWO_FACTOR)?;
        crate::two_factor::check_policy(&state.cluster, policy)?;
    }
    // 옛 노드는 Prometheus 필드를 풀지 못한다(계획 58·59처럼 검증보다 먼저 본다).
    if req.prometheus.is_some() {
        crate::cluster::require_feature(&state.cluster, METRICS_HISTORY)?;
    }
    if let Some(n) = req.placement.and_then(|p| p.threshold)
        && !(1..=MAX_PLACEMENT_THRESHOLD).contains(&n)
    {
        return Err(ApiError::bad_request(format!(
            "placement.threshold must be between 1 and {MAX_PLACEMENT_THRESHOLD} (got {n})"
        )));
    }
    if let Some(HaReservePatch::Set(r)) = req.ha_reserve
        && !r.valid()
    {
        return Err(ApiError::bad_request(format!(
            "ha_reserve must be nodes 1-{MAX_HA_RESERVE_NODES}, percent 1-{MAX_HA_RESERVE_PERCENT} or \"none\""
        )));
    }
    if let Some(n) = req.ha_start_concurrency
        && !(1..=MAX_HA_START_CONCURRENCY).contains(&n)
    {
        return Err(ApiError::bad_request(format!(
            "ha_start_concurrency must be between 1 and {MAX_HA_START_CONCURRENCY} (got {n})"
        )));
    }
    if let Some(f) = req.ha_flap
        && !f.valid()
    {
        return Err(ApiError::bad_request(format!(
            "ha_flap.count must be {}-{} and ha_flap.window_secs {}-{}",
            orbivisor_types::settings::MIN_FLAP_COUNT,
            orbivisor_types::settings::MAX_FLAP_COUNT,
            orbivisor_types::settings::MIN_FLAP_WINDOW_SECS,
            orbivisor_types::settings::MAX_FLAP_WINDOW_SECS
        )));
    }
    if let Some(n) = req.voters
        && !VOTER_LIMITS.contains(&n)
    {
        return Err(ApiError::bad_request(format!(
            "voters must be 3 or 5 (got {n})"
        )));
    }
    let origins = req.web_origins.as_deref().map(web_origins).transpose()?;
    let names = req.api_names.as_deref().map(api_names).transpose()?;
    let hosts = (origins.iter().flatten()).filter_map(|o| crate::two_factor::origin_host(o));
    let hosts = hosts.chain(names.iter().flatten().map(String::as_str));
    crate::ceph_s3::check_api_names(&state.cluster, hosts)?;
    if let Some(endpoint) = req.telemetry.as_ref().and_then(|t| t.endpoint.as_deref())
        && !endpoint.is_empty()
    {
        check_endpoint(endpoint)?;
    }
    crate::cluster::require_upgraded(&state.cluster)?;
    let channel = req.updates.and_then(|u| u.channel);
    let enterprise = channel == Some(Channel::Enterprise);
    // 옛 노드는 enterprise 채널과 텔레메트리·허용 출처·API 이름·투표 멤버 상한 필드를 풀지 못한다.
    if enterprise
        || req.telemetry.is_some()
        || req.voters.is_some()
        || origins.as_ref().is_some_and(|o| !o.is_empty())
        || names.as_ref().is_some_and(|n| !n.is_empty())
    {
        crate::cluster::require_current(&state.cluster)?;
    }
    // 옛 노드는 종료 정책 필드를 풀지 못한다(버전이 섞여도 모든 노드가 알면 된다).
    if req.shutdown_policy.is_some() {
        crate::cluster::require_feature(&state.cluster, HA_PLACEMENT)?;
    }
    // 옛 노드는 HA 용량 예약·동시 시작 필드를 풀지 못한다.
    if req.ha_reserve.is_some() || req.ha_start_concurrency.is_some() {
        crate::cluster::require_feature(&state.cluster, FAST_HA)?;
    }
    // 옛 노드는 플랩 설정을 풀지 못하고 셈을 하지 않는다(계획 117).
    if req.ha_flap.is_some() {
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::HA_FLAP)?;
    }
    // 옛 노드는 최적 배치 필드를 풀지 못한다.
    if req.placement.is_some() {
        crate::cluster::require_feature(&state.cluster, PLACEMENT)?;
    }
    let license = if enterprise {
        Some(crate::subscription::context(&state.cluster)?)
    } else {
        None
    };
    let expected = if_match(&headers)?;
    let written = write(&state.cluster, expected, |spec| {
        if let Some(ctx) = &license
            && crate::subscription::status_of(spec, ctx).state != SubscriptionState::Active
        {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "subscription_required",
                "an active subscription is required for the enterprise channel",
            ));
        }
        if let Some(channel) = channel {
            spec.updates.channel = channel;
        }
        if let Some(telemetry) = &req.telemetry {
            apply_telemetry(&mut spec.telemetry, telemetry)?;
        }
        if let Some(origins) = &origins {
            spec.web_origins = origins.clone();
        }
        if let Some(names) = &names {
            spec.api_names = names.clone();
        }
        if let Some(n) = req.voters {
            spec.voters = Some(n);
        }
        // 기본(`conditional`)은 쓰지 않는다.
        if let Some(policy) = req.shutdown_policy {
            spec.shutdown_policy = (policy != ShutdownPolicy::Conditional).then_some(policy);
        }
        match req.ha_reserve {
            Some(HaReservePatch::Off(HaReserveOff::None)) => spec.ha_reserve = None,
            Some(HaReservePatch::Set(r)) => spec.ha_reserve = Some(r),
            None => {}
        }
        // 기본(4)은 쓰지 않는다.
        if let Some(n) = req.ha_start_concurrency {
            spec.ha_start_concurrency = (n != DEFAULT_HA_START_CONCURRENCY).then_some(n);
        }
        // 기본값이면 쓰지 않는다.
        if let Some(f) = req.ha_flap {
            spec.ha_flap = (f != orbivisor_types::settings::HaFlap::default()).then_some(f);
        }
        // 모두 기본값이면 쓰지 않는다.
        if let Some(patch) = req.placement {
            let placement = patch.apply(spec.placement());
            spec.placement = (placement != PlacementSettings::default()).then_some(placement);
        }
        // 꺼짐은 쓰지 않는다(없으면 꺼짐).
        if let Some(enabled) = req.prometheus.and_then(|p| p.enabled) {
            spec.prometheus = enabled.then_some(PrometheusSettings { enabled });
        }
        // 빈 정책은 쓰지 않는다.
        if let Some(policy) = &req.two_factor {
            spec.two_factor = (*policy != Default::default()).then(|| policy.clone());
        }
        // 모두 기본값이면 쓰지 않는다.
        if let (Some(patch), Some(inv)) = (&req.cpu, &cpu_inv) {
            let current = spec.cpu.clone().unwrap_or_default();
            let (next, notes) = crate::cpu::apply_settings(inv, &current, patch)?;
            *affected.lock().unwrap() = Some(crate::cpu::affected_running_vms(inv, &next));
            *cpu_notes.lock().unwrap() = notes;
            spec.cpu = (next != orbivisor_types::cpu::CpuSettings::default()).then_some(next);
        }
        // 모두 기본값이면 쓰지 않는다.
        if let Some(patch) = req.acme {
            let mut acme = spec.acme();
            if let Some(v) = patch.http_redirect {
                acme.http_redirect = v;
            }
            if let Some(v) = patch.renew_jitter {
                acme.renew_jitter = v;
            }
            spec.acme =
                (acme != orbivisor_types::settings::AcmeSettings::default()).then_some(acme);
        }
        // 모두 기본값이면 쓰지 않는다.
        if let Some(patch) = req.history {
            let history = patch.apply(spec.history());
            spec.history = (history != HistorySettings::default()).then_some(history);
        }
        // 기본(block)은 쓰지 않는다.
        // 꺼짐은 없음과 같다: 남기지 않아 옛 버전으로 되돌릴 수 있다.
        if let Some(r) = req.memory_reclaim {
            spec.memory_reclaim = r.enabled.then_some(r);
        }
        // 모두 기본값이면 쓰지 않는다.
        if let Some(patch) = &req.storage_balance {
            let balance = patch.apply(spec.storage_balance());
            spec.storage_balance = (balance != Default::default()).then_some(balance);
        }
        if req.os_patches.is_some() {
            spec.os_patches = os_source.map(|id| orbivisor_types::os_patch::OsPatchSettings {
                source: Some(id),
            });
        }
        // 숨긴 것이 없으면 쓰지 않는다.
        if let Some(menus) = &hidden_menus {
            spec.hidden_menus = (*menus != Default::default()).then(|| menus.clone());
        }
        if let Some(p) = req.gpu_policy {
            spec.gpu_policy = (p != orbivisor_types::gpu::GpuMovePolicy::Block).then_some(p);
        }
        // `off`는 쓰지 않는다.
        if let Some(patch) = &req.lockdown {
            spec.lockdown = (patch.mode != LockdownMode::Off).then(|| LockdownSettings {
                mode: patch.mode,
                exception_users: patch.exception_users.clone(),
            });
        }
        // `off`이고 기본 PCR이면 쓰지 않는다. PCR을 빼면 지금 값이다.
        if let Some(patch) = &req.host_trust {
            let next = patch.apply(spec.host_trust());
            spec.host_trust = (!next.is_default()).then_some(next);
        }
        // 모두 기본값이면 쓰지 않는다.
        if let Some(patch) = &req.images {
            let mut images = spec.images.clone().unwrap_or_default();
            if let Some(pool) = &patch.pool {
                images.pool = (!pool.is_empty()).then(|| pool.clone());
            }
            if let Some(offline) = patch.offline {
                images.offline = offline;
            }
            spec.images = (!images.is_default()).then_some(images);
        }
        // 모두 기본이면 쓰지 않는다(계획 122).
        if let Some(p) = req.api_tokens {
            spec.api_tokens = (p != Default::default()).then_some(p);
        }
        // 모두 기본이면 쓰지 않는다(계획 127).
        if let Some(p) = req.passwords {
            spec.passwords = (p != Default::default()).then_some(p);
        }
        if let Some(p) = req.sessions {
            spec.sessions = (p != Default::default()).then_some(p);
        }
        if let Some(n) = &req.login_notice {
            spec.login_notice = n.clone();
        }
        // 모두 기본이면 쓰지 않는다(계획 151).
        if let Some(p) = &req.audit {
            let mut audit = spec.audit();
            if let Some(v) = p.on_failure {
                audit.on_failure = v;
            }
            if let Some(days) = p.retention_days {
                audit.retention_days = days;
            }
            spec.audit = (audit != Default::default()).then_some(audit);
        }
        // 모두 기본이면 쓰지 않는다(계획 118).
        if let Some(m) = &req.migration {
            spec.migration = (!m.is_default()).then(|| m.clone());
        }
        // 기본(4)은 쓰지 않는다.
        if let Some(n) = req.dr_max_parallel {
            spec.dr_max_parallel = (n != DEFAULT_DR_PARALLEL).then_some(n);
        }
        // 켠 적이 있다는 표시이므로 기본값이어도 쓴다(없으면 리더가 켠다 — 설계 §8.2).
        if let Some(patch) = req.metering {
            spec.metering = Some(patch.apply(spec.metering().unwrap_or_default()));
        }
        // `null`은 옛 동작(한도 없음). 지운 노드의 덮어쓰기는 걷어 낸 뒤 합치고 검증한다.
        if let Some(patch) = &req.overcommit {
            drop_gone_nodes(spec, &overcommit_nodes);
            let previous = spec.overcommit.clone();
            let mut notes = Vec::new();
            spec.overcommit = match patch {
                None => None,
                // 한도가 꺼진 채 노드 덮어쓰기만 주면 클러스터 전체에 추천값이 몰래 켜진다: 먼저 켜게 한다.
                Some(patch)
                    if previous.is_none()
                        && patch.cpu_pct.is_none()
                        && patch.memory_pct.is_none()
                        && !patch.nodes.is_empty() =>
                {
                    return Err(ApiError::bad_request(
                        "the overcommit limits are off; turn them on first (overcommit {} for the recommended ×4.0 / ×1.0, or give cpu_pct and memory_pct)",
                    ));
                }
                Some(patch) => {
                    let mut next = patch.apply(previous.as_ref());
                    check_overcommit(&next, &overcommit_nodes)?;
                    if settle_memory_ack(
                        &mut next,
                        previous.as_ref(),
                        req.acknowledge_memory_risk,
                        &principal.name,
                    )? {
                        notes.push(format!(
                            "memory overcommit {} acknowledged by {}",
                            orbivisor_types::overcommit::ratio_text(next.max_memory_pct()),
                            principal.name
                        ));
                    }
                    Some(next)
                }
            };
            if spec.overcommit != previous {
                notes.insert(0, overcommit_note(spec.overcommit.as_ref()));
            }
            *overcommit_notes.lock().unwrap() = notes;
        }
        // 탄소를 통째로 바꾼다. 두 칸이 모두 비면 `energy`를 쓰지 않는다.
        if let Some(next) = &carbon {
            let mut energy = spec.energy.take().unwrap_or_default();
            energy.carbon = next.clone();
            spec.energy = (!energy.is_empty()).then_some(energy);
        }
        // 모두 기본값이면 쓰지 않는다(`energy`도 비면 빠진다).
        if let Some(patch) = dpm_patch {
            let current = spec
                .energy
                .as_ref()
                .and_then(|e| e.dpm.clone())
                .unwrap_or_default();
            let next = crate::dpm_api::merge_settings(&current, patch)?;
            let energy = spec.energy.get_or_insert_default();
            energy.dpm = (!next.is_default()).then_some(next);
            if energy.is_empty() {
                spec.energy = None;
            }
        }
        Ok(())
    })
    .await?;
    if let Some(next) = &carbon {
        audit.also(carbon_note(next.as_ref()));
    }
    if dpm_patch.is_some() {
        let mode = written
            .spec
            .energy
            .as_ref()
            .and_then(|e| e.dpm.as_ref())
            .map(|d| d.mode)
            .unwrap_or_default();
        audit.also(format!(
            "settings dpm mode={}",
            serde_json::to_value(mode)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default()
        ));
    }
    let overcommit_notes = overcommit_notes.into_inner().unwrap();
    if !overcommit_notes.is_empty() {
        audit.also(overcommit_notes.join("; "));
    }
    let cpu_notes = cpu_notes.into_inner().unwrap();
    if !cpu_notes.is_empty() {
        audit.also(format!("settings {}", cpu_notes.join(" ")));
    }
    let affected_running_vms = affected.into_inner().unwrap();
    if let Some(m) = req.metering.and(written.spec.metering()) {
        audit.also(format!(
            "settings metering {} hourly={}d keep={}y",
            if m.enabled { "on" } else { "off" },
            m.hourly_retention_days,
            m.retention_years
        ));
    }
    if let Some(enabled) = req.prometheus.and_then(|p| p.enabled) {
        audit.also(format!(
            "settings prometheus {}",
            if enabled { "on" } else { "off" }
        ));
    }
    if let Some(policy) = &req.two_factor {
        let roles: Vec<&str> = policy.roles.iter().map(|r| r.as_str()).collect();
        audit.also(format!(
            "settings two-factor roles=[{}] realms=[{}]",
            roles.join(","),
            policy.realms.join(",")
        ));
    }
    if let Some(patch) = &req.lockdown {
        audit.also(format!(
            "settings lockdown mode={} except=[{}]",
            patch.mode.as_str(),
            patch.exception_users.join(",")
        ));
    }
    if req.migration.is_some() {
        let m = written.spec.migration();
        let l = m.limits(0);
        audit.also(format!(
            "settings migration send={} receive={} bandwidth={}%{}{}",
            l.send,
            l.receive,
            l.pct,
            m.network
                .map(|n| format!(" network={n}"))
                .unwrap_or_default(),
            m.link_mbps
                .map(|n| format!(" link={n}Mbps"))
                .unwrap_or_default(),
        ));
    }
    if let Some(patch) = &req.host_trust {
        let h = written.spec.host_trust();
        audit.also(format!(
            "settings host-trust mode={} pcrs=[{}] tpm_cas={} require_tpm_cert={} exec_watch_keys=[{}]{}",
            h.mode.as_str(),
            h.pcrs
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(","),
            h.tpm_ca_pem
                .as_deref()
                .and_then(|p| crate::tpm_cert::parse_ca_pem(p).ok())
                .map_or(0, |c| c.len()),
            h.require_tpm_cert,
            h.exec_watch_keys.join(","),
            if patch.force { " (force)" } else { "" }
        ));
    }
    if req.api_tokens.is_some() {
        let p = written.spec.api_tokens();
        audit.also(format!(
            "settings api-tokens max_days={} allow_no_expiry={} rotation_max_days={}",
            p.max_days, p.allow_no_expiry, p.rotation_max_days
        ));
    }
    if req.passwords.is_some() {
        let p = written.spec.passwords();
        audit.also(format!(
            "settings passwords min_length={} min_classes={} history={} max_age_days={} lockout_threshold={} lockout_minutes={}",
            p.min_length, p.min_classes, p.history, p.max_age_days, p.lockout_threshold, p.lockout_minutes
        ));
    }
    if req.sessions.is_some() {
        audit.also(format!(
            "settings sessions idle_minutes={}",
            written.spec.sessions().idle_minutes
        ));
    }
    if let Some(r) = req.memory_reclaim {
        audit.also(format!(
            "settings memory-reclaim {}",
            if r.enabled { "on" } else { "off" }
        ));
    }
    if let Some(m) = &hidden_menus {
        audit.also(format!(
            "settings hidden-menus admin={} operator={} viewer={} auditor={}",
            m.admin.join(","),
            m.operator.join(","),
            m.viewer.join(","),
            m.auditor.join(",")
        ));
    }
    if let Some(patch) = &req.os_patches {
        let source = Some(patch.source.trim()).filter(|s| !s.is_empty());
        audit.also(format!(
            "settings os-patches source={}",
            source.unwrap_or("repositories")
        ));
    }
    if req.storage_balance.is_some() {
        let b = written.spec.storage_balance();
        let groups: Vec<String> = b
            .groups
            .iter()
            .map(|g| format!("{}({})", g.name, g.pools.join(",")))
            .collect();
        audit.also(format!(
            "settings storage-balance mode={} threshold={} days={} groups={}",
            b.mode.as_str(),
            b.threshold,
            b.days,
            if groups.is_empty() {
                "-".into()
            } else {
                groups.join(" ")
            }
        ));
    }
    if req.audit.is_some() {
        audit.also(format!(
            "settings audit on_failure={} retention_days={}",
            written.spec.audit().on_failure.as_str(),
            written
                .spec
                .audit()
                .retention_days
                .map_or_else(|| "none".into(), |d| d.to_string())
        ));
    }
    if let Some(n) = &req.login_notice {
        audit.also(match n {
            Some(n) => format!(
                "settings login-notice chars={} require_ack={} nodes={}",
                n.text.chars().count(),
                n.require_ack,
                n.nodes
            ),
            None => "settings login-notice removed".into(),
        });
    }
    if req.images.is_some() {
        let images = written.spec.images.clone().unwrap_or_default();
        audit.also(format!(
            "settings images pool={} offline={}",
            images.pool.as_deref().unwrap_or("-"),
            images.offline
        ));
    }
    let has_id = written
        .status
        .telemetry
        .as_ref()
        .is_some_and(|t| t.id.is_some());
    let patched = |settings| SettingsPatched {
        settings,
        affected_running_vms,
    };
    if !written.spec.telemetry.enabled || has_id {
        return Ok(Json(patched(public(written))));
    }
    // 처음 켰다: 보고에 붙일 id를 만든다(다른 요청이 먼저 만들었으면 그대로).
    let written = write_status(&state.cluster, |status| {
        let telemetry = status.telemetry.get_or_insert_default();
        if telemetry.id.is_none() {
            telemetry.id = Some(Uuid::new_v4());
        }
    })
    .await?;
    Ok(Json(patched(public(written))))
}

/// 텔레메트리 id를 새로 만든다. 설정이 아직 없으면 만든다.
#[utoipa::path(post, path = "/telemetry/reset-id", tag = "settings",
    responses((status = 200, body = Resource<SettingsSpec, SettingsStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn reset_telemetry_id(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<Settings>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    crate::cluster::require_current(&state.cluster)?;
    let written = write_status(&state.cluster, |status| {
        status.telemetry.get_or_insert_default().id = Some(Uuid::new_v4());
    })
    .await?;
    tracing::info!("telemetry id reset");
    Ok(Json(public(written)))
}

/// 설정 status를 읽어 `change`로 바꿔 쓴다. 설정이 아직 없으면 기본 spec으로 만든다. 읽은 뒤 다른
/// 쪽이 썼으면(revision) 다시 읽어 바꾼다. 같은 값이면 쓰지 않는다. 돌려주는 설정은 구독 키를 담고 있다.
pub(crate) async fn write_status(
    cluster: &Cluster,
    change: impl Fn(&mut SettingsStatus),
) -> Result<Settings, ApiError> {
    for _ in 0..10 {
        let settings = current(cluster)?;
        let mut status = settings.status.clone();
        change(&mut status);
        if status == settings.status {
            return Ok(settings);
        }
        let written = if settings.revision == 0 {
            let mut created = Resource::new(SETTINGS_NAME, settings.spec);
            created.status = status;
            match cluster.create(&created).await {
                Ok(revision) => {
                    created.revision = revision;
                    return Ok(created);
                }
                Err(e) => e,
            }
        } else {
            match cluster
                .update_status_checked::<SettingsSpec>(settings.id, settings.revision, &status)
                .await
            {
                Ok(_) => return Ok(current(cluster)?),
                Err(e) => e,
            }
        };
        match written {
            ClusterError::Rejected(Rejection::NameTaken { .. })
            | ClusterError::Rejected(Rejection::RevisionMismatch { .. }) => continue,
            e => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the settings kept changing while being updated; try again",
    ))
}

/// 설정을 읽어 `change`로 바꿔 쓴다. 설정이 아직 없으면 만든다(`expected`는 0). `expected`가
/// 없으면 읽은 revision에 쓰고, 그 사이 바뀌었으면 다시 읽어 바꾼다. 같은 값이면 쓰지 않는다.
/// 돌려주는 설정은 구독 키를 담고 있다.
pub(crate) async fn write(
    cluster: &Cluster,
    expected: Option<u64>,
    change: impl Fn(&mut SettingsSpec) -> Result<(), ApiError>,
) -> Result<Settings, ApiError> {
    for _ in 0..10 {
        let settings = current(cluster)?;
        if let Some(expected) = expected
            && expected != settings.revision
        {
            return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
                expected,
                actual: settings.revision,
            })
            .into());
        }
        let mut spec = settings.spec.clone();
        change(&mut spec)?;
        if spec == settings.spec {
            return Ok(settings);
        }
        let written = if settings.revision == 0 {
            // 아직 없다. 다른 요청이 먼저 만들었으면 다시 읽는다.
            let mut created = Resource::new(SETTINGS_NAME, spec);
            match cluster.create(&created).await {
                Ok(revision) => {
                    created.revision = revision;
                    return Ok(created);
                }
                Err(e) => e,
            }
        } else {
            match cluster
                .update_spec(
                    settings.id,
                    Some(settings.revision),
                    settings.labels.clone(),
                    &spec,
                )
                .await
            {
                Ok(_) => return Ok(current(cluster)?),
                Err(e) => e,
            }
        };
        // If-Match 0으로 만들려 했는데 다른 요청이 먼저 만들었다.
        if let (ClusterError::Rejected(Rejection::NameTaken { .. }), Some(expected)) =
            (&written, expected)
        {
            return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
                expected,
                actual: current(cluster)?.revision,
            })
            .into());
        }
        match written {
            ClusterError::Rejected(Rejection::NameTaken { .. })
            | ClusterError::Rejected(Rejection::RevisionMismatch { .. })
                if expected.is_none() =>
            {
                continue;
            }
            e => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the settings kept changing while being updated; try again",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_compared_in_browser_form() {
        for (given, normalized) in [
            ("https://portal.example.com", "https://portal.example.com"),
            ("HTTPS://Portal.Example.COM", "https://portal.example.com"),
            (
                "https://portal.example.com:443",
                "https://portal.example.com",
            ),
            ("http://10.0.0.1:80", "http://10.0.0.1"),
            (
                "https://portal.example.com:8443",
                "https://portal.example.com:8443",
            ),
            ("http://[fd00::1]:8080", "http://[fd00::1]:8080"),
            ("https://[fd00::1]:443", "https://[fd00::1]"),
        ] {
            assert_eq!(
                normalize_origin(given).as_deref(),
                Some(normalized),
                "{given}"
            );
        }
        for bad in [
            "",
            "portal.example.com",
            "ftp://portal.example.com",
            "https://",
            "https://portal.example.com/",
            "https://portal.example.com/ui",
            "https://u@portal.example.com",
            "https://portal.example.com?x",
            "https://a b",
            "null",
        ] {
            assert_eq!(normalize_origin(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn api_names_are_dns_names_or_ips() {
        for (given, normalized) in [
            ("orbivisor.example.com", "orbivisor.example.com"),
            ("Orbivisor.Example.COM.", "orbivisor.example.com"),
            ("orbivisor", "orbivisor"),
            ("api-1.example.com", "api-1.example.com"),
            ("192.168.0.200", "192.168.0.200"),
            ("FD00:0::1", "fd00::1"),
        ] {
            assert_eq!(
                normalize_api_name(given).as_deref(),
                Some(normalized),
                "{given}"
            );
        }
        for bad in [
            "",
            ".",
            "*.example.com",
            "orbivisor.example.com:8006",
            "-a.example.com",
            "a-.example.com",
            "a..example.com",
            "a_b.example.com",
            "10.0.0",
            "999.1.1.1",
            "[fd00::1]",
            "https://orbivisor.example.com",
            &"a".repeat(64),
        ] {
            assert_eq!(normalize_api_name(bad), None, "{bad:?}");
        }
        let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            api_names(&list(&["A.example", "a.example", "10.0.0.1"])).unwrap(),
            list(&["a.example", "10.0.0.1"])
        );
        assert!(api_names(&list(&["a.example", "*.example"])).is_err());
        let many: Vec<String> = (0..=MAX_API_NAMES)
            .map(|i| format!("n{i}.example"))
            .collect();
        assert!(api_names(&many).is_err());
        assert!(api_names(&many[..MAX_API_NAMES]).is_ok());
    }

    #[test]
    fn web_origins_are_checked_and_deduplicated() {
        let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            web_origins(&list(&[
                "https://a.example",
                "HTTPS://A.example:443",
                "http://localhost:5173"
            ]))
            .unwrap(),
            list(&["https://a.example", "http://localhost:5173"])
        );
        assert!(web_origins(&list(&["https://a.example/"])).is_err());
        // http는 루프백만
        for ok in [
            "http://localhost",
            "http://127.0.0.1:8080",
            "http://[::1]:3000",
        ] {
            assert!(web_origins(&list(&[ok])).is_ok(), "{ok}");
        }
        for bad in [
            "http://b",
            "http://10.0.0.1",
            "http://localhost.example.com",
        ] {
            assert!(web_origins(&list(&[bad])).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..=MAX_WEB_ORIGINS)
            .map(|i| format!("https://p{i}.example"))
            .collect();
        assert!(web_origins(&many).is_err());
        assert!(web_origins(&many[..MAX_WEB_ORIGINS]).is_ok());
    }
}
