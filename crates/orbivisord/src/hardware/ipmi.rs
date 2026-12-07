//! IPMI 센서와 이벤트 기록(`ipmitool sdr elist`·`sel elist`): 호스트 안(`/dev/ipmi0`, 자격 증명 없음)과 BMC에 LAN으로(82-5)
//! 같은 출력이다. 판정은 순수 함수다 — 문턱 센서는 상태 열(`ok`·`nc`·`cr`·`nr`, `ns`는 읽기 없음이라 뺀다), 이산 센서
//! (전원 공급 장치·드라이브·메모리·침입)는 사건 글(`Failure detected`·`Power Supply AC lost`·`Drive Fault` …)로 정한다.

use std::collections::BTreeSet;

use orbivisor_types::hardware::{ComponentKind, Health, Reading, Redundancy, SourceKind, Unit};

/// 센서 읽기 인자(연결 인자 뒤에 붙인다)
pub fn sdr_args() -> Vec<String> {
    ["sdr", "elist"].map(String::from).to_vec()
}

/// 이벤트 기록 읽기 인자
pub fn sel_args() -> Vec<String> {
    ["sel", "elist"].map(String::from).to_vec()
}

/// 센서 목록의 판정
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sensors {
    pub readings: Vec<Reading>,
    /// 전원 공급 장치 이중화 센서가 있으면 그 값
    pub psu_redundancy: Option<Redundancy>,
}

fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

/// 이산 센서 글의 단계(정상 글이면 None)
fn discrete_health(text: &str) -> Option<Health> {
    let t = lower(text);
    const CRITICAL: &[&str] = &[
        "failure detected",
        "ac lost",
        "out-of-range",
        "drive fault",
        "uncorrectable ecc",
        "non-recoverable",
        "redundancy lost",
        "fully redundant lost",
    ];
    const WARNING: &[&str] = &[
        "predictive failure",
        "correctable ecc",
        "non-critical",
        "redundancy degraded",
        "non-redundant",
        "intrusion",
        "rebuild",
    ];
    if CRITICAL.iter().any(|k| t.contains(k)) {
        Some(Health::Critical)
    } else if WARNING.iter().any(|k| t.contains(k)) {
        Some(Health::Warning)
    } else {
        None
    }
}

/// 엔티티 번호(`10.1`의 10)와 이름으로 부품 종류
fn kind_of(name: &str, entity: &str) -> ComponentKind {
    let n = lower(name);
    let entity: u32 = entity
        .split('.')
        .next()
        .and_then(|e| e.trim().parse().ok())
        .unwrap_or(0);
    let starts = |p: &str| n.starts_with(p);
    match entity {
        10 | 19 => ComponentKind::Psu,
        29 => ComponentKind::Fan,
        32 => ComponentKind::Memory,
        4 | 26 => ComponentKind::Disk,
        3 => ComponentKind::Processor,
        23 => ComponentKind::Chassis,
        _ if starts("ps") || n.contains("power supply") => ComponentKind::Psu,
        _ if n.contains("fan") => ComponentKind::Fan,
        _ if n.contains("dimm") => ComponentKind::Memory,
        _ if starts("drive") || starts("disk") || starts("hdd") => ComponentKind::Disk,
        _ if n.contains("intrusion") => ComponentKind::Chassis,
        _ => ComponentKind::Other,
    }
}

/// 읽기 열의 값과 단위(`45 degrees C`, `5880 RPM`, `12.10 Volts`, `140 Watts`, `0.60 Amps`)
fn value_of(reading: &str) -> Option<(f64, Unit, ComponentKind)> {
    let (number, unit) = reading.trim().split_once(' ')?;
    let value: f64 = number.parse().ok()?;
    let (unit, kind) = match unit.trim() {
        "degrees C" => (Unit::Celsius, ComponentKind::Temperature),
        "RPM" => (Unit::Rpm, ComponentKind::Fan),
        "Volts" => (Unit::Volts, ComponentKind::Voltage),
        "Watts" => (Unit::Watts, ComponentKind::Other),
        "Amps" => (Unit::Amps, ComponentKind::Other),
        "percent" => (Unit::Percent, ComponentKind::Other),
        _ => return None,
    };
    Some((value, unit, kind))
}

/// `ipmitool sdr elist`의 출력(`이름 | 번호 | 상태 | 엔티티 | 읽기`)
pub fn parse_sdr(out: &str, source: SourceKind) -> Sensors {
    let mut sensors = Sensors::default();
    let mut ids = BTreeSet::new();
    for line in out.lines() {
        let cols: Vec<&str> = line.split('|').map(str::trim).collect();
        let [name, number, status, entity, reading] = cols[..] else {
            continue;
        };
        if name.is_empty() || status == "ns" {
            continue;
        }
        if lower(name).contains("redundan") {
            let r = lower(reading);
            let value = if r.contains("fully redundant") && !r.contains("lost") {
                Redundancy::Ok
            } else if r.contains("lost") || r.contains("non-redundant") || r.contains("degraded") {
                Redundancy::Lost
            } else {
                Redundancy::Unknown
            };
            if kind_of(name, entity) == ComponentKind::Psu || lower(name).starts_with("ps") {
                sensors.psu_redundancy = Some(match (sensors.psu_redundancy, value) {
                    (Some(Redundancy::Lost), _) | (_, Redundancy::Lost) => Redundancy::Lost,
                    (_, v) => v,
                });
                continue;
            }
        }
        // 같은 이름이 둘이면 둘째부터 센서 번호를 붙인다.
        let id = if ids.insert(name.to_string()) {
            name.to_string()
        } else {
            format!("{name} ({number})")
        };
        let threshold = match status {
            "cr" => Some((Health::Critical, "critical threshold crossed")),
            "nr" => Some((Health::Critical, "non-recoverable threshold crossed")),
            "nc" => Some((Health::Warning, "non-critical threshold crossed")),
            _ => None,
        };
        let mut r = match value_of(reading) {
            Some((value, unit, kind)) => {
                let kind = match kind {
                    ComponentKind::Other => kind_of(name, entity),
                    k => k,
                };
                Reading::new(kind, id, source).value(value, unit)
            }
            None => Reading::new(kind_of(name, entity), id, source),
        };
        if let Some((health, why)) = threshold {
            r = r.health(health, Some(why.to_string()));
        } else if let Some(health) = discrete_health(reading) {
            r = r.health(health, Some(reading.to_string()));
        }
        sensors.readings.push(r);
    }
    sensors
}

/// 이벤트 기록 항목 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelEntry {
    pub id: u64,
    pub level: Health,
    pub text: String,
}

/// `ipmitool sel elist`의 출력(`번호 | 날짜 | 시각 | 센서 | 사건 | Asserted`). 해제(`Deasserted`)와 가벼운 항목은
/// `ok`다. 번호는 16진이다.
pub fn parse_sel(out: &str) -> Vec<SelEntry> {
    out.lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.split('|').map(str::trim).collect();
            if cols.len() < 5 {
                return None;
            }
            let id = u64::from_str_radix(cols[0], 16).ok()?;
            let rest = cols[3..].join(" | ");
            let deasserted = cols
                .last()
                .is_some_and(|c| c.eq_ignore_ascii_case("deasserted"));
            let level = if deasserted {
                Health::Ok
            } else {
                discrete_health(&rest).unwrap_or(Health::Ok)
            };
            Some(SelEntry {
                id,
                level,
                text: rest,
            })
        })
        .collect()
}

/// 마지막으로 본 번호 `last` 뒤의 새 항목(처음 읽음 — `last`가 None — 이면 하나도 없다). 기록을 지웠으면(가장 큰
/// 번호가 `last`보다 작음) 처음부터. 돌려주는 것은 (새 마지막 번호, 새 항목)이다.
pub fn new_entries(entries: &[SelEntry], last: Option<u64>) -> (Option<u64>, Vec<SelEntry>) {
    let max = entries.iter().map(|e| e.id).max();
    let Some(last) = last else {
        return (max, Vec::new());
    };
    let Some(max) = max else {
        return (Some(last), Vec::new());
    };
    let from = if max < last { None } else { Some(last) };
    let fresh = entries
        .iter()
        .filter(|e| from.is_none_or(|f| e.id > f))
        .cloned()
        .collect();
    (Some(max), fresh)
}

/// 노드 전체 전력 읽기 인자(계획 93-1 — DCMI, 연결 인자 뒤에 붙인다)
pub fn dcmi_args() -> Vec<String> {
    ["dcmi", "power", "reading"].map(String::from).to_vec()
}

/// `ipmitool dcmi power reading`의 지금 W(`Instantaneous power reading: 220 Watts`). BMC가 DCMI를 하지 않거나(줄 없음·
/// `Invalid command`) 전력 읽기가 꺼져 있으면(`Power reading state is: deactivated`·0 W) None — SDR W 센서로 내려간다.
pub fn parse_dcmi(out: &str) -> Option<f64> {
    let deactivated = out.lines().any(|l| {
        let l = lower(l);
        l.contains("power reading state is") && l.contains("deactivated")
    });
    if deactivated {
        return None;
    }
    let line = out.lines().find(|l| {
        lower(l)
            .trim_start()
            .starts_with("instantaneous power reading")
    })?;
    let (_, rest) = line.split_once(':')?;
    let watts: f64 = rest.split_whitespace().next()?.parse().ok()?;
    (watts.is_finite() && watts > 0.0).then_some(watts)
}

/// SDR의 W 센서로 노드 전체 전력(DCMI가 없을 때): 시스템 전체 센서(`Pwr Consumption`·`Total_Power`·`System Power` …)가
/// 있으면 그 값(여럿이면 가장 큰 것), 없으면 전원 공급 장치 입력 센서(`PS1 Input Power` …)의 합. 둘 다 없으면 None.
pub fn sdr_watts(readings: &[Reading]) -> Option<f64> {
    let watts: Vec<(String, f64)> = readings
        .iter()
        .filter(|r| r.unit == Some(Unit::Watts))
        .filter_map(|r| Some((lower(&r.id).replace('_', " "), r.value?)))
        .filter(|(_, w)| w.is_finite() && *w > 0.0)
        .collect();
    const TOTAL: &[&str] = &[
        "pwr consumption",
        "power consumption",
        "total power",
        "system power",
        "sys power",
    ];
    let total = watts
        .iter()
        .filter(|(n, _)| TOTAL.iter().any(|t| n.contains(t)))
        .map(|(_, w)| *w)
        .reduce(f64::max);
    if total.is_some() {
        return total;
    }
    let inputs: Vec<f64> = watts
        .iter()
        .filter(|(n, _)| n.starts_with("ps") && n.contains("input"))
        .map(|(_, w)| *w)
        .collect();
    (!inputs.is_empty()).then(|| inputs.iter().sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 계획 93-1 고정물: `ipmitool dcmi power reading`(지원·꺼짐·지원 안 함·0 W)
    #[test]
    fn dcmi_power_reading() {
        let ok = "
    Instantaneous power reading:                   220 Watts
    Minimum during sampling period:                 71 Watts
    Maximum during sampling period:                400 Watts
    Average power reading over sample period:      215 Watts
    IPMI timestamp:                           Thu Dec  7 10:00:00 2026
    Sampling period:                          00000005 Seconds.
    Power reading state is:                   activated
";
        assert_eq!(parse_dcmi(ok), Some(220.0));
        let off = ok.replace("activated", "deactivated");
        assert_eq!(parse_dcmi(&off), None);
        assert_eq!(
            parse_dcmi("DCMI request failed because: Invalid command (c1)\n"),
            None
        );
        assert_eq!(
            parse_dcmi("    Instantaneous power reading:     0 Watts\n"),
            None
        );
        assert_eq!(parse_dcmi(""), None);
        assert_eq!(dcmi_args(), ["dcmi", "power", "reading"]);
    }

    /// 계획 93-1: SDR W 센서 — 시스템 전체 센서가 있으면 그것, 없으면 PSU 입력의 합
    #[test]
    fn sdr_watts_prefers_the_total() {
        let s = parse_sdr(SDR, SourceKind::Ipmi);
        assert_eq!(sdr_watts(&s.readings), Some(140.0));
        let psus = parse_sdr(
            "\
PS1 Input Power  | 70h | ok  | 10.1 | 120 Watts
PS2 Input Power  | 71h | ok  | 10.2 | 110 Watts
PS2 Output Power | 72h | ok  | 10.2 | 95 Watts
CPU Power        | 73h | ok  |  3.1 | 60 Watts
",
            SourceKind::Ipmi,
        );
        assert_eq!(sdr_watts(&psus.readings), Some(230.0));
        let total = parse_sdr(
            "Total_Power      | 74h | ok  |  7.1 | 310 Watts\nPS1 Input Power  | 70h | ok  | 10.1 | 120 Watts\n",
            SourceKind::Ipmi,
        );
        assert_eq!(sdr_watts(&total.readings), Some(310.0));
        assert_eq!(
            sdr_watts(
                &parse_sdr(
                    "CPU1 Temp | 01h | ok | 3.1 | 45 degrees C\n",
                    SourceKind::Ipmi
                )
                .readings
            ),
            None
        );
    }

    const SDR: &str = "\
CPU1 Temp        | 01h | ok  |  3.1 | 45 degrees C
Inlet Temp       | 04h | nc  |  7.1 | 41 degrees C
Fan1A            | 30h | ok  | 29.1 | 5880 RPM
Fan2A            | 31h | cr  | 29.2 | 0 RPM
PS1 Status       | 63h | ok  | 10.1 | Presence detected
PS2 Status       | 64h | ok  | 10.2 | Presence detected, Power Supply AC lost
PS Redundancy    | 77h | ok  |  7.1 | Redundancy Lost
Fan Redundancy   | 75h | ok  |  7.1 | Fully Redundant
Pwr Consumption  | 78h | ok  |  7.1 | 140 Watts
Voltage 1        | 6Ch | ok  | 10.1 | 230 Volts
Temp             | 0Eh | ns  |  3.2 | Disabled
DIMM A1          | 0Bh | ok  | 32.64 | Presence Detected
Drive 0          | 80h | ok  | 26.1 | Drive Present, Drive Fault
Intrusion        | 73h | ok  | 23.1 |
Temp             | 0Fh | ok  |  3.2 | 50 degrees C
";

    #[test]
    fn sensors_take_their_kind_health_and_value() {
        let s = parse_sdr(SDR, SourceKind::Ipmi);
        assert_eq!(s.psu_redundancy, Some(Redundancy::Lost));
        let got: Vec<(&str, ComponentKind, Health)> = s
            .readings
            .iter()
            .map(|r| (r.id.as_str(), r.kind, r.health))
            .collect();
        assert_eq!(
            got,
            [
                ("CPU1 Temp", ComponentKind::Temperature, Health::Ok),
                ("Inlet Temp", ComponentKind::Temperature, Health::Warning),
                ("Fan1A", ComponentKind::Fan, Health::Ok),
                ("Fan2A", ComponentKind::Fan, Health::Critical),
                ("PS1 Status", ComponentKind::Psu, Health::Ok),
                ("PS2 Status", ComponentKind::Psu, Health::Critical),
                ("Fan Redundancy", ComponentKind::Fan, Health::Ok),
                ("Pwr Consumption", ComponentKind::Other, Health::Ok),
                ("Voltage 1", ComponentKind::Voltage, Health::Ok),
                ("DIMM A1", ComponentKind::Memory, Health::Ok),
                ("Drive 0", ComponentKind::Disk, Health::Critical),
                ("Intrusion", ComponentKind::Chassis, Health::Ok),
                ("Temp", ComponentKind::Temperature, Health::Ok),
            ]
        );
        assert_eq!(s.readings[3].value, Some(0.0));
        assert_eq!(s.readings[3].unit, Some(Unit::Rpm));
        assert_eq!(
            s.readings[5].reason.as_deref(),
            Some("Presence detected, Power Supply AC lost")
        );
        let fine = parse_sdr(
            "PS Redundancy | 77h | ok | 7.1 | Fully Redundant\n",
            SourceKind::Ipmi,
        );
        assert_eq!(fine.psu_redundancy, Some(Redundancy::Ok));
        assert!(fine.readings.is_empty());
    }

    #[test]
    fn sel_reports_only_new_entries() {
        let out = "\
   1 | 05/20/2025 | 10:00:01 | Power Supply PS2 | Failure detected | Asserted
   2 | 05/20/2025 | 10:05:00 | Power Supply PS2 | Failure detected | Deasserted
   a | 05/20/2025 | 11:00:00 | Memory DIMM A1 | Correctable ECC | Asserted
   b | 05/20/2025 | 11:00:01 | System Event | Log area reset/cleared | Asserted
";
        let entries = parse_sel(out);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].level, Health::Critical);
        assert_eq!(entries[1].level, Health::Ok);
        assert_eq!(entries[2].id, 10);
        assert_eq!(entries[2].level, Health::Warning);
        assert_eq!(entries[3].level, Health::Ok);
        // 처음 읽음: 지난 항목을 알리지 않고 번호만 기억한다.
        assert_eq!(new_entries(&entries, None), (Some(11), Vec::new()));
        let (last, fresh) = new_entries(&entries, Some(2));
        assert_eq!(last, Some(11));
        assert_eq!(fresh.iter().map(|e| e.id).collect::<Vec<_>>(), [10, 11]);
        // 기록을 지웠다(가장 큰 번호가 줄었다) — 모두 새것
        let (last, fresh) = new_entries(&entries[..1], Some(11));
        assert_eq!((last, fresh.len()), (Some(1), 1));
    }
}
