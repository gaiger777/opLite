//! 게스트 OS의 보안 패치(계획 199): 호스트가 게스트 에이전트에 시키는 일과 그 답. 답은 게스트가 준 것이므로 믿지 않는다 — 길이와 글자를
//! 자르고, 공지는 노드의 것과 같은 함수로 읽는다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::os_patch::{OsPatchProblem, OsPatchReport, OsPatchScope, plain_names};
use crate::os_patch_cmd::{OsName, shown_error};

/// 확인한 글 하나를 받는 한도
pub const MAX_SECTION: usize = 8 << 20;
const MAX_LOG: usize = 600;
/// 스냅샷을 두는 날의 한도
pub const MAX_KEEP_DAYS: u8 = 30;
/// 한 번에 패치하는 VM 수의 한도
pub const MAX_PARALLEL: u8 = 10;

/// 게스트에 패치를 설치하는 방법
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GuestPatchInstall {
    #[serde(default)]
    pub scope: OsPatchScope,
    /// 패치 파일(ISO 볼륨 id). VM에 읽기 전용 디스크로 잠깐 붙인다. 없으면 게스트의 저장소를 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source: Option<Uuid>,
    /// 패치가 재부팅해야 적용되면 VM을 다시 시작한다.
    #[serde(default)]
    pub reboot: bool,
    /// 먼저 스냅샷을 만들고, 성공하면 이만큼의 날 뒤에 지운다. 없으면 스냅샷을 만들지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 1, maximum = 30)
    )]
    pub snapshot_days: Option<u8>,
}

/// 에이전트에 하는 일 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum GuestPatchOp {
    /// 확인을 시작한다. `disk`면 붙인 패치 디스크로
    Check { disk: bool },
    /// 설치를 시작한다.
    Apply { scope: OsPatchScope, disk: bool },
    /// 도는 일이나 마지막 일의 상태
    Status,
    /// 확인한 글 `section`의 `offset`부터
    Read { section: String, offset: usize },
}

impl GuestPatchOp {
    /// 에이전트의 명령과 인자
    pub fn command(&self) -> (&'static str, Value) {
        match self {
            Self::Check { disk } => ("orbivisor-patch-check", json!({ "disk": disk })),
            Self::Apply { scope, disk } => (
                "orbivisor-patch-apply",
                json!({ "scope": scope, "disk": disk }),
            ),
            Self::Status => ("orbivisor-patch-status", json!({})),
            Self::Read { section, offset } => (
                "orbivisor-patch-status",
                json!({ "section": section, "offset": offset }),
            ),
        }
    }
}

/// 에이전트가 알린 상태
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuestPatchStatus {
    /// `check`나 `apply`. 에이전트가 다시 시작해 잊었으면 None
    pub op: Option<String>,
    pub running: bool,
    pub error: Option<String>,
    /// 설치 명령의 마지막 출력
    pub log: String,
    /// 부팅마다 다른 값
    pub boot_id: String,
    /// 설치한 새 커널로 아직 켜지 않았다.
    pub kernel_waits: bool,
    pub manager: Option<String>,
    pub os: Option<String>,
    pub advisories_missing: bool,
    /// 붙인 패치 파일을 만든 시각
    pub source_made: Option<String>,
    pub reboot_required: bool,
}

/// 게스트가 준 글: 끝에서 [`MAX_LOG`]자, 저장소의 계정과 제어 문자 없이
fn guest_text(s: &str) -> String {
    shown_error(s, MAX_LOG)
}

impl GuestPatchStatus {
    /// `orbivisor-patch-status`의 답. 꼴이 다른 칸은 빈 것으로 본다.
    pub fn from_agent(v: &Value) -> Self {
        let text = |key: &str| v[key].as_str().map(guest_text);
        let on = |key: &str| v[key].as_bool().unwrap_or(false);
        let one_of = |key: &str, known: &[&str]| text(key).filter(|t| known.contains(&t.as_str()));
        Self {
            op: one_of("op", &["check", "apply"]),
            running: on("running"),
            error: text("error").filter(|e| !e.is_empty()),
            log: text("log").unwrap_or_default(),
            boot_id: text("boot_id").unwrap_or_default(),
            kernel_waits: on("kernel_waits"),
            manager: one_of("manager", &["dnf", "apt"]),
            os: text("os").filter(|s| OsName::from_slug(s).is_some()),
            advisories_missing: on("advisories_missing"),
            source_made: text("source_made").filter(|s| s.len() <= 32),
            reboot_required: on("reboot_required"),
        }
    }

    /// 확인한 뒤에 받을 글
    pub fn sections(&self) -> &'static [&'static str] {
        match self.manager.as_deref() {
            Some("dnf") => &["list", "info", "upgrades", "names"],
            Some("apt") => &["simulated", "names"],
            _ => &[],
        }
    }

    /// 받은 글로 만든 보고와 설치된 패키지 이름. `source`는 확인할 때 쓴 패치 파일이다.
    pub fn report(
        &self,
        texts: &BTreeMap<&str, String>,
        source: Option<Uuid>,
        now: u64,
    ) -> Result<(OsPatchReport, Vec<String>), String> {
        let text = |name: &str| texts.get(name).map_or("", String::as_str);
        let mut report = if self.manager.as_deref() == Some("dnf") {
            OsPatchReport::from_dnf(
                text("info"),
                text("list"),
                text("upgrades"),
                self.reboot_required,
                now,
            )?
        } else {
            OsPatchReport::from_apt(text("simulated"), now)
        };
        report.reboot_required = self.reboot_required;
        report.os = self.os.clone();
        report.source = source;
        report.source_made = self.source_made.clone().filter(|_| source.is_some());
        report.advisories_missing = self.advisories_missing;
        Ok((report, plain_names(text("names").lines())))
    }
}

/// 에이전트가 거절한 말로 까닭을 가른다.
pub fn refusal(message: &str) -> OsPatchProblem {
    if message.contains("(CommandNotFound)") {
        OsPatchProblem::AgentOld
    } else if message.contains("denied by the agent policy") {
        OsPatchProblem::AgentDenied
    } else if message.contains("is unsupported on") || message.contains("neither dnf nor apt") {
        OsPatchProblem::Unsupported
    } else {
        OsPatchProblem::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_patch::PackageManager;

    #[test]
    fn what_the_guest_says_is_trimmed_and_unknown_values_are_dropped() {
        let s = GuestPatchStatus::from_agent(&json!({
            "op": "format", "running": true, "error": format!("a\u{1b}[31m\nb{}", "x".repeat(5000)),
            "manager": "$(reboot)", "os": "../../etc", "boot_id": 7,
        }));
        assert_eq!((s.op, s.manager, s.os), (None, None, None));
        assert!(s.running && s.boot_id.is_empty());
        let e = s.error.unwrap();
        assert!(e.chars().count() == 600 && !e.contains('\u{1b}'));
        assert_eq!(
            GuestPatchStatus::from_agent(&json!(null)),
            GuestPatchStatus::default()
        );
    }

    #[test]
    fn a_report_is_built_from_the_texts() {
        let s = GuestPatchStatus::from_agent(&json!({
            "op": "check", "manager": "dnf", "os": "rocky-10-x86_64", "reboot_required": true,
        }));
        assert_eq!(s.sections(), ["list", "info", "upgrades", "names"]);
        let texts = BTreeMap::from([
            (
                "list",
                "RLSA-2026:1 Critical/Sec. kernel-core-6.12.0-9.el10.x86_64\n".to_string(),
            ),
            ("upgrades", "kernel-core\nbash\norbivisor-agent\n".into()),
            ("names", "bash\n$(reboot)\nkernel-core\n".into()),
        ]);
        let (r, names) = s.report(&texts, None, 9).unwrap();
        assert_eq!(
            (r.counts.critical, r.updates, r.checked_at),
            (1, 2, Some(9))
        );
        assert_eq!(r.manager, Some(PackageManager::Dnf));
        assert!(r.reboot_required && r.expect_reboot == Some(OsPatchScope::Security));
        assert_eq!(names, ["bash", "kernel-core"]);
        let brief = r.summary();
        assert!(brief.advisories.is_empty() && brief.truncated);
        assert_eq!(brief.counts, r.counts);
    }

    #[test]
    fn refusals_are_told_apart() {
        for (m, p) in [
            (
                "guest agent error (CommandNotFound): The command orbivisor-patch-check has not been found",
                OsPatchProblem::AgentOld,
            ),
            (
                "The command orbivisor-patch-check has been disabled: denied by the agent policy",
                OsPatchProblem::AgentDenied,
            ),
            (
                "The command orbivisor-patch-check is unsupported on windows",
                OsPatchProblem::Unsupported,
            ),
            (
                "this OS has neither dnf nor apt",
                OsPatchProblem::Unsupported,
            ),
            ("another patch operation is running", OsPatchProblem::Failed),
        ] {
            assert_eq!(refusal(m), p, "{m}");
        }
    }
}
