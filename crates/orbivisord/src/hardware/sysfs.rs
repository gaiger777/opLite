//! 파일로 읽는 원천(계획 82 §7.1): hwmon(온도·팬·전압·전력), EDAC(메모리 ECC 오류), mdraid(소프트웨어 RAID). 모두
//! 블로킹 읽기라 수집기가 `spawn_blocking`으로 부른다. 판정은 순수 함수([`temp_health`]·[`fan_health`]·[`md_health`])다.
//! 이유 글에는 재는 값(온도·RPM·전압·오류 수)을 넣지 않는다 — 문턱·종류만(계획 82 리뷰 1 B2: 이유는 노드 상태 요약에
//! 들어가므로 값만 바뀐 회차에 Raft 쓰기가 생기지 않게. 값은 지금 값 `HardwareLive`에만).

use std::collections::BTreeMap;
use std::path::Path;

use orbivisor_types::hardware::{ComponentKind, Health, Reading, SourceKind, Unit};

/// `path`의 첫 줄(앞뒤 공백 없이). 없거나 읽지 못하면 None.
fn text(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn number(path: &Path) -> Option<i64> {
    text(path)?.parse().ok()
}

/// `dir`의 `prefix<N>` 디렉터리(번호 순)
fn numbered(dir: &Path, prefix: &str) -> Vec<(u32, std::path::PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(u32, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n = name.strip_prefix(prefix)?.parse().ok()?;
            Some((n, e.path()))
        })
        .collect();
    out.sort();
    out
}

// ---------------------------------------------------------------------------------------------------------------
// hwmon
// ---------------------------------------------------------------------------------------------------------------

/// 온도의 단계: `crit` 이상 위험, `max` 이상 주의(문턱이 없으면 정상 — 칩이 알리는 것만 믿는다). 이유에는 문턱만이다.
pub fn temp_health(input: f64, max: Option<f64>, crit: Option<f64>) -> (Health, Option<String>) {
    match (crit, max) {
        (Some(c), _) if c > 0.0 && input >= c => (
            Health::Critical,
            Some(format!("at or above the critical threshold {c:.0} °C")),
        ),
        (_, Some(m)) if m > 0.0 && input >= m => (
            Health::Warning,
            Some(format!("at or above the max threshold {m:.0} °C")),
        ),
        _ => (Health::Ok, None),
    }
}

/// 팬의 단계. 알람이거나 최솟값보다 느리면 위험. RPM 0인데 최솟값이 없으면 None(꽂히지 않은 팬 헤더 — 부품이 아니다).
pub fn fan_health(rpm: i64, min: Option<i64>, alarm: bool) -> Option<(Health, Option<String>)> {
    if alarm {
        return Some((Health::Critical, Some("alarm".into())));
    }
    match min {
        Some(m) if m > 0 && rpm < m => {
            Some((Health::Critical, Some(format!("below the minimum {m} RPM"))))
        }
        None | Some(0) if rpm == 0 => None,
        _ => Some((Health::Ok, None)),
    }
}

/// hwmon 칩 이름 가운데 디스크 온도(노드 최고 온도 `temp_max_c`에서 뺀다)
fn is_drive_chip(name: &str) -> bool {
    name.starts_with("nvme") || name == "drivetemp"
}

/// hwmon 읽기: 부품과 CPU·보드 온도의 최댓값
#[derive(Debug, Default)]
pub struct Hwmon {
    pub readings: Vec<Reading>,
    pub temp_max_c: Option<f64>,
    /// 칩이 하나라도 있었다.
    pub found: bool,
}

/// `{sys}/class/hwmon/hwmon*`를 읽는다. 부품 id는 `<칩>[-k] <라벨>`(같은 이름의 칩이 여럿이면 둘째부터 `-1`·`-2`).
pub fn read_hwmon(sys: &Path) -> Hwmon {
    let mut out = Hwmon::default();
    let mut seen: BTreeMap<String, u32> = BTreeMap::new();
    for (_, chip) in numbered(&sys.join("class/hwmon"), "hwmon") {
        out.found = true;
        let name = text(&chip.join("name")).unwrap_or_else(|| "hwmon".into());
        let k = seen.entry(name.clone()).or_default();
        let chip_id = if *k == 0 {
            name.clone()
        } else {
            format!("{name}-{k}")
        };
        *k += 1;
        let label = |kind: &str, n: u32| {
            text(&chip.join(format!("{kind}{n}_label"))).unwrap_or_else(|| format!("{kind}{n}"))
        };
        let milli = |file: String| number(&chip.join(file)).map(|v| v as f64 / 1000.0);
        let files = inputs(&chip);
        for (kind, n) in files {
            let id = format!("{chip_id} {}", label(&kind, n));
            match kind.as_str() {
                "temp" => {
                    let Some(input) = milli(format!("temp{n}_input")) else {
                        continue;
                    };
                    let (health, reason) = temp_health(
                        input,
                        milli(format!("temp{n}_max")),
                        milli(format!("temp{n}_crit")),
                    );
                    if !is_drive_chip(&name) {
                        out.temp_max_c = Some(out.temp_max_c.map_or(input, |m: f64| m.max(input)));
                    }
                    out.readings.push(
                        Reading::new(ComponentKind::Temperature, id, SourceKind::Hwmon)
                            .health(health, reason)
                            .value(input, Unit::Celsius),
                    );
                }
                "fan" => {
                    let Some(rpm) = number(&chip.join(format!("fan{n}_input"))) else {
                        continue;
                    };
                    let alarm = number(&chip.join(format!("fan{n}_alarm"))).is_some_and(|a| a != 0);
                    let Some((health, reason)) =
                        fan_health(rpm, number(&chip.join(format!("fan{n}_min"))), alarm)
                    else {
                        continue;
                    };
                    out.readings.push(
                        Reading::new(ComponentKind::Fan, id, SourceKind::Hwmon)
                            .health(health, reason)
                            .value(rpm as f64, Unit::Rpm),
                    );
                }
                "in" => {
                    let Some(volts) = milli(format!("in{n}_input")) else {
                        continue;
                    };
                    let alarm = number(&chip.join(format!("in{n}_alarm"))).is_some_and(|a| a != 0);
                    let (health, reason) = if alarm {
                        (Health::Critical, Some("alarm".to_string()))
                    } else {
                        (Health::Ok, None)
                    };
                    out.readings.push(
                        Reading::new(ComponentKind::Voltage, id, SourceKind::Hwmon)
                            .health(health, reason)
                            .value(volts, Unit::Volts),
                    );
                }
                "power" => {
                    // 마이크로와트
                    let Some(uw) = number(&chip.join(format!("power{n}_input"))) else {
                        continue;
                    };
                    out.readings.push(
                        Reading::new(ComponentKind::Other, id, SourceKind::Hwmon)
                            .value(uw as f64 / 1e6, Unit::Watts),
                    );
                }
                _ => {}
            }
        }
    }
    out
}

/// 칩 디렉터리의 `<종류><N>_input`(종류·번호 순)
fn inputs(chip: &Path) -> Vec<(String, u32)> {
    let Ok(entries) = std::fs::read_dir(chip) else {
        return Vec::new();
    };
    let mut out: Vec<(String, u32)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix("_input")?;
            let (kind, n) = stem.split_at(stem.find(|c: char| c.is_ascii_digit())?);
            if !matches!(kind, "temp" | "fan" | "in" | "power") {
                return None;
            }
            Some((kind.to_string(), n.parse().ok()?))
        })
        .collect();
    out.sort();
    out
}

// ---------------------------------------------------------------------------------------------------------------
// EDAC
// ---------------------------------------------------------------------------------------------------------------

/// DIMM 하나의 오류 수(부팅 뒤 누적)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dimm {
    /// `dimm_label`(없으면 `mc0 dimm1`)
    pub id: String,
    pub ce: u64,
    pub ue: u64,
}

/// EDAC 읽기. 메모리 컨트롤러가 없으면(모듈 없음·VM) None.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edac {
    pub ce_total: u64,
    pub ue_total: u64,
    pub dimms: Vec<Dimm>,
}

/// `{sys}/devices/system/edac/mc/mc*`(DIMM은 `dimm*`, 옛 커널은 `rank*`)
pub fn read_edac(sys: &Path) -> Option<Edac> {
    let mcs = numbered(&sys.join("devices/system/edac/mc"), "mc");
    if mcs.is_empty() {
        return None;
    }
    let mut out = Edac::default();
    for (m, mc) in mcs {
        out.ce_total += number(&mc.join("ce_count")).unwrap_or(0).max(0) as u64;
        out.ue_total += number(&mc.join("ue_count")).unwrap_or(0).max(0) as u64;
        for prefix in ["dimm", "rank"] {
            for (d, dir) in numbered(&mc, prefix) {
                let label =
                    text(&dir.join("dimm_label")).unwrap_or_else(|| format!("mc{m} {prefix}{d}"));
                let count = |f: &str| number(&dir.join(f)).unwrap_or(0).max(0) as u64;
                out.dimms.push(Dimm {
                    id: label,
                    ce: count("dimm_ce_count"),
                    ue: count("dimm_ue_count"),
                });
            }
        }
    }
    Some(out)
}

/// DIMM의 단계: 정정 불가 오류가 있으면 위험, 지난 1시간에 정정 오류가 늘었으면 주의. 수는 이유에 넣지 않는다(요약의
/// `memory`가 1분에 한 번 싣는다).
pub fn dimm_health(ue: u64, ce_1h: u64) -> (Health, Option<String>) {
    if ue > 0 {
        (Health::Critical, Some("uncorrectable ECC errors".into()))
    } else if ce_1h > 0 {
        (
            Health::Warning,
            Some("corrected ECC errors in the last hour".into()),
        )
    } else {
        (Health::Ok, None)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// mdraid
// ---------------------------------------------------------------------------------------------------------------

/// md 배열 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdArray {
    pub name: String,
    pub array_state: Option<String>,
    pub degraded: u32,
    pub raid_disks: u32,
    pub sync_action: Option<String>,
}

/// `{sys}/block/md*/md`(컨테이너는 뺀다)
pub fn read_md(sys: &Path) -> Vec<MdArray> {
    let Ok(entries) = std::fs::read_dir(sys.join("block")) else {
        return Vec::new();
    };
    let mut out: Vec<MdArray> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with("md") {
                return None;
            }
            let md = e.path().join("md");
            if !md.is_dir() || text(&md.join("level")).as_deref() == Some("container") {
                return None;
            }
            Some(MdArray {
                array_state: text(&md.join("array_state")),
                degraded: number(&md.join("degraded")).unwrap_or(0).max(0) as u32,
                raid_disks: number(&md.join("raid_disks")).unwrap_or(0).max(0) as u32,
                sync_action: text(&md.join("sync_action")),
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 배열의 단계: 멈췄거나 깨졌으면 위험, 장치가 빠졌으면 주의(다시 짓는 중이면 그것도 적는다).
pub fn md_health(md: &MdArray) -> (Health, Option<String>) {
    if let Some(state @ ("broken" | "inactive")) = md.array_state.as_deref() {
        return (Health::Critical, Some(format!("array {state}")));
    }
    if md.degraded > 0 {
        let rebuilding = matches!(md.sync_action.as_deref(), Some("recover" | "resync"));
        return (
            Health::Warning,
            Some(format!(
                "degraded ({} of {} devices missing){}",
                md.degraded,
                md.raid_disks,
                if rebuilding { ", rebuilding" } else { "" }
            )),
        );
    }
    (Health::Ok, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, value: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{value}\n")).unwrap();
    }

    fn why_again() -> String {
        "at or above the critical threshold 100 °C".into()
    }

    #[test]
    fn temperature_follows_the_chip_thresholds() {
        assert_eq!(temp_health(50.0, None, None).0, Health::Ok);
        assert_eq!(
            temp_health(85.0, Some(80.0), Some(100.0)).0,
            Health::Warning
        );
        let (h, why) = temp_health(101.0, Some(80.0), Some(100.0));
        assert_eq!(h, Health::Critical);
        assert_eq!(why.unwrap(), "at or above the critical threshold 100 °C");
        // 값만 바뀌면 이유가 같다(요약이 같아 쓰지 않는다).
        assert_eq!(
            temp_health(105.0, Some(80.0), Some(100.0)).1,
            Some(why_again())
        );
        // 0인 문턱은 없는 것으로 본다(값을 채우지 않는 칩).
        assert_eq!(temp_health(40.0, Some(0.0), Some(0.0)).0, Health::Ok);
    }

    #[test]
    fn fans_without_a_minimum_at_zero_are_not_parts() {
        assert_eq!(fan_health(0, None, false), None);
        assert_eq!(fan_health(0, Some(0), false), None);
        assert_eq!(fan_health(1200, None, false), Some((Health::Ok, None)));
        assert_eq!(fan_health(0, Some(600), false).unwrap().0, Health::Critical);
        assert_eq!(fan_health(3000, None, true).unwrap().0, Health::Critical);
        assert_eq!(
            fan_health(100, Some(600), false),
            fan_health(200, Some(600), false)
        );
    }

    #[test]
    fn reads_hwmon_chips() {
        let dir = tempfile::tempdir().unwrap();
        let sys = dir.path();
        for (n, name) in [
            (0, "coretemp"),
            (1, "coretemp"),
            (2, "nvme"),
            (3, "nct6775"),
        ] {
            write(sys, &format!("class/hwmon/hwmon{n}/name"), name);
        }
        write(sys, "class/hwmon/hwmon0/temp1_label", "Package id 0");
        write(sys, "class/hwmon/hwmon0/temp1_input", "45000");
        write(sys, "class/hwmon/hwmon0/temp1_max", "80000");
        write(sys, "class/hwmon/hwmon0/temp1_crit", "100000");
        write(sys, "class/hwmon/hwmon1/temp1_label", "Package id 1");
        write(sys, "class/hwmon/hwmon1/temp1_input", "101000");
        write(sys, "class/hwmon/hwmon1/temp1_crit", "100000");
        write(sys, "class/hwmon/hwmon2/temp1_input", "120000");
        write(sys, "class/hwmon/hwmon3/fan1_input", "1500");
        write(sys, "class/hwmon/hwmon3/fan2_input", "0");
        write(sys, "class/hwmon/hwmon3/fan2_alarm", "1");
        write(sys, "class/hwmon/hwmon3/fan3_input", "0");
        write(sys, "class/hwmon/hwmon3/in0_input", "1200");
        write(sys, "class/hwmon/hwmon3/power1_input", "95000000");
        let hw = read_hwmon(sys);
        assert!(hw.found);
        // NVMe 온도(120)는 노드 최고 온도에서 뺀다.
        assert_eq!(hw.temp_max_c, Some(101.0));
        let got: Vec<(&str, Health)> = hw
            .readings
            .iter()
            .map(|r| (r.id.as_str(), r.health))
            .collect();
        assert_eq!(
            got,
            [
                ("coretemp Package id 0", Health::Ok),
                ("coretemp-1 Package id 1", Health::Critical),
                ("nvme temp1", Health::Ok),
                ("nct6775 fan1", Health::Ok),
                ("nct6775 fan2", Health::Critical),
                ("nct6775 in0", Health::Ok),
                ("nct6775 power1", Health::Ok),
            ]
        );
        assert_eq!(hw.readings[5].value, Some(1.2));
        assert_eq!(hw.readings[6].value, Some(95.0));
        assert!(!read_hwmon(&sys.join("none")).found);
    }

    #[test]
    fn reads_edac_counts() {
        let dir = tempfile::tempdir().unwrap();
        let sys = dir.path();
        assert_eq!(read_edac(sys), None);
        write(sys, "devices/system/edac/mc/mc0/ce_count", "3");
        write(sys, "devices/system/edac/mc/mc0/ue_count", "0");
        write(
            sys,
            "devices/system/edac/mc/mc0/dimm0/dimm_label",
            "CPU_SrcID#0_Ha#0_Chan#0_DIMM#0",
        );
        write(sys, "devices/system/edac/mc/mc0/dimm0/dimm_ce_count", "3");
        write(sys, "devices/system/edac/mc/mc0/dimm0/dimm_ue_count", "0");
        write(sys, "devices/system/edac/mc/mc0/dimm1/dimm_ce_count", "0");
        write(sys, "devices/system/edac/mc/mc0/dimm1/dimm_ue_count", "0");
        let edac = read_edac(sys).unwrap();
        assert_eq!((edac.ce_total, edac.ue_total), (3, 0));
        assert_eq!(edac.dimms[0].id, "CPU_SrcID#0_Ha#0_Chan#0_DIMM#0");
        assert_eq!(edac.dimms[1].id, "mc0 dimm1");
        assert_eq!(dimm_health(1, 0).0, Health::Critical);
        assert_eq!(dimm_health(0, 2).0, Health::Warning);
        assert_eq!(dimm_health(0, 0).0, Health::Ok);
        assert_eq!(dimm_health(0, 2), dimm_health(0, 9));
    }

    #[test]
    fn reads_md_arrays() {
        let dir = tempfile::tempdir().unwrap();
        let sys = dir.path();
        write(sys, "block/md0/md/array_state", "clean");
        write(sys, "block/md0/md/degraded", "1");
        write(sys, "block/md0/md/raid_disks", "2");
        write(sys, "block/md0/md/sync_action", "recover");
        write(sys, "block/md1/md/array_state", "active");
        write(sys, "block/md1/md/degraded", "0");
        write(sys, "block/md127/md/level", "container");
        write(sys, "block/sda/size", "1");
        let mds = read_md(sys);
        assert_eq!(mds.len(), 2);
        let (h, why) = md_health(&mds[0]);
        assert_eq!(h, Health::Warning);
        assert_eq!(
            why.unwrap(),
            "degraded (1 of 2 devices missing), rebuilding"
        );
        assert_eq!(md_health(&mds[1]).0, Health::Ok);
        let broken = MdArray {
            array_state: Some("inactive".into()),
            ..mds[1].clone()
        };
        assert_eq!(md_health(&broken).0, Health::Critical);
    }
}
