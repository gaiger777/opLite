//! 제조사 프로필(계획 123 §4.1): 걷을 SNMP 열과 그 해석, 콘센트 켜기·끄기 OID. OID는 제조사 MIB(PowerNet-MIB, PDU2-MIB,
//! EATON-EPDU-MIB, VERTIV-V5-MIB)에서 옮겼다. 해석은 순수 함수라 걷기 결과로 시험한다.

use std::collections::{BTreeMap, BTreeSet};

use orbivisor_types::pdu::{MAX_OUTLET_WATTS, PduVendor};

use super::OutletReading;
use super::snmp::{Oid, Value, oid};

pub const SYS_DESCR: &str = "1.3.6.1.2.1.1.1.0";
pub const SYS_OBJECT_ID: &str = "1.3.6.1.2.1.1.2.0";

/// sysObjectID로 프로필을 찾는다(엔터프라이즈 번호).
pub fn detect(sys_object_id: &[u32]) -> Option<PduVendor> {
    match sys_object_id {
        [1, 3, 6, 1, 4, 1, 318, ..] => Some(PduVendor::Apc),
        [1, 3, 6, 1, 4, 1, 13742, ..] => Some(PduVendor::Raritan),
        [1, 3, 6, 1, 4, 1, 534, ..] => Some(PduVendor::Eaton),
        [1, 3, 6, 1, 4, 1, 21239, ..] => Some(PduVendor::Vertiv),
        _ => None,
    }
}

// APC PowerNet-MIB rPDU2
const APC_METERED: &str = "1.3.6.1.4.1.318.1.1.26.9.4.3.1";
const APC_SWITCHED_STATUS: &str = "1.3.6.1.4.1.318.1.1.26.9.2.3.1";
pub const APC_SWITCHED_CONTROL: &str = "1.3.6.1.4.1.318.1.1.26.9.2.4.1";
const APC_DEVICE_POWER: &str = "1.3.6.1.4.1.318.1.1.26.4.3.1.5";
// Raritan PDU2-MIB
const RARITAN_OUTLET_VALUE: &str = "1.3.6.1.4.1.13742.6.5.4.3.1.4";
const RARITAN_INLET_VALUE: &str = "1.3.6.1.4.1.13742.6.5.2.3.1.4";
const RARITAN_OUTLET_DIGITS: &str = "1.3.6.1.4.1.13742.6.3.5.4.1.7";
const RARITAN_INLET_DIGITS: &str = "1.3.6.1.4.1.13742.6.3.3.4.1.7";
const RARITAN_SWITCH: &str = "1.3.6.1.4.1.13742.6.4.1.2.1.2";
/// outletSwitchingState: on(7), off(8)
const RARITAN_SWITCH_STATE: &str = "1.3.6.1.4.1.13742.6.4.1.2.1.3";
/// Raritan 센서 종류: activePower, activeEnergy
const ACTIVE_POWER: u32 = 5;
const ACTIVE_ENERGY: u32 = 8;
// Eaton EATON-EPDU-MIB
const EATON_POWER: &str = "1.3.6.1.4.1.534.6.6.7.6.5.1";
const EATON_CONTROL: &str = "1.3.6.1.4.1.534.6.6.7.6.6.1";
const EATON_INPUT: &str = "1.3.6.1.4.1.534.6.6.7.3.4.1";
// Vertiv VERTIV-V5-MIB
const VERTIV_METER: &str = "1.3.6.1.4.1.21239.5.2.3.6.1";
const VERTIV_SWITCH: &str = "1.3.6.1.4.1.21239.5.2.3.5.1";

fn col(table: &str, n: u32) -> Oid {
    let mut o = oid(table);
    o.push(n);
    o
}

/// 한 회차에 함께 걷는 열
pub fn columns(vendor: PduVendor) -> Vec<Oid> {
    match vendor {
        PduVendor::Apc => vec![
            col(APC_METERED, 4),
            col(APC_METERED, 3),
            col(APC_METERED, 7),
            col(APC_METERED, 11),
            col(APC_SWITCHED_STATUS, 4),
            col(APC_SWITCHED_STATUS, 5),
            oid(APC_DEVICE_POWER),
        ],
        PduVendor::Raritan => vec![
            oid(RARITAN_OUTLET_VALUE),
            oid(RARITAN_INLET_VALUE),
            oid(RARITAN_SWITCH_STATE),
        ],
        PduVendor::Eaton => vec![
            col(EATON_POWER, 3),
            col(EATON_POWER, 4),
            col(EATON_CONTROL, 2),
            col(EATON_INPUT, 2),
            col(EATON_INPUT, 4),
        ],
        PduVendor::Vertiv => vec![
            col(VERTIV_METER, 12),
            col(VERTIV_METER, 15),
            col(VERTIV_SWITCH, 4),
        ],
        PduVendor::Auto | PduVendor::Redfish => Vec::new(),
    }
}

/// 회차 앞에 GET으로 읽는 값(Raritan 소수 자리 — 콘센트 1 센서 5·8, 입력 1 센서 5)
pub fn extra_gets(vendor: PduVendor) -> Vec<Oid> {
    match vendor {
        PduVendor::Raritan => vec![
            oid(&format!("{RARITAN_OUTLET_DIGITS}.1.1.{ACTIVE_POWER}")),
            oid(&format!("{RARITAN_OUTLET_DIGITS}.1.1.{ACTIVE_ENERGY}")),
            oid(&format!("{RARITAN_INLET_DIGITS}.1.1.{ACTIVE_POWER}")),
        ],
        _ => Vec::new(),
    }
}

/// 에너지 카운터가 감기는 값(Wh)
pub fn energy_wrap_wh(vendor: PduVendor) -> Option<f64> {
    match vendor {
        // INTEGER(부호 있는 32비트), 0.1 kWh
        PduVendor::Apc => Some(2_147_483_648.0 * 100.0),
        PduVendor::Raritan | PduVendor::Eaton | PduVendor::Vertiv => Some(4_294_967_296.0),
        PduVendor::Auto | PduVendor::Redfish => None,
    }
}

/// 에너지 카운터 한 눈금(Wh)
pub fn energy_resolution_wh(vendor: PduVendor, digits: &[u32]) -> f64 {
    match vendor {
        PduVendor::Apc => 100.0,
        PduVendor::Raritan => 10f64.powi(-(digits.get(1).copied().unwrap_or(0) as i32)),
        _ => 1.0,
    }
}

fn watts(v: &Value, scale: f64) -> Option<f64> {
    let w = v.as_i64()? as f64 * scale;
    (0.0..=MAX_OUTLET_WATTS).contains(&w).then_some(w)
}

fn energy(v: &Value, scale: f64) -> Option<f64> {
    let e = v.as_i64()?;
    (e >= 0).then_some(e as f64 * scale)
}

fn index_of(suffix: &[u32]) -> String {
    suffix
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

/// 앞 장치(1 또는 0)면 콘센트 번호만, 아니면 `장치.콘센트`
fn unit_outlet(unit: u32, outlet: u32, first: u32) -> String {
    if unit == first {
        outlet.to_string()
    } else {
        format!("{unit}.{outlet}")
    }
}

type Rows = [Vec<(Oid, Value)>];

fn slot(
    map: &mut BTreeMap<(u32, u32), OutletReading>,
    key: (u32, u32),
    id: String,
) -> &mut OutletReading {
    map.entry(key).or_insert_with(|| OutletReading {
        id,
        ..Default::default()
    })
}

fn column(rows: &Rows, i: usize) -> &[(Oid, Value)] {
    rows.get(i).map_or(&[], Vec::as_slice)
}

/// 걷기 결과(`columns`와 같은 차례)와 `extra_gets`의 값으로 콘센트 표·입력 W를 만든다. 콘센트는 id 차례.
pub fn parse(vendor: PduVendor, rows: &Rows, extra: &[i64]) -> (Vec<OutletReading>, Option<f64>) {
    let mut outlets: BTreeMap<(u32, u32), OutletReading> = BTreeMap::new();
    let mut inlet = None;
    match vendor {
        PduVendor::Apc => {
            // 행 색인 → 콘센트 번호(Number 열)
            let number = |c: usize| -> BTreeMap<Vec<u32>, u32> {
                column(rows, c)
                    .iter()
                    .filter_map(|(s, v)| Some((s.clone(), u32::try_from(v.as_i64()?).ok()?)))
                    .collect()
            };
            let metered = number(0);
            let switched = number(4);
            let get = |map: &BTreeMap<Vec<u32>, u32>, s: &Vec<u32>| map.get(s).copied();
            for (c, apply) in [(1usize, 0u8), (2, 1), (3, 2)] {
                for (s, v) in column(rows, c) {
                    let Some(n) = get(&metered, s) else { continue };
                    let o = slot(&mut outlets, (0, n), n.to_string());
                    match apply {
                        0 => o.name = v.as_text().filter(|t| !t.is_empty()),
                        1 => o.watts = watts(v, 1.0),
                        _ => o.energy_wh = energy(v, 100.0),
                    }
                }
            }
            for (s, v) in column(rows, 5) {
                let Some(n) = get(&switched, s) else { continue };
                let o = slot(&mut outlets, (0, n), n.to_string());
                o.on = match v.as_i64() {
                    Some(1) => Some(false),
                    Some(2) => Some(true),
                    _ => None,
                };
            }
            // 연결된 장치들은 콘센트 번호가 겹친다: 어느 장치의 상태인지 모르므로 모름으로 둔다(끄기도 거절 — `apc_control_row`).
            for numbers in [&metered, &switched] {
                let mut seen = BTreeSet::new();
                for n in numbers.values().filter(|n| !seen.insert(**n)) {
                    if let Some(o) = outlets.get_mut(&(0, *n)) {
                        o.on = None;
                    }
                }
            }
            // 0.01 kW → W(장치 여럿이면 합)
            let total: Vec<f64> = column(rows, 6)
                .iter()
                .filter_map(|(_, v)| watts(v, 10.0))
                .collect();
            inlet = (!total.is_empty()).then(|| total.iter().sum());
        }
        PduVendor::Raritan => {
            let scale =
                |i: usize| 10f64.powi(-(extra.get(i).copied().unwrap_or(0).clamp(0, 6) as i32));
            for (s, v) in column(rows, 0) {
                let [pdu, outlet, sensor] = s.as_slice() else {
                    continue;
                };
                if !matches!(*sensor, ACTIVE_POWER | ACTIVE_ENERGY) {
                    continue;
                }
                let o = slot(&mut outlets, (*pdu, *outlet), unit_outlet(*pdu, *outlet, 1));
                if *sensor == ACTIVE_POWER {
                    o.watts = watts(v, scale(0));
                } else {
                    o.energy_wh = energy(v, scale(1));
                }
            }
            for (s, v) in column(rows, 2) {
                let [pdu, outlet] = s.as_slice() else {
                    continue;
                };
                let o = slot(&mut outlets, (*pdu, *outlet), unit_outlet(*pdu, *outlet, 1));
                o.on = match v.as_i64() {
                    Some(7) => Some(true),
                    Some(8) => Some(false),
                    _ => None,
                };
            }
            let total: Vec<f64> = column(rows, 1)
                .iter()
                .filter(|(s, _)| matches!(s.as_slice(), [1, _, ACTIVE_POWER]))
                .filter_map(|(_, v)| watts(v, scale(2)))
                .collect();
            inlet = (!total.is_empty()).then(|| total.iter().sum());
        }
        PduVendor::Eaton => {
            for (c, apply) in [(0usize, 0u8), (1, 1), (2, 2)] {
                for (s, v) in column(rows, c) {
                    let [strap, outlet] = s.as_slice() else {
                        continue;
                    };
                    let o = slot(
                        &mut outlets,
                        (*strap, *outlet),
                        unit_outlet(*strap, *outlet, 0),
                    );
                    match apply {
                        0 => o.watts = watts(v, 1.0),
                        1 => o.energy_wh = energy(v, 1.0),
                        _ => {
                            o.on = match v.as_i64() {
                                Some(0) => Some(false),
                                Some(1) => Some(true),
                                _ => None,
                            }
                        }
                    }
                }
            }
            // 입력 줄 가운데 측정 종류가 total(4)인 것, 앞 장치(0)만
            let totals: Vec<&Vec<u32>> = column(rows, 3)
                .iter()
                .filter(|(s, v)| s.first() == Some(&0) && v.as_i64() == Some(4))
                .map(|(s, _)| s)
                .collect();
            let w: Vec<f64> = column(rows, 4)
                .iter()
                .filter(|(s, _)| totals.contains(&s))
                .filter_map(|(_, v)| watts(v, 1.0))
                .collect();
            inlet = (!w.is_empty()).then(|| w.iter().sum());
        }
        PduVendor::Vertiv => {
            for (c, apply) in [(0usize, 0u8), (1, 1), (2, 2)] {
                for (s, v) in column(rows, c) {
                    let key = (
                        s.first().copied().unwrap_or(0),
                        s.get(1).copied().unwrap_or(0),
                    );
                    let o = slot(&mut outlets, key, index_of(s));
                    match apply {
                        0 => o.watts = watts(v, 1.0),
                        1 => o.energy_wh = energy(v, 1.0),
                        _ => {
                            o.on = match v.as_i64() {
                                Some(1) => Some(true),
                                Some(2) => Some(false),
                                _ => None,
                            }
                        }
                    }
                }
            }
        }
        PduVendor::Auto | PduVendor::Redfish => {}
    }
    (outlets.into_values().collect(), inlet)
}

/// 콘센트 켜기·끄기의 OID와 값. APC는 제어 표의 행을 콘센트 번호로 찾아야 해서 `apc_row`를 받는다.
pub fn switch_target(
    vendor: PduVendor,
    outlet: &str,
    on: bool,
    apc_row: Option<&[u32]>,
) -> Result<(Oid, Value), String> {
    let parts: Vec<u32> = outlet
        .split('.')
        .map(|p| {
            p.parse()
                .map_err(|_| format!("outlet {outlet:?} is not a number"))
        })
        .collect::<Result<_, _>>()?;
    let unit = |first: u32| -> Result<(u32, u32), String> {
        match parts.as_slice() {
            [o] => Ok((first, *o)),
            [u, o] => Ok((*u, *o)),
            _ => Err(format!("outlet {outlet:?} is not a known outlet id")),
        }
    };
    Ok(match vendor {
        PduVendor::Apc => {
            let row = apc_row.ok_or_else(|| format!("outlet {outlet} has no switch on the PDU"))?;
            let mut o = col(APC_SWITCHED_CONTROL, 5);
            o.extend_from_slice(row);
            (o, Value::Int(if on { 1 } else { 2 }))
        }
        PduVendor::Raritan => {
            let (u, n) = unit(1)?;
            (
                oid(&format!("{RARITAN_SWITCH}.{u}.{n}")),
                Value::Int(i64::from(on)),
            )
        }
        PduVendor::Eaton => {
            let (u, n) = unit(0)?;
            let column = if on { 4 } else { 3 };
            (
                oid(&format!("{EATON_CONTROL}.{column}.{u}.{n}")),
                Value::Int(0),
            )
        }
        PduVendor::Vertiv => {
            let mut o = col(VERTIV_SWITCH, 6);
            o.extend(parts);
            (o, Value::Int(if on { 2 } else { 4 }))
        }
        PduVendor::Auto | PduVendor::Redfish => return Err("unknown PDU vendor".into()),
    })
}

/// APC 제어 표의 Number 열(행 색인을 찾으려고 걷는다)
pub fn apc_control_numbers() -> Oid {
    col(APC_SWITCHED_CONTROL, 4)
}

/// APC 제어 표(Number 열을 걸은 것)에서 콘센트의 행. 연결된 장치들에 같은 번호가 있으면 다른 서버의 콘센트를 끌 수 있으므로 오류다.
pub fn apc_control_row(rows: &[(Oid, Value)], outlet: &str) -> Result<Option<Oid>, String> {
    let mut found = rows
        .iter()
        .filter(|(_, v)| v.as_i64().is_some_and(|n| n.to_string() == outlet))
        .map(|(s, _)| s.clone());
    let row = found.next();
    if found.next().is_some() {
        return Err(format!(
            "outlet {outlet} exists on more than one linked unit; register each unit by its own address"
        ));
    }
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(cols: Vec<Vec<(&str, Value)>>) -> Vec<Vec<(Oid, Value)>> {
        cols.into_iter()
            .map(|c| c.into_iter().map(|(s, v)| (oid(s), v)).collect())
            .collect()
    }

    #[test]
    fn detects_vendors() {
        assert_eq!(
            detect(&oid("1.3.6.1.4.1.318.1.3.4.6")),
            Some(PduVendor::Apc)
        );
        assert_eq!(
            detect(&oid("1.3.6.1.4.1.13742.6")),
            Some(PduVendor::Raritan)
        );
        assert_eq!(
            detect(&oid("1.3.6.1.4.1.534.6.6.7")),
            Some(PduVendor::Eaton)
        );
        assert_eq!(
            detect(&oid("1.3.6.1.4.1.21239.42.1.32")),
            Some(PduVendor::Vertiv)
        );
        assert_eq!(detect(&oid("1.3.6.1.4.1.8072.3.2.10")), None);
    }

    #[test]
    fn parses_apc() {
        let r = rows(vec![
            // 행 1·2 → 콘센트 번호 1·2(metered), 행 7·8 → 1·2(switched)
            vec![("1", Value::Int(1)), ("2", Value::Int(2))],
            vec![
                ("1", Value::Str(b"svc01-a".to_vec())),
                ("2", Value::Str(b"".to_vec())),
            ],
            vec![("1", Value::Int(212)), ("2", Value::Int(-1))],
            vec![("1", Value::Int(1234)), ("2", Value::Int(0))],
            vec![("7", Value::Int(1)), ("8", Value::Int(2))],
            vec![("7", Value::Int(2)), ("8", Value::Int(1))],
            vec![("1", Value::Int(42))],
        ]);
        let (outlets, inlet) = parse(PduVendor::Apc, &r, &[]);
        assert_eq!(outlets.len(), 2);
        assert_eq!(outlets[0].id, "1");
        assert_eq!(outlets[0].name.as_deref(), Some("svc01-a"));
        assert_eq!(outlets[0].watts, Some(212.0));
        assert_eq!(outlets[0].energy_wh, Some(123_400.0));
        assert_eq!(outlets[0].on, Some(true));
        assert_eq!(outlets[1].watts, None);
        assert_eq!(outlets[1].name, None);
        assert_eq!(outlets[1].on, Some(false));
        assert_eq!(inlet, Some(420.0));
        let (o, v) = switch_target(PduVendor::Apc, "2", false, Some(&[8])).unwrap();
        assert_eq!(o, oid("1.3.6.1.4.1.318.1.1.26.9.2.4.1.5.8"));
        assert_eq!(v, Value::Int(2));
        assert!(switch_target(PduVendor::Apc, "2", true, None).is_err());
    }

    /// 연결된 APC 장치들은 콘센트 번호가 겹친다: 어느 장치의 것인지 모르므로 켜짐을 모른다고 하고 켜고 끄지 않는다.
    #[test]
    fn apc_outlet_numbers_shared_by_linked_units_are_ambiguous() {
        let one = |v: i64| ("1", Value::Int(v));
        let r = rows(vec![
            vec![one(3), ("2", Value::Int(4)), ("49", Value::Int(4))],
            vec![],
            vec![],
            vec![],
            vec![one(3), ("2", Value::Int(4)), ("49", Value::Int(3))],
            vec![one(2), ("2", Value::Int(1)), ("49", Value::Int(1))],
        ]);
        let (outlets, _) = parse(PduVendor::Apc, &r, &[]);
        // 3은 켜고 끄는 표에서, 4는 재는 표에서 겹친다.
        assert_eq!(outlets.len(), 2);
        assert!(outlets.iter().all(|o| o.on.is_none()), "{outlets:?}");

        let control = [
            (vec![1], Value::Int(3)),
            (vec![2], Value::Int(4)),
            (vec![49], Value::Int(3)),
        ];
        assert_eq!(apc_control_row(&control, "4"), Ok(Some(vec![2])));
        assert_eq!(apc_control_row(&control, "9"), Ok(None));
        assert!(apc_control_row(&control, "3").is_err());
    }

    #[test]
    fn parses_raritan_with_decimal_digits() {
        let r = rows(vec![
            vec![
                ("1.1.1", Value::Gauge32(13)),
                ("1.1.5", Value::Gauge32(1875)),
                ("1.1.8", Value::Gauge32(99_000)),
                ("1.2.5", Value::Gauge32(0)),
                ("2.3.5", Value::Gauge32(500)),
            ],
            vec![
                ("1.1.5", Value::Gauge32(4321)),
                ("1.1.4", Value::Gauge32(230)),
            ],
            // on(7), off(8), unavailable(-1)
            vec![
                ("1.1", Value::Int(7)),
                ("1.2", Value::Int(8)),
                ("2.3", Value::Int(-1)),
            ],
        ]);
        let (outlets, inlet) = parse(PduVendor::Raritan, &r, &[1, 0, 0]);
        let on: Vec<Option<bool>> = outlets.iter().map(|o| o.on).collect();
        assert_eq!(on, [Some(true), Some(false), None]);
        let ids: Vec<&str> = outlets.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["1", "2", "2.3"]);
        assert_eq!(outlets[0].watts, Some(187.5));
        assert_eq!(outlets[0].energy_wh, Some(99_000.0));
        assert_eq!(outlets[1].watts, Some(0.0));
        assert_eq!(inlet, Some(4321.0));
        assert_eq!(energy_resolution_wh(PduVendor::Raritan, &[1, 0]), 1.0);
        let (o, v) = switch_target(PduVendor::Raritan, "2.3", true, None).unwrap();
        assert_eq!(o, oid("1.3.6.1.4.1.13742.6.4.1.2.1.2.2.3"));
        assert_eq!(v, Value::Int(1));
    }

    #[test]
    fn parses_eaton_and_vertiv() {
        let r = rows(vec![
            vec![
                ("0.1", Value::Int(150)),
                ("0.2", Value::Int(-1)),
                ("1.1", Value::Int(90)),
            ],
            vec![("0.1", Value::Gauge32(5000)), ("0.2", Value::Gauge32(7))],
            vec![("0.1", Value::Int(1)), ("0.2", Value::Int(0))],
            vec![("0.1.1", Value::Int(1)), ("0.1.4", Value::Int(4))],
            vec![("0.1.1", Value::Int(100)), ("0.1.4", Value::Int(240))],
        ]);
        let (outlets, inlet) = parse(PduVendor::Eaton, &r, &[]);
        let ids: Vec<&str> = outlets.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["1", "2", "1.1"]);
        assert_eq!(outlets[0].watts, Some(150.0));
        assert_eq!(outlets[1].watts, None);
        assert_eq!(outlets[1].on, Some(false));
        assert_eq!(inlet, Some(240.0));
        let (o, v) = switch_target(PduVendor::Eaton, "2", true, None).unwrap();
        assert_eq!(o, oid("1.3.6.1.4.1.534.6.6.7.6.6.1.4.0.2"));
        assert_eq!(v, Value::Int(0));
        let (o, _) = switch_target(PduVendor::Eaton, "2", false, None).unwrap();
        assert_eq!(o, oid("1.3.6.1.4.1.534.6.6.7.6.6.1.3.0.2"));

        let r = rows(vec![
            vec![("1", Value::Gauge32(77)), ("2", Value::Gauge32(0))],
            vec![("1", Value::Gauge32(12_345))],
            vec![("1", Value::Int(1)), ("2", Value::Int(2))],
        ]);
        let (outlets, inlet) = parse(PduVendor::Vertiv, &r, &[]);
        assert_eq!(outlets.len(), 2);
        assert_eq!(
            (outlets[0].watts, outlets[0].energy_wh, outlets[0].on),
            (Some(77.0), Some(12_345.0), Some(true))
        );
        assert_eq!(outlets[1].on, Some(false));
        assert_eq!(inlet, None);
        let (o, v) = switch_target(PduVendor::Vertiv, "2", false, None).unwrap();
        assert_eq!(o, oid("1.3.6.1.4.1.21239.5.2.3.5.1.6.2"));
        assert_eq!(v, Value::Int(4));
        assert!(switch_target(PduVendor::Vertiv, "x", false, None).is_err());
    }
}
