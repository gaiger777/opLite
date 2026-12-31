//! 클러스터 설정. 클러스터에 하나만 있고 이름은 언제나 [`SETTINGS_NAME`]이다. 리소스가 없으면
//! 기본값으로 보고, 처음 바꿀 때 만든다.

use serde::{Deserialize, Serialize};

use uuid::Uuid;

use crate::cpu::CpuSettings;
use crate::energy::EnergySettings;
use crate::history::HistorySettings;
use crate::image_catalog::CatalogImage;
use crate::metering::MeteringSettings;
use crate::overcommit::OvercommitSettings;
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::two_factor::TwoFactorPolicy;

pub type Settings = Resource<SettingsSpec, SettingsStatus>;

/// 설정 리소스의 이름
pub const SETTINGS_NAME: &str = "cluster";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SettingsSpec {
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub updates: UpdateSettings,
    /// 구독 키 문자열. API는 내보내지 않고 `GET /subscription`이 상태만 보인다. 없으면 쓰지 않아
    /// 구독을 모르는 옛 노드도 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub subscription: Option<String>,
    /// 라이선스 키 문자열 목록(계획 119, 넣은 순서). `subscription`의 키는 이 목록 앞의 키로 읽는다([`SettingsSpec::license_keys`]).
    /// API는 내보내지 않는다. 비면 쓰지 않아 옛 노드도 설정을 계속 푼다(쓰기는 기능 `license-keys` 뒤).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub licenses: Vec<String>,
    /// 옵트인 텔레메트리. 기본값(꺼짐, 끝점 없음)이면 쓰지 않아 옛 노드도 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "TelemetrySettings::is_default")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub telemetry: TelemetrySettings,
    /// 쿠키 요청을 받는 다른 출처(`https://portal.example.com`). 따로 띄운 웹 포털이 API를 부를 때 쓴다.
    /// 비어 있으면 같은 출처만 받고, 쓰지 않아 옛 노드도 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub web_origins: Vec<String>,
    /// 앞단·VIP에서 API를 부르는 이름(DNS 이름·IP). 각 노드가 자기 API 인증서에 더한다(피어 인증서는 그대로).
    /// 비어 있으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub api_names: Vec<String>,
    /// 투표 멤버 상한: 3 또는 5. 없으면 3이고, 쓰지 않아 옛 노드도 설정을 계속 푼다. 위트니스도
    /// 센다. 투표 멤버는 늘 홀수다: 노드가 이보다 적으면 노드 수 이하의 가장 큰 홀수만큼이다(노드 2대면 1).
    /// 옛 값 7은 5로, 1은 3으로 본다(계획 142).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 3, maximum = 5)
    )]
    pub voters: Option<u8>,
    /// 호스트가 꺼지는 중(재부팅·전원 끄기)일 때 노드가 HA VM을 다루는 방법. 없으면 `conditional`이고, 쓰지 않아
    /// 옛 노드도 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub shutdown_policy: Option<ShutdownPolicy>,
    /// HA 복구를 위해 비워 두는 용량. 없으면 예약하지 않고(`none`), 쓰지 않아 옛 노드도 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha_reserve: Option<HaReserve>,
    /// 리더가 HA 복구 때 대상 노드 하나에 한꺼번에 옮겨 켜는 VM 수(1~32). 없으면 4이고 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 1, maximum = 32)
    )]
    pub ha_start_concurrency: Option<u8>,
    /// 플랩 감지(계획 117 §b): 창 안의 리스 끊김이 문턱 이상인 노드를 불안정으로 표시하고, 고르면 그 노드의 HA VM을 미리
    /// 옮긴다. 없으면 기본값(10분에 3번, 미리 옮기지 않음)이고 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha_flap: Option<HaFlap>,
    /// 최적 배치(계획 53): 점수 정책과 균형 조정기. 없으면 기본값(`balance`, `recommend`, 15%)이고 쓰지 않아 옛
    /// 노드도 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub placement: Option<PlacementSettings>,
    /// 이미지 라이브러리의 관리자 항목(계획 58, 200개까지, 내장 id와 겹치지 않게). 비어 있으면 쓰지 않아 옛 노드도
    /// 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub image_catalog: Vec<CatalogImage>,
    /// Prometheus 끝점 `GET /api/v1/metrics`(계획 60). 없으면 꺼짐이고 쓰지 않아 옛 노드도 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub prometheus: Option<PrometheusSettings>,
    /// 2단계 인증 정책(계획 62). 없으면 아무에게도 요구하지 않고 쓰지 않아 옛 노드도 설정을 계속 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub two_factor: Option<TwoFactorPolicy>,
    /// 게스트 CPU 클러스터 기준과 숨김 목록(계획 63). 없으면 기준 없음·숨김 없음이고 쓰지 않아 옛 노드도 설정을 계속
    /// 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu: Option<CpuSettings>,
    /// 설정 이력 보존 한도(계획 73). 없으면 기본값(리소스당 100줄·365일·64 MiB)이고 쓰지 않아 옛 노드도 설정을 계속
    /// 푼다(API는 기능 `config-history`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub history: Option<HistorySettings>,
    /// ACME 동작(계획 73). 없으면 기본값(포트 80 리다이렉트·갱신 시각 흩뜨리기 켬)이고 쓰지 않는다(기능 `acme`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub acme: Option<AcmeSettings>,
    /// DR 실행 하나가 동시에 진행하는 복원·시작 수(계획 76, 1~32). 없으면 4이고 쓰지 않는다(기능 `dr-plans`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 1, maximum = 32)
    )]
    pub dr_max_parallel: Option<u8>,
    /// VM 사용량 계량(계획 87): 켜짐·보존. 없으면 아직 켜지 않은 것이다 — 리더가 모든 노드가 기능 `metering`을 알 때 한 번
    /// 켠다(설계 §8.2). 없으면 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능이 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub metering: Option<MeteringSettings>,
    /// 오버커밋률(계획 86): CPU·메모리 비율과 노드별 덮어쓰기. 없으면 한도가 없는 옛 동작이고 쓰지 않는다(기능
    /// `overcommit`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub overcommit: Option<OvercommitSettings>,
    /// 에너지(계획 93): 탄소(`carbon`, 기능 `power-metrics`)·DPM(`dpm`, 기능 `dpm`). 없으면 탄소 모름·DPM `off`이고 쓰지 않아 옛
    /// 노드도 설정을 계속 푼다(API는 기능이 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub energy: Option<EnergySettings>,
    /// GPU VM을 라이브로 옮길 수 없을 때(비우기·DPM·되돌아가기)의 클러스터 기본 정책(계획 94 남은 것). VM의 `gpu_policy`가
    /// 먼저다. 없으면 `block`이고 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능 `gpu-default-policy`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub gpu_policy: Option<crate::gpu::GpuMovePolicy>,
    /// 잠금 모드(계획 104 §2): 노드의 원격 셸(SSH·Cockpit)을 끈다. 없으면 `off`이고 쓰지 않아 옛 노드도 설정을 계속 푼다(API는
    /// 기능 `lockdown`이 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub lockdown: Option<crate::lockdown::LockdownSettings>,
    /// 호스트 신뢰(계획 105 §3.5): TPM 원격 증명 모드와 PCR 선택. 없으면 `off`·기본 PCR이고 쓰지 않아 옛 노드도 설정을 계속
    /// 푼다(API는 기능 `host-trust`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub host_trust: Option<crate::host_trust::HostTrustSettings>,
    /// 이미지 라이브러리(계획 116): 이미지를 둘 기본 풀과 폐쇄망 표시. 없으면 기본 풀 없음·온라인이고 쓰지 않아 옛 노드도
    /// 설정을 계속 푼다(API는 기능 `image-library`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub images: Option<ImageSettings>,
    /// 라이브 마이그레이션 입장 제어(계획 118): 이동망·동시 보내기·받기 수·클러스터 동시 수·대역폭 비율. 없으면 기본값
    /// (노드당 2·2, 노드 수, 80 %)이고 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능 `cluster-upgrade`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub migration: Option<crate::admission::MigrationSettings>,
    /// API 토큰 정책(계획 122 §1): 최대 기한·기한 없는 토큰 허용·자동 교체 최대 기간. 없으면 기본값(365일·끔·365일)이고 쓰지 않아
    /// 옛 노드도 설정을 계속 푼다(API는 기능 `api-token-policy`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub api_tokens: Option<ApiTokenPolicy>,
    /// 로컬 사용자의 비밀번호 정책과 계정 잠금(계획 127). 없으면 기본값([`PasswordPolicy::default`])이고 쓰지 않아 옛 노드도
    /// 설정을 계속 푼다(API는 기능 `login-policy`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub passwords: Option<PasswordPolicy>,
    /// 웹 세션 정책(계획 127): 유휴 시간 끊기. 없으면 기본값(30분).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sessions: Option<SessionPolicy>,
    /// 로그인 경고문(계획 127). 없으면 보이지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub login_notice: Option<LoginNotice>,
    /// 감사 기록 설정(계획 151). 없으면 기본값이고 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능 `audit-hardening`이 모두 있을
    /// 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub audit: Option<AuditSettings>,
    /// 노드 간 암호화(계획 182): 켜기와 지금 단계. 없으면 꺼짐이고 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능
    /// `wire-encryption`이 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub wire_encryption: Option<crate::wire::WireEncryption>,
    /// 메모리 회수(계획 188). 없으면 꺼짐이고 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능 `memory-reclaim`이 모두 있을 때만
    /// 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_reclaim: Option<crate::reclaim::MemoryReclaimSettings>,
    /// 스토리지 균형(계획 192): 서로 대신하는 풀의 묶음과 언제 옮길지. 없으면 묶음 없음(아무 일도 하지 않음)이고 쓰지 않아 옛
    /// 노드도 설정을 계속 푼다(API는 기능 `storage-balance`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub storage_balance: Option<crate::storage_balance::StorageBalanceSettings>,
    /// 노드 OS 패치의 원본(계획 199). 없으면 노드의 저장소이고 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능 `os-patching`이 모두
    /// 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub os_patches: Option<crate::os_patch::OsPatchSettings>,
    /// 역할마다 웹 화면의 메뉴에서 숨길 항목. 없으면 권한이 있는 메뉴를 모두 보이고, 쓰지 않아 옛 노드도 설정을 계속 푼다(API는
    /// 기능 `role-menus`가 모두 있을 때만 받는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hidden_menus: Option<HiddenMenus>,
}

/// 역할마다 웹 화면의 메뉴에서 숨길 항목(웹의 메뉴 항목 id — `network`·`backups` …). **메뉴만 숨긴다**: 권한이 아니므로 API와 주소로는
/// 그 역할의 권한만큼 그대로 볼 수 있다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct HiddenMenus {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub admin: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub operator: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub viewer: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub auditor: Vec<String>,
}

/// 어느 역할에서도 숨길 수 없는 메뉴(로그인하면 여는 화면)
pub const MENU_ALWAYS: &str = "dashboard";
/// 관리자에게서 숨길 수 없는 메뉴(이 설정이 있는 곳 — 숨기면 화면에서 되돌릴 수 없다)
pub const MENU_ADMIN: &str = "users";
const MAX_HIDDEN_MENUS: usize = 64;

impl HiddenMenus {
    /// 저장할 꼴로 고르고(차례·겹침) 확인한다. 항목 id는 웹만 알므로 꼴만 본다.
    pub fn checked(mut self) -> Result<Self, String> {
        for (role, menus) in [
            ("admin", &mut self.admin),
            ("operator", &mut self.operator),
            ("viewer", &mut self.viewer),
            ("auditor", &mut self.auditor),
        ] {
            menus.sort();
            menus.dedup();
            if menus.len() > MAX_HIDDEN_MENUS {
                return Err(format!(
                    "hidden_menus.{role}: at most {MAX_HIDDEN_MENUS} menu items"
                ));
            }
            for id in menus.iter() {
                let shape = (1..=40).contains(&id.len())
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
                if !shape {
                    return Err(format!(
                        "hidden_menus.{role}: {id:?} is not a menu item id (letters, digits and -)"
                    ));
                }
                if id == MENU_ALWAYS || (role == "admin" && id == MENU_ADMIN) {
                    return Err(format!("hidden_menus.{role}: {id} cannot be hidden"));
                }
            }
        }
        Ok(self)
    }
}

/// 감사 기록 설정(계획 151)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AuditSettings {
    /// 노드가 감사 로그를 쓰지 못할 때
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub on_failure: AuditOnFailure,
    /// 감사 기록을 남기는 기간(일, 90~3650). 지난 것은 지운다. 한 번 정하면 없앨 수 없다. 없으면(업그레이드한 클러스터) 노드 설정의
    /// 파일 수(`[audit] max_files`)로 지운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, minimum = 90, maximum = 3650)
    )]
    pub retention_days: Option<u32>,
}

/// 감사 기록을 남기는 기간의 범위(일). 아래 한도보다 새 기록은 디스크가 모자라도 지우지 않는다.
pub const MIN_AUDIT_RETENTION_DAYS: u32 = 90;
pub const MAX_AUDIT_RETENTION_DAYS: u32 = 3650;
/// 새 클러스터의 보존 기간(일)
pub const NEW_CLUSTER_AUDIT_RETENTION_DAYS: u32 = 365;

/// 노드가 감사 로그를 쓰지 못할 때 그 노드의 API가 하는 일
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum AuditOnFailure {
    /// 요청을 계속 처리하고 경보를 낸다(기본).
    #[default]
    Continue,
    /// 감사에 남는 요청을 503 `audit_unavailable`로 거절한다. HA·예약 작업·보통 읽기·로그인은 막지 않는다.
    Block,
}

impl AuditOnFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Block => "block",
        }
    }
}

/// 로컬 사용자의 비밀번호 정책(계획 127). 새로 정하는 비밀번호에 건다 — 이미 있는 비밀번호로는 그대로 로그인한다.
/// 기본값은 KISA 권고 "2종류 이상 10자 이상"을 채운다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PasswordPolicy {
    /// 최소 길이(글자, 8~128)
    #[serde(default = "default_min_length")]
    #[cfg_attr(feature = "openapi", schema(default = 10, minimum = 8, maximum = 128))]
    pub min_length: u32,
    /// 들어 있어야 할 문자 종류 수(1~4 — 영대문자·영소문자·숫자·특수문자)
    #[serde(default = "default_min_classes")]
    #[cfg_attr(feature = "openapi", schema(default = 2, minimum = 1, maximum = 4))]
    pub min_classes: u32,
    /// 다시 쓰지 못하는 앞선 비밀번호 수(0~24, 0은 끔). 지금 비밀번호는 늘 다시 쓰지 못한다.
    #[serde(default = "default_history")]
    #[cfg_attr(feature = "openapi", schema(default = 5, minimum = 0, maximum = 24))]
    pub history: u32,
    /// 최대 사용 기간(일, 0은 끔, 1~3650). 지나면 다음 로그인에 바꿔야 한다.
    #[serde(default = "default_max_age_days")]
    #[cfg_attr(feature = "openapi", schema(default = 90, minimum = 0, maximum = 3650))]
    pub max_age_days: u32,
    /// 이만큼 연속 실패하면 계정을 잠근다(0은 끔, 3~100)
    #[serde(default = "default_lockout_threshold")]
    #[cfg_attr(feature = "openapi", schema(default = 5, minimum = 0, maximum = 100))]
    pub lockout_threshold: u32,
    /// 잠금이 저절로 풀리기까지(분, 0은 관리자가 풀 때까지, ~1440)
    #[serde(default = "default_lockout_minutes")]
    #[cfg_attr(feature = "openapi", schema(default = 30, minimum = 0, maximum = 1440))]
    pub lockout_minutes: u32,
}

fn default_min_length() -> u32 {
    10
}
fn default_min_classes() -> u32 {
    2
}
fn default_history() -> u32 {
    5
}
fn default_max_age_days() -> u32 {
    90
}
fn default_lockout_threshold() -> u32 {
    5
}
fn default_lockout_minutes() -> u32 {
    30
}

impl Default for PasswordPolicy {
    fn default() -> Self {
        Self {
            min_length: default_min_length(),
            min_classes: default_min_classes(),
            history: default_history(),
            max_age_days: default_max_age_days(),
            lockout_threshold: default_lockout_threshold(),
            lockout_minutes: default_lockout_minutes(),
        }
    }
}

/// 비밀번호의 문자 종류: 영대문자·영소문자·숫자·그 밖(특수문자)
pub fn password_classes(password: &str) -> u32 {
    let mut classes = [false; 4];
    for c in password.chars() {
        let i = if c.is_ascii_uppercase() {
            0
        } else if c.is_ascii_lowercase() {
            1
        } else if c.is_ascii_digit() {
            2
        } else {
            3
        };
        classes[i] = true;
    }
    classes.iter().filter(|c| **c).count() as u32
}

/// 비밀번호 정책을 어긴 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordProblem {
    TooShort { min: u32 },
    TooLong,
    TooFewClasses { min: u32 },
}

impl std::fmt::Display for PasswordProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort { min } => write!(f, "the password must be at least {min} characters"),
            Self::TooLong => write!(
                f,
                "the password must be at most {MAX_PASSWORD_LEN} characters"
            ),
            Self::TooFewClasses { min } => write!(
                f,
                "the password must mix at least {min} of: upper-case letters, lower-case letters, digits, symbols"
            ),
        }
    }
}

/// 비밀번호의 최대 길이(글자). argon2에 아주 긴 입력을 넣지 못하게.
pub const MAX_PASSWORD_LEN: usize = 1024;

impl PasswordPolicy {
    /// 범위 검사(400 문구)
    pub fn check(&self) -> Result<(), String> {
        if !(8..=128).contains(&self.min_length) {
            return Err("passwords.min_length must be 8-128".into());
        }
        if !(1..=4).contains(&self.min_classes) {
            return Err("passwords.min_classes must be 1-4".into());
        }
        if self.history > 24 {
            return Err("passwords.history must be 0-24".into());
        }
        if self.max_age_days > 3650 {
            return Err("passwords.max_age_days must be 0-3650".into());
        }
        if self.lockout_threshold != 0 && !(3..=100).contains(&self.lockout_threshold) {
            return Err("passwords.lockout_threshold must be 0 or 3-100".into());
        }
        if self.lockout_minutes > 1440 {
            return Err("passwords.lockout_minutes must be 0-1440".into());
        }
        Ok(())
    }

    /// 새 비밀번호의 길이·종류를 본다.
    pub fn check_password(&self, password: &str) -> Result<(), PasswordProblem> {
        let len = password.chars().count();
        if len < self.min_length as usize {
            return Err(PasswordProblem::TooShort {
                min: self.min_length,
            });
        }
        if len > MAX_PASSWORD_LEN {
            return Err(PasswordProblem::TooLong);
        }
        if password_classes(password) < self.min_classes {
            return Err(PasswordProblem::TooFewClasses {
                min: self.min_classes,
            });
        }
        Ok(())
    }

    /// `changed_at`(0은 모름)에 정한 비밀번호가 `now`에 기간이 지났나
    pub fn expired(&self, changed_at: u64, now: u64) -> bool {
        self.max_age_days != 0
            && changed_at != 0
            && now >= changed_at + u64::from(self.max_age_days) * 86_400
    }
}

/// 웹 세션 정책(계획 127)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SessionPolicy {
    /// 사용자 활동이 이만큼 없으면 세션을 끝낸다(분, 0은 끔, 5~1440). API 토큰에는 걸지 않는다.
    #[serde(default = "default_idle_minutes")]
    #[cfg_attr(feature = "openapi", schema(default = 30, minimum = 0, maximum = 1440))]
    pub idle_minutes: u32,
}

fn default_idle_minutes() -> u32 {
    30
}

impl Default for SessionPolicy {
    fn default() -> Self {
        Self {
            idle_minutes: default_idle_minutes(),
        }
    }
}

impl SessionPolicy {
    pub fn check(&self) -> Result<(), String> {
        if self.idle_minutes != 0 && !(5..=1440).contains(&self.idle_minutes) {
            return Err("sessions.idle_minutes must be 0 or 5-1440".into());
        }
        Ok(())
    }
}

/// 로그인 경고문의 최대 길이(글자)
pub const MAX_LOGIN_NOTICE: usize = 2000;

/// 로그인 경고문(계획 127 — CC FTA_TAB, CSAP "사용 경고문")
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LoginNotice {
    /// 로그인 화면에 보일 글(글 그대로 — HTML 아님, 최대 2000자)
    pub text: String,
    /// 로그인 전에 읽었다고 체크해야 한다
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub require_ack: bool,
    /// 노드의 SSH·콘솔 로그인 앞에도 보인다(`/etc/issue`·`/etc/issue.net`·sshd `Banner`)
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: bool,
}

impl LoginNotice {
    pub fn check(&self) -> Result<(), String> {
        if self.text.trim().is_empty() {
            return Err(
                "login_notice.text must not be empty (send null to remove the notice)".into(),
            );
        }
        if self.text.chars().count() > MAX_LOGIN_NOTICE {
            return Err(format!(
                "login_notice.text must be at most {MAX_LOGIN_NOTICE} characters"
            ));
        }
        // 제어 문자는 줄바꿈·탭만(콘솔·SSH 배너로도 나간다)
        if self
            .text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err("login_notice.text must not contain control characters other than line breaks and tabs".into());
        }
        Ok(())
    }
}

/// 새 토큰에 기한을 주지 않을 때의 기본 기한(일, 계획 122 §1)
pub const DEFAULT_TOKEN_DAYS: u32 = 90;

/// API 토큰 정책(계획 122 §1)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ApiTokenPolicy {
    /// 새 토큰의 최대 기한(일, 1~3650)
    #[serde(default = "default_token_max_days")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 365, minimum = 1, maximum = 3650)
    )]
    pub max_days: u32,
    /// 기한 없는 새 토큰을 허용한다
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub allow_no_expiry: bool,
    /// 자동 교체 계열이 처음 발급부터 살 수 있는 기간(일, 0~3650 — 0은 제한 없음)
    #[serde(default = "default_token_max_days")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 365, minimum = 0, maximum = 3650)
    )]
    pub rotation_max_days: u32,
}

fn default_token_max_days() -> u32 {
    365
}

impl Default for ApiTokenPolicy {
    fn default() -> Self {
        Self {
            max_days: 365,
            allow_no_expiry: false,
            rotation_max_days: 365,
        }
    }
}

impl ApiTokenPolicy {
    /// 범위 검사(400 문구)
    pub fn check(&self) -> Result<(), String> {
        if !(1..=3650).contains(&self.max_days) {
            return Err("api_tokens.max_days must be 1-3650".into());
        }
        if self.rotation_max_days > 3650 {
            return Err("api_tokens.rotation_max_days must be 0-3650".into());
        }
        Ok(())
    }

    /// 기한을 주지 않은 새 토큰의 기한(일): 90일, 정책 최대가 더 짧으면 그것
    pub fn default_days(&self) -> u32 {
        DEFAULT_TOKEN_DAYS.min(self.max_days)
    }
}

/// 이미지 라이브러리 설정(계획 116 — 설계 §2 "어디에 저장하나")
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ImageSettings {
    /// 올리는 이미지의 기본 풀(StoragePool 이름). 없으면 화면이 공유 파일 → 공유 블록 → 로컬 차례로 권한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pool: Option<String>,
    /// 이 클러스터는 인터넷에 닿지 않는다(폐쇄망): 화면이 인터넷 카탈로그를 감춘다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub offline: bool,
}

impl ImageSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// ACME 동작 설정(계획 73 §11.3)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AcmeSettings {
    /// 포트 80 리스너가 도전 밖의 요청을 `https://{Host}:8006`으로 308 보낸다(끄면 404).
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub http_redirect: bool,
    /// 갱신 시각을 창 안에서 흩뜨린다(노드·인증서가 한꺼번에 주문하지 않게).
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub renew_jitter: bool,
}

impl Default for AcmeSettings {
    fn default() -> Self {
        Self {
            http_redirect: true,
            renew_jitter: true,
        }
    }
}

fn yes() -> bool {
    true
}

/// Prometheus 끝점 설정
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PrometheusSettings {
    /// 끄면 끝점이 404다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub enabled: bool,
}

/// 최적 배치 설정. 모든 값이 기본이면 [`SettingsSpec::placement`]를 쓰지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PlacementSettings {
    /// 점수 정책
    #[serde(default, skip_serializing_if = "is_default")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub policy: PlacementPolicy,
    /// 균형 조정기의 동작
    #[serde(default, skip_serializing_if = "is_default")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mode: PlacementMode,
    /// 불균형 문턱(정수 백분율 1~50). 노드 CPU·메모리 사용률 표준편차의 평균이 이것을 넘으면 옮기기를 찾는다.
    #[serde(
        default = "default_placement_threshold",
        skip_serializing_if = "is_default_threshold"
    )]
    #[cfg_attr(feature = "openapi", schema(default = 15, minimum = 1, maximum = 50))]
    pub threshold: u8,
}

impl Default for PlacementSettings {
    fn default() -> Self {
        PlacementSettings {
            policy: PlacementPolicy::default(),
            mode: PlacementMode::default(),
            threshold: DEFAULT_PLACEMENT_THRESHOLD,
        }
    }
}

/// 불균형 문턱의 기본값과 최댓값(백분율)
pub const DEFAULT_PLACEMENT_THRESHOLD: u8 = 15;
pub const MAX_PLACEMENT_THRESHOLD: u8 = 50;

fn default_placement_threshold() -> u8 {
    DEFAULT_PLACEMENT_THRESHOLD
}

fn is_default_threshold(threshold: &u8) -> bool {
    *threshold == DEFAULT_PLACEMENT_THRESHOLD
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl PlacementSettings {
    /// 범위(문턱 1~50) 안인지
    pub fn valid(&self) -> bool {
        (1..=MAX_PLACEMENT_THRESHOLD).contains(&self.threshold)
    }
}

/// 배치 점수 정책
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PlacementPolicy {
    /// CPU·메모리 여유가 많은 노드에 고르게 놓는다.
    #[default]
    Balance,
    /// 넘치지 않는 한 많이 쓴 노드에 모은다.
    Pack,
}

impl PlacementPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            PlacementPolicy::Balance => "balance",
            PlacementPolicy::Pack => "pack",
        }
    }
}

/// 균형 조정기의 동작
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PlacementMode {
    /// 계산하지 않는다.
    Off,
    /// 옮기기를 추천만 한다.
    #[default]
    Recommend,
    /// 스스로 라이브 마이그레이션한다.
    Auto,
}

impl PlacementMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PlacementMode::Off => "off",
            PlacementMode::Recommend => "recommend",
            PlacementMode::Auto => "auto",
        }
    }
}

/// HA 용량 예약: HA 가능 노드의 메모리 가운데 복구 자리로 비워 두는 몫.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum HaReserve {
    /// 메모리가 가장 큰 노드 N대(1~8)만큼
    Nodes(u8),
    /// 전체 메모리의 P%(1~90)
    Percent(u8),
}

/// 플랩 감지 설정(`SettingsSpec.ha_flap`, 계획 117 §b)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct HaFlap {
    /// 창 안의 리스 끊김이 이만큼이면 불안정(2~20, 기본 3)
    #[serde(default = "default_flap_count")]
    #[cfg_attr(feature = "openapi", schema(default = 3, minimum = 2, maximum = 20))]
    pub count: u32,
    /// 창(초, 60~86400, 기본 600)
    #[serde(default = "default_flap_window")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 600, minimum = 60, maximum = 86400)
    )]
    pub window_secs: u64,
    /// 불안정 노드의 켜진 HA VM을 라이브 마이그레이션으로 다른 노드에 미리 옮긴다(기본 아님).
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub premigrate: bool,
}

/// 플랩 문턱의 기본값과 범위
pub const DEFAULT_FLAP_COUNT: u32 = 3;
pub const MIN_FLAP_COUNT: u32 = 2;
pub const MAX_FLAP_COUNT: u32 = 20;
/// 플랩 창의 기본값과 범위(초)
pub const DEFAULT_FLAP_WINDOW_SECS: u64 = 600;
pub const MIN_FLAP_WINDOW_SECS: u64 = 60;
pub const MAX_FLAP_WINDOW_SECS: u64 = 86_400;

fn default_flap_count() -> u32 {
    DEFAULT_FLAP_COUNT
}

fn default_flap_window() -> u64 {
    DEFAULT_FLAP_WINDOW_SECS
}

impl Default for HaFlap {
    fn default() -> Self {
        Self {
            count: DEFAULT_FLAP_COUNT,
            window_secs: DEFAULT_FLAP_WINDOW_SECS,
            premigrate: false,
        }
    }
}

impl HaFlap {
    /// 범위 안인지
    pub fn valid(&self) -> bool {
        (MIN_FLAP_COUNT..=MAX_FLAP_COUNT).contains(&self.count)
            && (MIN_FLAP_WINDOW_SECS..=MAX_FLAP_WINDOW_SECS).contains(&self.window_secs)
    }
}

/// HA 용량 예약의 범위
pub const MAX_HA_RESERVE_NODES: u8 = 8;
pub const MAX_HA_RESERVE_PERCENT: u8 = 90;

impl HaReserve {
    /// 범위(노드 1~8, 백분율 1~90) 안인지
    pub fn valid(self) -> bool {
        match self {
            HaReserve::Nodes(n) => (1..=MAX_HA_RESERVE_NODES).contains(&n),
            HaReserve::Percent(p) => (1..=MAX_HA_RESERVE_PERCENT).contains(&p),
        }
    }
}

/// 대상 노드당 동시 시작 수의 기본값과 최댓값
pub const DEFAULT_HA_START_CONCURRENCY: u8 = 4;
pub const MAX_HA_START_CONCURRENCY: u8 = 32;
/// DR 실행의 동시 복원·시작 수 기본값과 상한(계획 76 — `dr::DEFAULT_MAX_PARALLEL`·`dr::MAX_PARALLEL`과 같다)
pub const DEFAULT_DR_PARALLEL: u8 = 4;
pub const MAX_DR_PARALLEL: u8 = 32;

/// 노드 정상 종료 정책(설계 §8). `systemctl stop`·업그레이드 재시작이 아니라 호스트가 꺼지는 중일 때만 쓴다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ShutdownPolicy {
    /// 재부팅이면 `freeze`, 전원 끄기면 `failover`
    #[default]
    Conditional,
    /// HA VM을 끄고 그 노드에 묶어 둔다(돌아오면 그 노드에서 다시 켠다).
    Freeze,
    /// HA VM을 끄고 리더가 다른 노드에서 켠다.
    Failover,
    /// 비우기로 VM을 미리 다른 노드로 옮긴다(남은 HA VM은 `failover`처럼).
    Migrate,
}

impl ShutdownPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            ShutdownPolicy::Conditional => "conditional",
            ShutdownPolicy::Freeze => "freeze",
            ShutdownPolicy::Failover => "failover",
            ShutdownPolicy::Migrate => "migrate",
        }
    }
}

/// 투표 멤버 상한의 기본값
pub const DEFAULT_VOTERS: u8 = 3;
/// 고를 수 있는 투표 멤버 상한(홀수라 표가 갈리지 않는다). 7은 쓰기마다 4대의 응답을 기다려 느리기만 해서
/// 뺐다(2026-12-21) — 저장된 7은 5로 본다. 1도 뺐다(계획 142): 노드 2대 이하는 상한과 상관없이 늘 1이고(대기 노드가
/// 넘겨받는다), 3대 이상에서 1은 노드 하나만 꺼져도 관리가 멈춘다 — 저장된 1은 3으로 본다.
pub const VOTER_LIMITS: [u8; 2] = [3, 5];

impl SettingsSpec {
    /// 라이브 마이그레이션 설정(계획 118). 없으면 기본값이다.
    pub fn migration(&self) -> crate::admission::MigrationSettings {
        self.migration.clone().unwrap_or_default()
    }

    /// 저장된 라이선스 키(옛 칸 `subscription`의 키가 먼저, 그다음 `licenses`)
    pub fn license_keys(&self) -> Vec<String> {
        self.subscription
            .iter()
            .chain(&self.licenses)
            .cloned()
            .collect()
    }

    /// 투표 멤버 상한. 옛 1은 3, 옛 7은 5, 없거나 고를 수 없는 값이면 기본값(3)이다.
    pub fn voter_limit(&self) -> usize {
        let n = match self.voters {
            Some(1) => Some(3),
            Some(7) => Some(5),
            n => n.filter(|n| VOTER_LIMITS.contains(n)),
        };
        usize::from(n.unwrap_or(DEFAULT_VOTERS))
    }

    /// 플랩 감지 설정. 없거나 범위 밖이면 기본값이다.
    pub fn ha_flap(&self) -> HaFlap {
        self.ha_flap.filter(HaFlap::valid).unwrap_or_default()
    }

    /// 노드 정상 종료 정책. 없으면 `conditional`이다.
    pub fn shutdown_policy(&self) -> ShutdownPolicy {
        self.shutdown_policy.unwrap_or_default()
    }

    /// 대상 노드당 동시 시작 수. 없거나 범위 밖이면 기본값(4)이다.
    pub fn ha_start_concurrency(&self) -> usize {
        let n = self
            .ha_start_concurrency
            .filter(|n| (1..=MAX_HA_START_CONCURRENCY).contains(n));
        usize::from(n.unwrap_or(DEFAULT_HA_START_CONCURRENCY))
    }

    /// DR 실행의 동시 복원·시작 수(계획 76). 없거나 범위 밖이면 기본값(4)이다.
    pub fn dr_max_parallel(&self) -> u32 {
        let n = self
            .dr_max_parallel
            .filter(|n| (1..=MAX_DR_PARALLEL).contains(n));
        u32::from(n.unwrap_or(DEFAULT_DR_PARALLEL))
    }

    /// Prometheus 끝점이 켜져 있는지(없으면 꺼짐)
    pub fn prometheus_enabled(&self) -> bool {
        self.prometheus.is_some_and(|p| p.enabled)
    }

    /// 최적 배치 설정. 없거나 범위 밖이면 기본값이다.
    pub fn placement(&self) -> PlacementSettings {
        self.placement.filter(|p| p.valid()).unwrap_or_default()
    }

    /// 스토리지 균형 설정(계획 192). 없거나 맞지 않으면 기본값(묶음 없음)이다.
    pub fn storage_balance(&self) -> crate::storage_balance::StorageBalanceSettings {
        self.storage_balance
            .clone()
            .filter(|s| s.check().is_ok())
            .unwrap_or_default()
    }

    /// 설정 이력 보존 한도. 없거나 범위 밖이면 기본값이다(상태 머신도 같은 규칙으로 읽는다).
    pub fn history(&self) -> HistorySettings {
        self.history.filter(|h| h.valid()).unwrap_or_default()
    }

    /// ACME 동작. 없으면 기본값이다.
    pub fn acme(&self) -> AcmeSettings {
        self.acme.unwrap_or_default()
    }

    /// 계량 설정(범위 밖 보존은 기본값). 없으면 아직 켜지 않은 것이다(상태 머신도 같은 규칙으로 읽는다).
    pub fn metering(&self) -> Option<MeteringSettings> {
        self.metering.map(MeteringSettings::effective)
    }

    /// 호스트 신뢰 설정. 없으면 `off`·기본 PCR이다.
    pub fn host_trust(&self) -> crate::host_trust::HostTrustSettings {
        self.host_trust.clone().unwrap_or_default()
    }

    /// API 토큰 정책(계획 122) — 없으면 기본값
    pub fn api_tokens(&self) -> ApiTokenPolicy {
        self.api_tokens.unwrap_or_default()
    }

    /// 비밀번호 정책(계획 127) — 없으면 기본값
    pub fn passwords(&self) -> PasswordPolicy {
        self.passwords.unwrap_or_default()
    }

    /// 감사 기록 설정(계획 151) — 없으면 기본값
    pub fn audit(&self) -> AuditSettings {
        self.audit.unwrap_or_default()
    }

    /// 세션 정책(계획 127) — 없으면 기본값
    pub fn sessions(&self) -> SessionPolicy {
        self.sessions.unwrap_or_default()
    }
}

impl ResourceSpec for SettingsSpec {
    const KIND: Kind = Kind::Settings;
    type Status = SettingsStatus;
}

/// 노드 업데이트 설정
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct UpdateSettings {
    /// 노드가 패키지를 받는 APT 저장소 채널
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub channel: Channel,
}

/// 업데이트 채널. APT 소스 파일의 `Components`가 된다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// 검증을 마친 릴리스
    #[default]
    Stable,
    /// 미리 써 보는 릴리스
    Testing,
    /// 구독한 클러스터용 릴리스. 고르려면 구독이 active여야 하고, 저장소는 구독 키로 인증한다.
    Enterprise,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Testing => "testing",
            Channel::Enterprise => "enterprise",
        }
    }
}

/// 텔레메트리 설정. 켜면 리더가 하루 한 번 클러스터 규모(이름·주소 없음)를 끝점에 보낸다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TelemetrySettings {
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub enabled: bool,
    /// 보낼 `https://` 주소. 없으면 빌드 값(`version::TELEMETRY_URL`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub endpoint: Option<String>,
}

impl TelemetrySettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SettingsStatus {
    /// 텔레메트리 상태. 처음 켤 때 생기고, 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub telemetry: Option<TelemetryStatus>,
    /// 경보 상태(계획 79). 기본 안전 규칙을 깐 뒤에 생기고, 없으면 쓰지 않는다(옛 노드도 푼다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub alerts: Option<AlertsStatus>,
    /// 기능 `overcommit`을 아는 판이 만든 클러스터다(계획 86 §4.4, 리뷰 I4): 만들 때 설정 `overcommit`에 추천값(×4.0·
    /// ×1.0)을 함께 썼다(같은 쓰기). 업그레이드한 클러스터에는 없고 기본값을 받지 않는다(한도 없는 옛 동작 — 화면이 권함).
    /// 이 표지가 있는데 `overcommit`이 없으면 사람이 끈 것이다. 만든 뒤에는 아무도 이 표지로 설정을 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub created_with_overcommit_defaults: bool,
}

/// 경보 상태(계획 79)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AlertsStatus {
    /// 리더가 기본 안전 규칙(`default-*`)을 깔았다. 한 번만 깔므로 지운 규칙은 다시 생기지 않는다.
    #[serde(default)]
    pub defaults_installed: bool,
    /// 리더가 용량 기본 규칙(계획 81 — `default-ha-capacity-insufficient`·`default-capacity-runway`)을 깔았다. 모든 노드가
    /// `capacity-forecast`를 알 때 한 번(이미 기본 규칙이 깔린 클러스터에도) 깐다. 옛 노드는 이 칸을 풀지 못하지만 그때
    /// 클러스터에는 옛 노드가 없다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub capacity_defaults_installed: bool,
    /// 리더가 깐 기본 규칙 이름(계획 82 — 뒤 판이 더한 기본 규칙만 한 번 더 깐다). 비었는데 `defaults_installed`면 계획 79의
    /// 규칙을 깐 것으로 읽는다. 옛 노드는 이 칸을 풀지 못하므로(모르는 칸 거절) 모든 노드가 `rule-builder`를 알 때만 쓴다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub defaults: Vec<String>,
}

/// 텔레메트리 상태
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TelemetryStatus {
    /// 보고에 붙는 무작위 id(UUID v4). 처음 켤 때 만들고, 꺼도 남는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub id: Option<Uuid>,
    /// 마지막으로 보낸 시각(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_sent_at: Option<u64>,
    /// 마지막 보내기가 실패한 이유
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_spec_means_the_stable_channel() {
        let spec: SettingsSpec = serde_json::from_str("{}").unwrap();
        assert_eq!(spec, SettingsSpec::default());
        assert_eq!(spec.updates.channel, Channel::Stable);
        let spec: SettingsSpec = serde_json::from_str(r#"{"updates":{}}"#).unwrap();
        assert_eq!(spec.updates.channel, Channel::Stable);
        assert_eq!(
            serde_json::to_value(SettingsSpec::default()).unwrap(),
            serde_json::json!({ "updates": { "channel": "stable" } })
        );
    }

    #[test]
    fn channels_are_lowercase() {
        for channel in [Channel::Stable, Channel::Testing, Channel::Enterprise] {
            assert_eq!(serde_json::to_value(channel).unwrap(), channel.as_str());
        }
        let spec: SettingsSpec =
            serde_json::from_str(r#"{"updates":{"channel":"testing"}}"#).unwrap();
        assert_eq!(spec.updates.channel, Channel::Testing);
        let spec: SettingsSpec =
            serde_json::from_str(r#"{"updates":{"channel":"enterprise"}}"#).unwrap();
        assert_eq!(spec.updates.channel, Channel::Enterprise);
        assert_eq!(Channel::Enterprise.as_str(), "enterprise");
        assert!(serde_json::from_str::<Channel>(r#""Testing""#).is_err());
        assert!(serde_json::from_str::<Channel>(r#""nightly""#).is_err());
    }

    /// 구독이 없으면 계획 32 노드가 쓰던 모양 그대로 쓰고, 있으면 함께 쓰고 푼다.
    #[test]
    fn subscription_is_written_only_when_set() {
        let spec = SettingsSpec {
            updates: UpdateSettings {
                channel: Channel::Testing,
            },
            subscription: None,
            licenses: vec![],
            telemetry: TelemetrySettings::default(),
            web_origins: vec![],
            api_names: vec![],
            voters: None,
            shutdown_policy: None,
            ha_reserve: None,
            ha_start_concurrency: None,
            ha_flap: None,
            placement: None,
            image_catalog: vec![],
            prometheus: None,
            two_factor: None,
            cpu: None,
            history: None,
            acme: None,
            dr_max_parallel: None,
            metering: None,
            overcommit: None,
            energy: None,
            gpu_policy: None,
            lockdown: None,
            host_trust: None,
            images: None,
            migration: None,
            api_tokens: None,
            passwords: None,
            sessions: None,
            login_notice: None,
            audit: None,
            wire_encryption: None,
            memory_reclaim: None,
            storage_balance: None,
            os_patches: None,
            hidden_menus: None,
        };
        assert_eq!(
            serde_json::to_value(&spec).unwrap(),
            serde_json::json!({ "updates": { "channel": "testing" } })
        );
        let spec = SettingsSpec {
            subscription: Some("opl1.a.b".into()),
            ..spec
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "updates": { "channel": "testing" }, "subscription": "opl1.a.b" })
        );
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
        // 계획 119: 키 목록도 있을 때만 쓰고, 옛 칸의 키가 앞에 온다.
        let spec = SettingsSpec {
            licenses: vec!["opl2.c.d".into()],
            ..spec
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["licenses"], serde_json::json!(["opl2.c.d"]));
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
        assert_eq!(
            spec.license_keys(),
            vec!["opl1.a.b".to_string(), "opl2.c.d".into()]
        );
    }

    /// 허용 출처도 비어 있으면 쓰지 않는다.
    #[test]
    fn web_origins_are_written_only_when_set() {
        assert_eq!(
            serde_json::to_value(SettingsSpec::default()).unwrap(),
            serde_json::json!({ "updates": { "channel": "stable" } })
        );
        let spec = SettingsSpec {
            web_origins: vec!["https://portal.example.com".into()],
            ..SettingsSpec::default()
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["web_origins"],
            serde_json::json!(["https://portal.example.com"])
        );
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
    }

    /// API 이름도 비어 있으면 쓰지 않는다.
    #[test]
    fn api_names_are_written_only_when_set() {
        let spec = SettingsSpec {
            api_names: vec!["orbivisor.example.com".into(), "192.168.0.200".into()],
            ..SettingsSpec::default()
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["api_names"],
            serde_json::json!(["orbivisor.example.com", "192.168.0.200"])
        );
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
        assert!(
            serde_json::to_value(SettingsSpec::default())
                .unwrap()
                .get("api_names")
                .is_none()
        );
    }

    /// 투표 멤버 상한도 없으면 쓰지 않고, 없거나 고를 수 없는 값이면 3이다(옛 7은 5).
    #[test]
    fn voters_are_written_only_when_set() {
        assert_eq!(SettingsSpec::default().voter_limit(), 3);
        let spec = SettingsSpec {
            voters: Some(3),
            ..SettingsSpec::default()
        };
        assert_eq!(spec.voter_limit(), 3);
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["voters"], 3);
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
        assert!(
            serde_json::to_value(SettingsSpec::default())
                .unwrap()
                .get("voters")
                .is_none()
        );
        let odd = SettingsSpec {
            voters: Some(4),
            ..SettingsSpec::default()
        };
        assert_eq!(odd.voter_limit(), 3);
        for (stored, limit) in [(1, 3), (7, 5)] {
            let spec = SettingsSpec {
                voters: Some(stored),
                ..SettingsSpec::default()
            };
            assert_eq!(spec.voter_limit(), limit);
        }
    }

    /// 종료 정책도 없으면 쓰지 않고 `conditional`이다. 값은 소문자다.
    #[test]
    fn shutdown_policy_is_written_only_when_set() {
        assert_eq!(
            SettingsSpec::default().shutdown_policy(),
            ShutdownPolicy::Conditional
        );
        assert!(
            serde_json::to_value(SettingsSpec::default())
                .unwrap()
                .get("shutdown_policy")
                .is_none()
        );
        for policy in [
            ShutdownPolicy::Conditional,
            ShutdownPolicy::Freeze,
            ShutdownPolicy::Failover,
            ShutdownPolicy::Migrate,
        ] {
            let spec = SettingsSpec {
                shutdown_policy: Some(policy),
                ..SettingsSpec::default()
            };
            let json = serde_json::to_value(&spec).unwrap();
            assert_eq!(json["shutdown_policy"], policy.as_str());
            let back = serde_json::from_value::<SettingsSpec>(json).unwrap();
            assert_eq!(back.shutdown_policy(), policy);
        }
        assert!(serde_json::from_str::<SettingsSpec>(r#"{"shutdown_policy":"Freeze"}"#).is_err());
        assert!(serde_json::from_str::<SettingsSpec>(r#"{"shutdown_policy":"ignore"}"#).is_err());
    }

    /// HA 용량 예약·동시 시작도 없으면 쓰지 않는다. 예약은 `{"nodes": N}`이나 `{"percent": P}`다.
    #[test]
    fn ha_reserve_and_start_concurrency_are_written_only_when_set() {
        let none = serde_json::to_value(SettingsSpec::default()).unwrap();
        assert!(none.get("ha_reserve").is_none(), "{none}");
        assert!(none.get("ha_start_concurrency").is_none(), "{none}");
        assert_eq!(SettingsSpec::default().ha_start_concurrency(), 4);

        let spec = SettingsSpec {
            ha_reserve: Some(HaReserve::Nodes(1)),
            ha_start_concurrency: Some(2),
            ..SettingsSpec::default()
        };
        assert_eq!(spec.ha_start_concurrency(), 2);
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["ha_reserve"], serde_json::json!({ "nodes": 1 }));
        assert_eq!(json["ha_start_concurrency"], 2);
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);

        let spec: SettingsSpec = serde_json::from_str(r#"{"ha_reserve":{"percent":25}}"#).unwrap();
        assert_eq!(spec.ha_reserve, Some(HaReserve::Percent(25)));
        for bad in [
            r#"{"ha_reserve":"none"}"#,
            r#"{"ha_reserve":{"nodes":1,"percent":2}}"#,
            r#"{"ha_reserve":{"hosts":1}}"#,
        ] {
            assert!(serde_json::from_str::<SettingsSpec>(bad).is_err(), "{bad}");
        }

        assert!(HaReserve::Nodes(1).valid() && HaReserve::Nodes(8).valid());
        assert!(!HaReserve::Nodes(0).valid() && !HaReserve::Nodes(9).valid());
        assert!(HaReserve::Percent(1).valid() && HaReserve::Percent(90).valid());
        assert!(!HaReserve::Percent(0).valid() && !HaReserve::Percent(91).valid());
        let odd = SettingsSpec {
            ha_start_concurrency: Some(0),
            ..SettingsSpec::default()
        };
        assert_eq!(odd.ha_start_concurrency(), 4);
    }

    /// 최적 배치 설정도 없으면 쓰지 않는다. 기본값인 필드는 빼고 쓰고, 빠진 필드는 기본값이며, 모르는 키는 거절한다.
    #[test]
    fn placement_is_written_only_when_set() {
        let none = serde_json::to_value(SettingsSpec::default()).unwrap();
        assert!(none.get("placement").is_none(), "{none}");
        assert_eq!(
            SettingsSpec::default().placement(),
            PlacementSettings::default()
        );
        let d = PlacementSettings::default();
        assert_eq!(
            (d.policy, d.mode, d.threshold),
            (PlacementPolicy::Balance, PlacementMode::Recommend, 15)
        );
        assert_eq!(serde_json::to_value(d).unwrap(), serde_json::json!({}));

        let spec = SettingsSpec {
            placement: Some(PlacementSettings {
                policy: PlacementPolicy::Pack,
                mode: PlacementMode::Auto,
                threshold: 20,
            }),
            ..SettingsSpec::default()
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["placement"],
            serde_json::json!({ "policy": "pack", "mode": "auto", "threshold": 20 })
        );
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
        assert_eq!(spec.placement().threshold, 20);

        let spec: SettingsSpec = serde_json::from_str(r#"{"placement":{"mode":"off"}}"#).unwrap();
        assert_eq!(
            spec.placement(),
            PlacementSettings {
                mode: PlacementMode::Off,
                ..PlacementSettings::default()
            }
        );
        for bad in [
            r#"{"placement":{"interval":300}}"#,
            r#"{"placement":{"policy":"spread"}}"#,
            r#"{"placement":{"mode":"Auto"}}"#,
            r#"{"placement":{"threshold":0.15}}"#,
        ] {
            assert!(serde_json::from_str::<SettingsSpec>(bad).is_err(), "{bad}");
        }
        // 범위 밖 문턱은 기본값으로 본다.
        let odd = SettingsSpec {
            placement: Some(PlacementSettings {
                threshold: 51,
                ..PlacementSettings::default()
            }),
            ..SettingsSpec::default()
        };
        assert_eq!(odd.placement(), PlacementSettings::default());
        for policy in [PlacementPolicy::Balance, PlacementPolicy::Pack] {
            assert_eq!(serde_json::to_value(policy).unwrap(), policy.as_str());
        }
        for mode in [
            PlacementMode::Off,
            PlacementMode::Recommend,
            PlacementMode::Auto,
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), mode.as_str());
        }
    }

    /// 텔레메트리도 기본값(꺼짐, 끝점 없음, 상태 없음)이면 계획 32 모양 그대로 쓴다.
    #[test]
    fn telemetry_is_written_only_when_set() {
        let spec = SettingsSpec {
            telemetry: TelemetrySettings {
                enabled: false,
                endpoint: None,
            },
            ..SettingsSpec::default()
        };
        assert_eq!(
            serde_json::to_value(&spec).unwrap(),
            serde_json::json!({ "updates": { "channel": "stable" } })
        );
        assert_eq!(
            serde_json::to_value(SettingsStatus::default()).unwrap(),
            serde_json::json!({})
        );

        let spec = SettingsSpec {
            telemetry: TelemetrySettings {
                enabled: true,
                endpoint: None,
            },
            ..SettingsSpec::default()
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "updates": { "channel": "stable" }, "telemetry": { "enabled": true } })
        );
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
        let spec = SettingsSpec {
            telemetry: TelemetrySettings {
                enabled: false,
                endpoint: Some("https://t.example/r".into()),
            },
            ..SettingsSpec::default()
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["telemetry"],
            serde_json::json!({ "enabled": false, "endpoint": "https://t.example/r" })
        );
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);

        let status = SettingsStatus {
            telemetry: Some(TelemetryStatus {
                id: Some(Uuid::nil()),
                last_sent_at: Some(5),
                last_error: None,
            }),
            alerts: None,
            created_with_overcommit_defaults: false,
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "telemetry": { "id": Uuid::nil(), "last_sent_at": 5 } })
        );
        assert_eq!(
            serde_json::from_value::<SettingsStatus>(json).unwrap(),
            status
        );
        // 기본 경보 규칙 표지(계획 79)는 깐 뒤에만 쓴다.
        let status = SettingsStatus {
            alerts: Some(AlertsStatus {
                defaults_installed: true,
                ..AlertsStatus::default()
            }),
            ..SettingsStatus::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "alerts": { "defaults_installed": true } })
        );
        assert_eq!(
            serde_json::from_value::<SettingsStatus>(json).unwrap(),
            status
        );
        // 용량 기본 규칙 표지(계획 81)도 깐 뒤에만 쓴다.
        let both = serde_json::json!({ "alerts": { "defaults_installed": true, "capacity_defaults_installed": true } });
        let status = serde_json::from_value::<SettingsStatus>(both.clone()).unwrap();
        assert!(status.alerts.as_ref().unwrap().capacity_defaults_installed);
        assert_eq!(serde_json::to_value(&status).unwrap(), both);
    }

    #[test]
    fn unknown_fields_are_rejected() {
        assert!(serde_json::from_str::<SettingsSpec>(r#"{"metrics":{}}"#).is_err());
        assert!(serde_json::from_str::<SettingsSpec>(r#"{"telemetry":{"interval":1}}"#).is_err());
        assert!(serde_json::from_str::<SettingsStatus>(r#"{"telemetry":{"sent":1}}"#).is_err());
        assert!(serde_json::from_str::<SettingsSpec>(r#"{"updates":{"mirror":"x"}}"#).is_err());
        assert!(serde_json::from_str::<SettingsStatus>(r#"{"x":1}"#).is_err());
    }

    #[test]
    fn settings_kind_is_settings() {
        assert_eq!(SettingsSpec::KIND, Kind::Settings);
        assert_eq!(serde_json::to_value(Kind::Settings).unwrap(), "settings");
    }

    #[test]
    fn image_catalog_is_written_only_when_set() {
        let old = r#"{"updates":{"channel":"stable"}}"#;
        let spec: SettingsSpec = serde_json::from_str(old).unwrap();
        assert!(spec.image_catalog.is_empty());
        assert_eq!(serde_json::to_string(&spec).unwrap(), old);

        let image = crate::image_catalog::builtin()[0].clone();
        let image = CatalogImage {
            id: "corp-ubuntu".into(),
            ..image
        };
        let spec = SettingsSpec {
            image_catalog: vec![image],
            ..SettingsSpec::default()
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["image_catalog"][0]["id"], "corp-ubuntu");
        assert_eq!(json["image_catalog"][0]["checksum"]["kind"], "sums");
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
    }

    /// 계획 62: 2FA 정책이 없으면 옛 모양 그대로 쓰고, 있으면 함께 쓰고 푼다.
    #[test]
    fn two_factor_is_written_only_when_set() {
        let old = r#"{"updates":{"channel":"stable"}}"#;
        let spec: SettingsSpec = serde_json::from_str(old).unwrap();
        assert_eq!(spec.two_factor, None);
        assert_eq!(serde_json::to_string(&spec).unwrap(), old);
        let spec = SettingsSpec {
            two_factor: Some(TwoFactorPolicy {
                roles: vec![crate::auth::Role::Admin],
                realms: vec!["local".into()],
                rp_id: None,
            }),
            ..SettingsSpec::default()
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["two_factor"],
            serde_json::json!({ "roles": ["admin"], "realms": ["local"] })
        );
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
        assert!(serde_json::from_str::<SettingsSpec>(r#"{"two_factor":{"sms":true}}"#).is_err());
    }

    /// Prometheus 설정이 없으면 옛 모양 그대로 쓰고, 있으면 함께 쓰고 푼다(옛 노드는 풀지 못하므로 API가 기능
    /// `metrics-history`로 막는다).
    #[test]
    fn prometheus_is_written_only_when_set() {
        let old = r#"{"updates":{"channel":"stable"}}"#;
        let spec: SettingsSpec = serde_json::from_str(old).unwrap();
        assert_eq!(spec.prometheus, None);
        assert!(!spec.prometheus_enabled());
        assert_eq!(serde_json::to_string(&spec).unwrap(), old);

        let spec = SettingsSpec {
            prometheus: Some(PrometheusSettings { enabled: true }),
            ..SettingsSpec::default()
        };
        assert!(spec.prometheus_enabled());
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["prometheus"], serde_json::json!({ "enabled": true }));
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);
        let off: SettingsSpec = serde_json::from_str(r#"{"prometheus":{}}"#).unwrap();
        assert_eq!(off.prometheus, Some(PrometheusSettings { enabled: false }));
        assert!(!off.prometheus_enabled());
        assert!(serde_json::from_str::<SettingsSpec>(r#"{"prometheus":{"port":9100}}"#).is_err());
    }

    /// 계획 73: 이력 한도·ACME 설정이 없으면 옛 모양 그대로 쓰고, 있으면 함께 쓰고 푼다. 범위 밖 한도는 기본값으로 읽는다.
    #[test]
    fn history_and_acme_are_written_only_when_set() {
        let old = r#"{"updates":{"channel":"stable"}}"#;
        let spec: SettingsSpec = serde_json::from_str(old).unwrap();
        assert_eq!((spec.history, spec.acme), (None, None));
        assert_eq!(spec.history(), HistorySettings::default());
        assert_eq!(spec.history().max_total_bytes(), 64 * 1024 * 1024);
        assert!(spec.acme().http_redirect && spec.acme().renew_jitter);
        assert_eq!(serde_json::to_string(&spec).unwrap(), old);

        let spec: SettingsSpec = serde_json::from_str(
            r#"{"history":{"max_per_resource":10},"acme":{"http_redirect":false}}"#,
        )
        .unwrap();
        let h = spec.history.unwrap();
        assert_eq!(
            (h.max_per_resource, h.max_age_days, h.max_total_mib),
            (10, 365, 64)
        );
        assert!(h.valid());
        assert_eq!(h.max_age_ms(), 365 * 86_400_000);
        assert!(!spec.acme().http_redirect && spec.acme().renew_jitter);
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(serde_json::from_value::<SettingsSpec>(json).unwrap(), spec);

        for bad in [
            r#"{"max_per_resource":9}"#,
            r#"{"max_per_resource":1001}"#,
            r#"{"max_age_days":6}"#,
            r#"{"max_total_mib":513}"#,
        ] {
            let h: HistorySettings = serde_json::from_str(bad).unwrap();
            assert!(!h.valid(), "{bad}");
            let spec = SettingsSpec {
                history: Some(h),
                ..SettingsSpec::default()
            };
            assert_eq!(spec.history(), HistorySettings::default(), "{bad}");
        }
        assert!(serde_json::from_str::<HistorySettings>(r#"{"rows":1}"#).is_err());
    }

    /// 계획 105: 호스트 신뢰는 있을 때만 쓰고, 없으면 `off`·기본 PCR로 읽는다.
    #[test]
    fn host_trust_is_written_only_when_set() {
        use crate::host_trust::{DEFAULT_PCRS, HostTrustMode, HostTrustSettings};
        let spec = SettingsSpec::default();
        assert_eq!(serde_json::to_value(&spec).unwrap().get("host_trust"), None);
        assert_eq!(spec.host_trust().mode, HostTrustMode::Off);
        assert_eq!(spec.host_trust().pcrs, DEFAULT_PCRS);
        let spec: SettingsSpec =
            serde_json::from_str(r#"{"host_trust":{"mode":"enforce","pcrs":[0,7]}}"#).unwrap();
        assert_eq!(
            spec.host_trust(),
            HostTrustSettings {
                mode: HostTrustMode::Enforce,
                pcrs: vec![0, 7],
                ..Default::default()
            }
        );
        assert!(
            serde_json::from_str::<SettingsSpec>(r#"{"host_trust":{"mode":"strict"}}"#).is_err()
        );
    }
}
