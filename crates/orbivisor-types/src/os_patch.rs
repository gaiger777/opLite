//! OS 보안 패치(계획 199): 노드와 게스트의 패키지 관리자가 알려 주는 보안 공지를 한 꼴([`OsPatchReport`])로 만든다.
//!
//! 판정은 배포판이 낸 공지만 쓴다(CVE를 버전으로 스스로 견주지 않는다). dnf는 `updateinfo`가 공지 id·심각도·CVE를 주고,
//! apt는 보안 저장소에서 오는 패키지만 알 수 있다(심각도 없음). 글은 바깥에서 온 것이므로 길이·개수·제어 문자를 자른다.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::advisory::AdvisorySeverity;
use crate::os_patch_cmd::{AptUpdate, apt_updates};

/// 한 보고에 담는 공지 수. 넘으면 심각한 것부터 담고 `truncated`가 true다.
pub const MAX_ADVISORIES: usize = 100;
/// 읽는 공지 수. 게스트가 준 목록이 끝없이 길 수 있다.
const MAX_PARSED: usize = 5_000;
/// 공지 하나에 담는 CVE·패키지 수(넘친 수는 `*_total`로 안다)
pub const MAX_ITEMS: usize = 12;
const MAX_TEXT: usize = 160;
/// 공지 하나와 보고 하나에 담는 CVE 설명의 수
const MAX_FLAWS: usize = 300;
const MAX_REPORT_FLAWS: usize = 2_000;
/// CVE 설명 한 줄의 길이
const MAX_SUMMARY: usize = 300;

/// 패키지 관리자
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PackageManager {
    Dnf,
    Apt,
}

/// 설치할 범위
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum OsPatchScope {
    /// 보안 공지가 있는 패키지만
    #[default]
    Security,
    /// 올릴 수 있는 모든 패키지
    All,
}

/// 클러스터 설정 `os_patches`: 노드들이 쓸 패치 원본
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct OsPatchSettings {
    /// 패치 파일로 쓸 ISO 볼륨. 없으면 노드마다 자기 OS의 저장소(인터넷이나 사내 미러)를 쓴다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source: Option<Uuid>,
}

/// 한 서버에서 받는 패키지 이름의 수. 겹침을 없앤 뒤에 센다.
pub const MAX_NAMES: usize = 10_000;

/// 패키지 이름만 고른다(정렬·겹침 없음, 서버 하나의 것). 이름은 셸 스크립트에 실리고 게스트가 준 것일 수도 있으므로 이름 꼴이 아니면 버린다.
/// Orbivisor 자신과 rpm의 키 항목은 뺀다.
pub fn plain_names<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let ok = |n: &&str| {
        n.len() <= 128
            && n.starts_with(|c: char| c.is_ascii_alphanumeric())
            && n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            && !n.starts_with("orbivisor")
            && *n != "gpg-pubkey"
    };
    let names: BTreeSet<&str> = names.map(str::trim).filter(ok).collect();
    (names.into_iter().take(MAX_NAMES))
        .map(str::to_string)
        .collect()
}

/// 확인하지 못한 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum OsPatchProblem {
    /// 저장소에 닿지 못했다(폐쇄망 — 패치 파일이나 사내 미러가 필요하다).
    Unreachable,
    /// 고른 패치 파일을 쓸 수 없다(다른 OS의 것, 패치 파일이 아님, 가진 노드에 닿지 못함).
    Source,
    /// 게스트 에이전트가 답하지 않는다.
    AgentMissing,
    /// 게스트 에이전트가 패치 명령을 모른다(옛 버전이나 qemu-guest-agent).
    AgentOld,
    /// 게스트의 에이전트 정책이 패치 명령을 막는다.
    AgentDenied,
    /// dnf도 apt도 없는 게스트(Windows 등)
    Unsupported,
    /// 그 밖의 명령 실패
    Failed,
}

impl OsPatchProblem {
    /// 패키지 관리자의 오류 글로 저장소에 닿지 못한 것인지 가른다(폐쇄망 안내를 보인다).
    pub fn of(error: &str) -> Self {
        const UNREACHABLE: &[&str] = &[
            "Failed to download metadata",
            "Cannot download",
            "Curl error",
            "Could not resolve",
            "Could not connect",
            "Failed to fetch",
            "no enabled repositories",
            "Cannot prepare internal mirrorlist",
        ];
        if UNREACHABLE.iter().any(|m| error.contains(m)) {
            Self::Unreachable
        } else {
            Self::Failed
        }
    }
}

/// 고칠 패키지 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FixedPackage {
    pub name: String,
    /// 이 공지를 고친 버전
    pub fixed: String,
}

/// 공지가 고치는 취약점 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OsFlaw {
    /// `CVE-2025-21737`
    pub cve: String,
    /// 배포판 공지에 적힌 한 줄 설명(`kernel: ceph: fix memory leak in ceph_mds_auth_match()`). 공지가 설명하지 않은 CVE는 비어 있다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub summary: String,
}

/// 아직 설치하지 않은 보안 공지
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OsAdvisory {
    /// 배포판의 공지 id(`RLSA-2026:105695`). apt는 패키지 이름이다.
    pub id: String,
    /// 심각도. apt는 알려 주지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub severity: Option<AdvisorySeverity>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub title: String,
    /// 공지가 나온 날(`2026-12-17`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub issued: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cves: Vec<String>,
    /// CVE 수(자르기 전)
    #[serde(default)]
    pub cves_total: u32,
    /// CVE마다의 설명. 커서 노드·VM의 상태에는 없고 `GET /nodes/{key}/os-patches`·`GET /vms/{key}/os-patches`에만 있다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub flaws: Vec<OsFlaw>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub packages: Vec<FixedPackage>,
    /// 패키지 수(자르기 전)
    #[serde(default)]
    pub packages_total: u32,
}

/// 심각도마다의 공지 수
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct SeverityCounts {
    pub critical: u32,
    pub high: u32,
    pub medium: u32,
    pub low: u32,
    /// 심각도를 모르는 것(apt)
    pub unrated: u32,
}

impl SeverityCounts {
    pub fn of(list: &[OsAdvisory]) -> Self {
        let mut c = Self::default();
        for a in list {
            *match a.severity {
                Some(AdvisorySeverity::Critical) => &mut c.critical,
                Some(AdvisorySeverity::High) => &mut c.high,
                Some(AdvisorySeverity::Medium) => &mut c.medium,
                Some(AdvisorySeverity::Low) => &mut c.low,
                None => &mut c.unrated,
            } += 1;
        }
        c
    }

    pub fn total(&self) -> u32 {
        self.critical + self.high + self.medium + self.low + self.unrated
    }

    /// 심각·중요. 경보와 화면의 빨간 수
    pub fn urgent(&self) -> u32 {
        self.critical + self.high
    }
}

/// 한 OS(노드 또는 게스트)의 보안 패치 상태
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct OsPatchReport {
    /// 확인한 시각(유닉스 초). 아직 확인하지 않았으면 None
    pub checked_at: Option<u64>,
    /// 패키지 관리자. dnf도 apt도 없으면 None(지원하지 않는 OS)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub manager: Option<PackageManager>,
    pub counts: SeverityCounts,
    /// 보안 공지. 심각한 것부터 [`MAX_ADVISORIES`]개
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub advisories: Vec<OsAdvisory>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub truncated: bool,
    /// 보안이 아닌 것까지 올릴 수 있는 패키지 수
    pub updates: u32,
    /// 보안 공지가 있는 패키지 수(이름마다 하나)
    pub security_packages: u32,
    /// 이 범위를 설치하면 재부팅이 필요할 것이다(커널·glibc 등이 있다). 예상일 뿐이고, 설치한 뒤에는 `reboot_required`를 본다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub expect_reboot: Option<OsPatchScope>,
    /// 설치한 패치가 재부팅해야 적용된다.
    pub reboot_required: bool,
    /// OS의 이름표(`rocky-10-aarch64`). 같은 이름표의 서버들은 패치 파일 하나를 함께 쓴다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub os: Option<String>,
    /// 확인할 때 쓴 패치 파일(ISO 볼륨 id). 없으면 그 OS의 저장소다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source: Option<Uuid>,
    /// 그 패치 파일을 만든 시각(`2026-12-31T04:00:00Z`). 그 뒤에 나온 공지는 알 수 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source_made: Option<String>,
    /// 쓴 원본에 보안 공지가 없다(배포판의 설치 DVD, 공지 정보가 없는 사내 미러). 취약점 수를 모르고, 모든 패키지를 올리는 것만 된다.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub advisories_missing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub problem: Option<OsPatchProblem>,
    /// 확인하지 못한 까닭(명령의 오류 끝). 있으면 공지는 지난 확인의 것이다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 패치 파일로 확인한 결과를 최신으로 볼 수 있는 기간(초). 웹 `patches/model.ts`의 `FRESH_FILE`과 같다.
const FRESH_FILE: i64 = 30 * 24 * 3600;

/// 패치 파일이 오래되었다([`OsPatchReport::source_made`]에서 30일): 그 뒤에 나온 공지를 모른다.
pub fn old_file(made: &str, now: u64) -> bool {
    made.parse::<jiff::Timestamp>()
        .is_ok_and(|made| now as i64 - made.as_second() > FRESH_FILE)
}

impl OsPatchReport {
    /// 찾은 공지로 만든 보고. 수를 센 뒤 자른다.
    pub fn found(manager: PackageManager, mut list: Vec<OsAdvisory>, now: u64) -> Self {
        let counts = SeverityCounts::of(&list);
        list.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| b.id.cmp(&a.id)));
        let truncated = list.len() > MAX_ADVISORIES;
        let reboot = (list.iter().flat_map(|a| &a.packages)).any(|p| needs_reboot(&p.name));
        list.truncate(MAX_ADVISORIES);
        let mut room = MAX_REPORT_FLAWS;
        for a in &mut list {
            a.flaws.truncate(room);
            room -= a.flaws.len();
        }
        Self {
            checked_at: Some(now),
            manager: Some(manager),
            counts,
            advisories: list,
            truncated,
            expect_reboot: reboot.then_some(OsPatchScope::Security),
            ..Self::default()
        }
    }

    /// 찾은 공지와 올릴 수 있는 모든 패키지의 이름으로 만든 보고
    fn assembled<'a>(
        manager: PackageManager,
        (list, security_packages): (Vec<OsAdvisory>, u32),
        all: impl Iterator<Item = &'a str>,
        now: u64,
    ) -> Self {
        let mut report = Self::found(manager, list, now);
        report.security_packages = security_packages;
        // Orbivisor 자신은 업데이트 파일의 몫이다.
        for name in all.filter(|n| !n.starts_with("orbivisor")) {
            report.updates += 1;
            if needs_reboot(name) && report.expect_reboot.is_none() {
                report.expect_reboot = Some(OsPatchScope::All);
            }
        }
        report
    }

    /// `updateinfo info`·`updateinfo list`·`repoquery --upgrades`의 출력으로
    ///
    /// 목록이 있는데 하나도 읽지 못하면 오류다: 공지가 없는 것으로 보이면 안 된다.
    ///
    /// 재부팅을 기다리면(`reboot_required`) 더 올릴 것이 없는 패키지의 공지는 뺀다: dnf는 새 커널로 켜기 전까지 설치한 커널의 공지도 준다.
    pub fn from_dnf(
        info: &str,
        list: &str,
        upgrades: &str,
        reboot_required: bool,
        now: u64,
    ) -> Result<Self, String> {
        let all: BTreeSet<&str> = (upgrades.lines().map(str::trim))
            .filter(|l| !l.is_empty())
            .collect();
        let waits = |line: &str| {
            let mut names = line.split_whitespace().filter_map(nevra);
            names.next().is_some_and(|(name, _)| !all.contains(name))
        };
        let list: String = (list.lines())
            .filter(|l| !(reboot_required && waits(l)))
            .flat_map(|l| [l, "\n"])
            .collect();
        let list = list.as_str();
        let found = parse_dnf(info, list);
        if found.0.is_empty()
            && let Some(line) =
                (list.lines()).find(|l| l.split_whitespace().any(|w| nevra(w).is_some()))
        {
            return Err(format!(
                "cannot read the advisory list of dnf: {}",
                clean(line)
            ));
        }
        Ok(Self {
            reboot_required,
            ..Self::assembled(PackageManager::Dnf, found, all.into_iter(), now)
        })
    }

    /// `apt-get -s dist-upgrade`의 출력으로
    pub fn from_apt(simulated: &str, now: u64) -> Self {
        let list = parse_apt(simulated).0;
        let packages = list.len() as u32;
        let updates = apt_updates(simulated);
        let all = updates.iter().map(|u| u.name);
        Self::assembled(PackageManager::Apt, (list, packages), all, now)
    }

    /// CVE의 설명을 뺀 것. 노드의 상태에는 이것만 둔다: 공지 하나에 수십 줄이라 노드 목록이 커진다.
    pub fn without_flaws(&self) -> Self {
        let mut brief = self.clone();
        for a in &mut brief.advisories {
            a.flaws = Vec::new();
        }
        brief
    }

    /// 공지를 뺀 것. VM의 상태에는 이것만 둔다(목록은 VM이 도는 노드에 있다).
    pub fn summary(&self) -> Self {
        Self {
            advisories: Vec::new(),
            truncated: self.truncated || !self.advisories.is_empty(),
            ..self.clone()
        }
    }

    /// 새 확인 `new`를 이것 위에 적는다. 확인하지 못했으면 지난 공지를 남기고 까닭만 바꾼다.
    pub fn followed_by(self, new: Self) -> Self {
        if new.error.is_none() {
            return new;
        }
        Self {
            checked_at: self.checked_at.or(new.checked_at),
            problem: new.problem,
            error: new.error,
            reboot_required: new.reboot_required,
            manager: new.manager.or(self.manager),
            os: new.os.or(self.os),
            source: new.source,
            ..self
        }
    }

    /// `scope`로 설치할 것이 있거나, 이미 설치한 것을 적용하려면 재부팅해야 한다.
    pub fn has_work(&self, scope: OsPatchScope) -> bool {
        self.reboot_required || self.packages(scope) > 0
    }

    /// `scope`로 올릴 패키지 수
    pub fn packages(&self, scope: OsPatchScope) -> u32 {
        match scope {
            OsPatchScope::Security => self.security_packages,
            OsPatchScope::All => self.updates,
        }
    }

    /// `scope`로 설치하면 재부팅할 것으로 본다.
    pub fn expects_reboot(&self, scope: OsPatchScope) -> bool {
        self.reboot_required
            || match self.expect_reboot {
                None => false,
                Some(OsPatchScope::Security) => true,
                Some(OsPatchScope::All) => scope == OsPatchScope::All,
            }
    }
}

/// 바꾸면 재부팅해야 하는 패키지. `dnf needs-restarting -r`이 보는 이름과 Debian·Ubuntu의 커널·C 라이브러리·systemd
pub fn needs_reboot(name: &str) -> bool {
    let name = name.split(':').next().unwrap_or(name);
    name.starts_with("linux-image")
        || matches!(
            name,
            "kernel"
                | "kernel-core"
                | "kernel-rt"
                | "kernel-64k"
                | "linux-firmware"
                | "microcode_ctl"
                | "glibc"
                | "libc6"
                | "systemd"
                | "dbus"
                | "dbus-broker"
                | "dbus-daemon"
        )
}

/// 한 줄로 만든 글(제어 문자를 빼고 [`MAX_TEXT`]자까지)
fn clean(s: &str) -> String {
    cut(s, MAX_TEXT)
}

fn cut(s: &str, max: usize) -> String {
    s.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

/// 공지 설명의 `* kernel: ceph: fix memory leak … (CVE-2025-21737)` 한 줄 → (설명, CVE들). 꼴이 다르면 None
fn flaw_line(line: &str) -> Option<(&str, impl Iterator<Item = &str>)> {
    let text = line.trim().strip_prefix("* ")?;
    let (summary, ids) = text.split_at(text.find("(CVE-")?);
    let ids = ids.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
    Some((summary, ids.filter(|w| w.starts_with("CVE-"))))
}

/// `name-[epoch:]version-release.arch` → (이름, 버전-릴리스). 꼴이 다르면 None
fn nevra(s: &str) -> Option<(&str, &str)> {
    let (rest, _arch) = s.rsplit_once('.')?;
    let (nv, _release) = rest.rsplit_once('-')?;
    let (name, _version) = nv.rsplit_once('-')?;
    let evr = &rest[name.len() + 1..];
    (!name.is_empty() && !evr.is_empty()).then_some((name, evr))
}

fn severity(word: &str) -> Option<AdvisorySeverity> {
    Some(match word {
        "Critical" => AdvisorySeverity::Critical,
        "Important" => AdvisorySeverity::High,
        "Moderate" => AdvisorySeverity::Medium,
        "Low" => AdvisorySeverity::Low,
        _ => return None,
    })
}

/// `LANG=C dnf -q updateinfo info --security`와 `… list --security`의 출력. 공지는 `list`가 정한다(`info`는 제목·날짜·CVE를 더한다).
/// (보안 공지, 그 공지들의 패키지 수 — 이름마다 하나)
pub fn parse_dnf(info: &str, list: &str) -> (Vec<OsAdvisory>, u32) {
    let mut names = BTreeSet::new();
    let mut found: BTreeMap<&str, OsAdvisory> = BTreeMap::new();
    for line in list.lines() {
        let mut words = line.split_whitespace();
        let (Some(id), Some(kind), Some(pkg)) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        let (Some(sev), Some((name, fixed))) = (kind.strip_suffix("/Sec."), nevra(pkg)) else {
            continue;
        };
        if found.len() >= MAX_PARSED && !found.contains_key(id) {
            continue;
        }
        let a = found.entry(id).or_insert_with(|| OsAdvisory {
            id: clean(id),
            severity: severity(sev),
            title: String::new(),
            issued: None,
            cves: Vec::new(),
            cves_total: 0,
            flaws: Vec::new(),
            packages: Vec::new(),
            packages_total: 0,
        });
        names.insert(name);
        a.packages_total += 1;
        if a.packages.len() < MAX_ITEMS {
            a.packages.push(FixedPackage {
                name: clean(name),
                fixed: clean(fixed),
            });
        }
    }
    let mut title = "";
    let mut now: Option<&mut OsAdvisory> = None;
    let mut key = "";
    let mut bars = 0;
    for line in info.lines() {
        if line.len() > 20 && line.bytes().all(|b| b == b'=') {
            bars += 1;
            continue;
        }
        // 막대 사이가 제목이다.
        if bars % 2 == 1 {
            title = line;
            now = None;
            continue;
        }
        let Some((k, v)) = line.split_once(": ") else {
            continue;
        };
        if !k.trim().is_empty() {
            key = k.trim();
        }
        match key {
            "Update ID" => {
                now = found.get_mut(v.trim());
                if let Some(a) = now.as_deref_mut() {
                    // "Critical: kernel security update" — 심각도는 따로 보인다.
                    let t = title.trim();
                    a.title = clean(
                        t.split_once(": ")
                            .filter(|(s, _)| severity(s).is_some())
                            .map_or(t, |(_, t)| t),
                    );
                }
            }
            "Updated" => {
                if let Some(a) = now.as_deref_mut() {
                    a.issued = v.split_whitespace().next().map(clean);
                }
            }
            "CVEs" => {
                if let Some(a) = now.as_deref_mut()
                    && v.trim().starts_with("CVE-")
                {
                    a.cves_total += 1;
                    if a.cves.len() < MAX_ITEMS {
                        a.cves.push(clean(v));
                    }
                    if a.flaws.len() < MAX_FLAWS {
                        a.flaws.push(OsFlaw {
                            cve: clean(v),
                            summary: String::new(),
                        });
                    }
                }
            }
            "Description" => {
                if let Some(a) = now.as_deref_mut()
                    && let Some((summary, ids)) = flaw_line(v)
                {
                    for id in ids {
                        if let Some(f) = a.flaws.iter_mut().find(|f| f.cve == id) {
                            f.summary = cut(summary, MAX_SUMMARY);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (found.into_values().collect(), names.len() as u32)
}

/// `LANG=C apt-get -s dist-upgrade`가 올리겠다는 것 가운데 보안 저장소의 것. (보안 공지, 올릴 패키지 수 전체)
pub fn parse_apt(simulate: &str) -> (Vec<OsAdvisory>, u32) {
    let all = apt_updates(simulate);
    let advisory = |u: &AptUpdate| OsAdvisory {
        id: clean(u.name),
        severity: None,
        title: String::new(),
        issued: None,
        cves: Vec::new(),
        cves_total: 0,
        flaws: Vec::new(),
        packages: vec![FixedPackage {
            name: clean(u.name),
            fixed: clean(u.version),
        }],
        packages_total: 1,
    };
    let found = all.iter().filter(|u| u.security).map(advisory).collect();
    (found, all.len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Rocky Linux 10.3(aarch64) svc01에서 2026-12-30에 받은 출력(공지 셋만 남기고 설명을 줄임)
    const INFO: &str = include_str!("../tests/fixtures/os-patch/dnf-info.txt");
    const LIST: &str = include_str!("../tests/fixtures/os-patch/dnf-list.txt");

    #[test]
    fn dnf_advisories_carry_severity_cves_and_fixed_packages() {
        let (list, packages) = parse_dnf(INFO, LIST);
        assert_eq!(list.len(), 3);
        assert!(packages > 3 && packages <= list.iter().map(|a| a.packages_total).sum());
        let r = OsPatchReport::found(PackageManager::Dnf, list, 7);
        assert_eq!(
            r.counts,
            SeverityCounts {
                critical: 1,
                high: 1,
                medium: 1,
                ..Default::default()
            }
        );
        // 커널 공지가 있으니 보안 패치만 설치해도 재부팅한다.
        assert!(r.expects_reboot(OsPatchScope::Security));
        let k = &r.advisories[0];
        assert_eq!(k.id, "RLSA-2026:105695");
        assert_eq!(k.severity, Some(AdvisorySeverity::Critical));
        assert_eq!(k.title, "kernel security, bug fix, and enhancement update");
        assert_eq!(k.issued.as_deref(), Some("2026-12-17"));
        assert_eq!(k.cves[0], "CVE-2026-46280");
        assert!(k.cves.len() == MAX_ITEMS && k.cves_total as usize > MAX_ITEMS);
        let core = k.packages.iter().find(|p| p.name == "kernel-core").unwrap();
        assert_eq!(core.fixed, "6.12.0-264.22.1.el10_3");
        // 설명 안의 "Security Fix(es): … (CVE-…)"는 CVE로 세지 않는다.
        assert!(r.advisories.iter().all(|a| a.cves_total < 200));
        // CVE는 모두 있고, 공지가 설명한 것은 그 설명이 붙는다.
        assert_eq!(k.flaws.len(), k.cves_total as usize);
        assert_eq!(
            k.flaws[0],
            OsFlaw {
                cve: "CVE-2026-46280".into(),
                summary: "kernel: lib: test_hmm: evict device pages on file close to avoid use-after-free".into(),
            }
        );
        let bluez = &r.advisories[1].flaws;
        assert_eq!(bluez.iter().filter(|f| f.summary.is_empty()).count(), 3);
        assert!(bluez[2].summary.starts_with("bluez: Stack Overflow in"));
        // 상태에는 설명을 두지 않는다.
        let brief = r.without_flaws();
        assert!(brief.advisories.iter().all(|a| a.flaws.is_empty()));
        assert_eq!(brief.advisories[0].cves, k.cves);
        assert!(!serde_json::to_string(&brief).unwrap().contains("flaws"));
    }

    /// 설명은 바깥에서 온 글이다: 한 줄에 CVE가 여럿일 수 있고, 목록에 없는 CVE나 꼴이 다른 줄은 버리며, 길이와 수를 자른다.
    #[test]
    fn flaw_summaries_are_matched_by_cve_and_cut() {
        let bar = "=".repeat(79);
        let long = "x".repeat(5000);
        let info = format!(
            "{bar}\n  Low: a\n{bar}\n  Update ID: X-1\n       CVEs: CVE-2026-1\n           : CVE-2026-2\n           \
             : CVE-2026-3\nDescription: Two at once\n           : * a: b\u{1b}[31m: both (CVE-2026-1, CVE-2026-2)\n           \
             : * a: other (CVE-2026-9)\n           : no bullet (CVE-2026-3)\n           : * {long} (CVE-2026-3)\n",
        );
        let list = "X-1 Low/Sec. a-1-2.noarch\n";
        let a = &parse_dnf(&info, list).0[0];
        let texts: Vec<_> = a.flaws.iter().map(|f| f.summary.as_str()).collect();
        assert_eq!(
            texts,
            ["a: b[31m: both", "a: b[31m: both", &long[..MAX_SUMMARY]]
        );

        let many = |id: usize| {
            let cves: String = (0..MAX_FLAWS + 5)
                .map(|i| format!("       CVEs: CVE-2026-{i}\n"))
                .collect();
            format!("{bar}\n  Low: a\n{bar}\n  Update ID: X-{id}\n{cves}")
        };
        let info: String = (0..20).map(many).collect();
        let list: String = (0..20)
            .map(|i| format!("X-{i} Low/Sec. a-1-2.noarch\n"))
            .collect();
        let r = OsPatchReport::found(PackageManager::Dnf, parse_dnf(&info, &list).0, 1);
        assert_eq!(r.advisories[0].flaws.len(), MAX_FLAWS);
        let all: usize = r.advisories.iter().map(|a| a.flaws.len()).sum();
        assert_eq!(all, MAX_REPORT_FLAWS);
    }

    #[test]
    fn names_with_dashes_and_epochs_are_split() {
        assert_eq!(
            nevra("dbus-common-1:1.14.10-6.el10_3.1.noarch"),
            Some(("dbus-common", "1:1.14.10-6.el10_3.1"))
        );
        assert_eq!(nevra("bluez"), None);
        assert_eq!(nevra("-1-2.x"), None);
        assert_eq!(nevra(""), None);
    }

    #[test]
    fn a_hostile_list_is_cut_and_cleaned() {
        let mut list = String::new();
        for i in 0..500 {
            list.push_str(&format!("X-{i} Low/Sec. a\u{1b}[31mb-1-2.x86_64\n"));
        }
        list.push_str("no\nX Important/Sec.\nY bugfix z-1-2.noarch\n");
        let r = OsPatchReport::found(PackageManager::Dnf, parse_dnf("", &list).0, 1);
        assert_eq!(r.counts.low, 500);
        assert_eq!(r.advisories.len(), MAX_ADVISORIES);
        assert!(r.truncated);
        assert_eq!(r.advisories[0].packages[0].name, "a[31mb");
        assert_eq!(clean(&"가".repeat(1000)).chars().count(), MAX_TEXT);
    }

    #[test]
    fn a_list_in_an_unknown_format_is_an_error_and_a_long_one_is_cut() {
        let e = OsPatchReport::from_dnf(
            "",
            "FEDORA-1 security Important a-1-2.fc99.x86_64 x\n",
            "a\n",
            false,
            1,
        );
        assert!(e.unwrap_err().starts_with("cannot read the advisory list"));
        for empty in ["", "Updating Subscription Management repositories.\n"] {
            let r = OsPatchReport::from_dnf("", empty, "a\n", false, 1).unwrap();
            assert_eq!((r.counts.total(), r.updates), (0, 1));
        }
        let long: String = (0..MAX_PARSED + 50)
            .map(|i| format!("X-{i} Low/Sec. a-1-2.noarch\n"))
            .collect();
        assert_eq!(parse_dnf("", &long).0.len(), MAX_PARSED);
    }

    /// dnf는 새 커널로 켜기 전까지 설치한 커널의 공지도 남은 것으로 준다. 더 올릴 것이 없고 재부팅을 기다리는 것은 세지 않는다.
    #[test]
    fn an_installed_kernel_that_waits_for_the_restart_is_not_counted() {
        let list = "A Critical/Sec. kernel-core-6.12-2.x86_64\n\
                    A Critical/Sec. kernel-tools-6.12-2.x86_64\n\
                    B Important/Sec. vim-minimal-9-2.x86_64\n";
        let counted = |upgrades, reboot| {
            let r = OsPatchReport::from_dnf("", list, upgrades, reboot, 1).unwrap();
            assert_eq!(r.reboot_required, reboot);
            (r.counts.critical, r.counts.high, r.security_packages)
        };
        assert_eq!(counted("vim-minimal\n", true), (0, 1, 1));
        assert_eq!(counted("", true), (0, 0, 0));
        // 커널보다 새 것이 또 나왔으면 센다.
        assert_eq!(counted("vim-minimal\nkernel-core\n", true), (1, 1, 2));
        // 재부팅을 기다리지 않는데 올릴 수 없는 것(막아 둔 패키지)은 숨기지 않는다.
        assert_eq!(counted("", false), (1, 1, 3));
    }

    #[test]
    fn repeated_names_do_not_push_out_others() {
        let many = std::iter::repeat_n("aaa", MAX_NAMES + 5).chain(["openssl"]);
        assert_eq!(plain_names(many), ["aaa", "openssl"]);
        let junk: Vec<String> = (0..MAX_NAMES + 5).map(|i| format!("a{i}")).collect();
        assert_eq!(
            plain_names(junk.iter().map(String::as_str)).len(),
            MAX_NAMES
        );
    }

    #[test]
    fn apt_counts_only_the_security_archive() {
        let (list, all) = parse_apt(
            "Reading package lists...\n\
             Inst openssl [3.5.1-1] (3.5.1-1+deb13u1 Debian-Security:13/stable-security [amd64])\n\
             Inst libssl3t64 [3.0.13] (3.0.14 Ubuntu:24.04/noble-updates, Ubuntu:24.04/noble-security [amd64])\n\
             Inst vim [2:9.1] (2:9.2 Debian:13.2/stable [amd64])\n\
             Conf openssl (3.5.1-1+deb13u1 Debian-Security:13/stable-security [amd64])\n",
        );
        assert_eq!(all, 3);
        let names: Vec<_> = list.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(names, ["openssl", "libssl3t64"]);
        assert_eq!(list[0].packages[0].fixed, "3.5.1-1+deb13u1");
        assert_eq!(SeverityCounts::of(&list).unrated, 2);
    }

    #[test]
    fn names_that_are_not_names_never_reach_the_script() {
        let from = [
            "openssl",
            "NAMES",
            "g++",
            "openssl",
            "a b",
            "$(reboot)",
            "-o",
            "*",
            "x;y",
            "orbivisor",
            "orbivisor-qemu-ft",
            "gpg-pubkey",
            "",
            "libstdc++6",
            "a\nb",
        ];
        let got = plain_names(from.into_iter());
        assert_eq!(got, ["NAMES", "g++", "libstdc++6", "openssl"]);
    }
}
