//! 디스크 SMART(`smartctl`, smartmontools 7.0 이상의 JSON): 장치 찾기(`--scan-open`)와 디스크마다 읽기(`-a -n standby`),
//! 단계 판정(순수 함수 [`judge`]). 재할당·대기·오프라인 정정 불가 섹터(ATA 5·197·198)는 처음 본 값을 기준으로 기억해
//! (`{data_dir}/hardware/smart.json`) 늘어났을 때만 주의다.

use std::collections::BTreeMap;

use orbivisor_types::hardware::{Health, SmartDetail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `--scan-open`이 찾은 장치
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// `/dev/sda`·`/dev/bus/0`
    pub name: String,
    /// `-d`에 넘길 형식(`sat`·`nvme`·`megaraid,3`)
    pub kind: String,
}

impl Device {
    /// 부품 id(`sda`·`nvme0`, RAID 뒤 디스크는 `bus/0 megaraid,3`)
    pub fn id(&self) -> String {
        let base = self.name.strip_prefix("/dev/").unwrap_or(&self.name);
        if self.kind.contains(',') {
            format!("{base} {}", self.kind)
        } else {
            base.to_string()
        }
    }

    /// 읽기 인자
    pub fn args(&self) -> Vec<String> {
        [
            "--json=c", "-a", "-n", "standby", "-d", &self.kind, &self.name,
        ]
        .map(String::from)
        .to_vec()
    }
}

/// 장치 찾기 인자
pub fn scan_args() -> Vec<String> {
    ["--scan-open", "--json=c"].map(String::from).to_vec()
}

/// `smartctl --scan-open --json`의 장치(같은 장치를 두 번 내면 하나만)
pub fn parse_scan(out: &str) -> Result<Vec<Device>, String> {
    let v: Value =
        serde_json::from_str(out).map_err(|_| "smartctl --scan-open: not JSON".to_string())?;
    let mut devices: Vec<Device> = v["devices"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|d| {
                    Some(Device {
                        name: d["name"].as_str()?.to_string(),
                        kind: d["type"].as_str().unwrap_or("auto").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    devices.dedup();
    Ok(devices)
}

/// 디스크 하나의 읽기
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    /// 잠든 디스크(`-n standby`) — 지난 값을 둔다.
    Standby,
    /// SMART를 읽지 못함(지원 안 함·장치 열기 실패)
    Unsupported(String),
    /// 읽은 것과 기준 열쇠([`baseline_key`] — 시리얼·WWN, 없으면 None)
    Detail(SmartDetail, Option<String>),
}

/// SMART 기준의 열쇠: 시리얼(`serial_number`), 없으면 WWN. 장치 이름(`sda`)이 바뀌어도 같은 디스크의 기준을 잇는다
/// (계획 82 리뷰 1). 둘 다 없으면 None — 수집기가 장치 이름을 쓴다.
pub fn baseline_key(v: &Value) -> Option<String> {
    if let Some(serial) = v["serial_number"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(format!("serial {serial}"));
    }
    let w = &v["wwn"];
    match (w["naa"].as_u64(), w["oui"].as_u64(), w["id"].as_u64()) {
        (Some(naa), Some(oui), Some(id)) => Some(format!("wwn {naa:x} {oui:06x} {id:09x}")),
        _ => None,
    }
}

fn attr(table: &Value, id: u64) -> Option<u64> {
    table
        .as_array()?
        .iter()
        .find(|a| a["id"].as_u64() == Some(id))?["raw"]["value"]
        .as_u64()
}

/// `smartctl --json=c -a -n standby` 한 디스크의 출력(종료 상태는 비트 — 판정 비트가 서도 JSON을 읽는다)
pub fn parse_disk(out: &str, code: Option<i32>) -> Read {
    let Ok(v) = serde_json::from_str::<Value>(out) else {
        return Read::Unsupported("smartctl gave no JSON".into());
    };
    let messages: Vec<&str> = v["smartctl"]["messages"]
        .as_array()
        .map(|m| m.iter().filter_map(|m| m["string"].as_str()).collect())
        .unwrap_or_default();
    if messages
        .iter()
        .any(|m| m.contains("STANDBY") || m.contains("SLEEP"))
    {
        return Read::Standby;
    }
    // 비트 1: 장치를 열지 못함
    if code.is_some_and(|c| c & 0b10 != 0) {
        return Read::Unsupported("cannot open the device".into());
    }
    let nvme = &v["nvme_smart_health_information_log"];
    let table = &v["ata_smart_attributes"]["table"];
    let detail = SmartDetail {
        model: v["model_name"].as_str().map(str::to_string),
        protocol: v["device"]["protocol"]
            .as_str()
            .map(|p| p.to_ascii_lowercase()),
        passed: v["smart_status"]["passed"].as_bool(),
        temperature_c: v["temperature"]["current"]
            .as_f64()
            .or_else(|| nvme["temperature"].as_f64()),
        power_on_hours: v["power_on_time"]["hours"].as_u64(),
        reallocated: attr(table, 5),
        pending: attr(table, 197),
        offline_uncorrectable: attr(table, 198),
        wear_percent: nvme["percentage_used"].as_u64().map(|p| p.min(255) as u8),
        critical_warning: nvme["critical_warning"].as_u64().map(|w| w as u8),
        media_errors: nvme["media_errors"].as_u64(),
    };
    if detail.passed.is_none() && table.is_null() && nvme.is_null() {
        return Read::Unsupported("SMART is not supported".into());
    }
    Read::Detail(detail, baseline_key(&v))
}

/// 섹터 수의 기준(처음 본 값). 늘어나면 주의다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    #[serde(default)]
    pub reallocated: u64,
    #[serde(default)]
    pub pending: u64,
    #[serde(default)]
    pub offline_uncorrectable: u64,
}

impl Baseline {
    pub fn of(d: &SmartDetail) -> Self {
        Self {
            reallocated: d.reallocated.unwrap_or(0),
            pending: d.pending.unwrap_or(0),
            offline_uncorrectable: d.offline_uncorrectable.unwrap_or(0),
        }
    }
}

/// 기준 열쇠(시리얼·WWN, 없으면 디스크 id) → 기준(파일 `smart.json`)
pub type Baselines = BTreeMap<String, Baseline>;

/// 디스크의 단계: 전체 판정 실패·NVMe 마모 100 % 이상은 위험, NVMe 경고 비트·섹터 수가 기준보다 늘어남은 주의.
pub fn judge(d: &SmartDetail, base: &Baseline) -> (Health, Option<String>) {
    if d.passed == Some(false) {
        return (Health::Critical, Some("SMART overall-health FAILED".into()));
    }
    if d.wear_percent.is_some_and(|w| w >= 100) {
        return (
            Health::Critical,
            Some("worn out (wear at or above 100 %)".into()),
        );
    }
    if let Some(w) = d.critical_warning.filter(|w| *w != 0) {
        return (
            Health::Warning,
            Some(format!("NVMe critical warning 0x{w:02x}")),
        );
    }
    let grew = [
        ("reallocated sectors", d.reallocated, base.reallocated),
        ("pending sectors", d.pending, base.pending),
        (
            "offline uncorrectable sectors",
            d.offline_uncorrectable,
            base.offline_uncorrectable,
        ),
    ]
    .into_iter()
    .filter_map(|(what, now, was)| now.filter(|n| *n > was).map(|_| format!("{what} grew")))
    .collect::<Vec<_>>();
    if !grew.is_empty() {
        return (Health::Warning, Some(grew.join(", ")));
    }
    if d.passed.is_none() && d.wear_percent.is_none() {
        return (Health::Unknown, Some("no SMART verdict".into()));
    }
    (Health::Ok, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCAN: &str = r#"{"json_format_version":[1,0],"devices":[
        {"name":"/dev/sda","info_name":"/dev/sda [SAT]","type":"sat","protocol":"ATA"},
        {"name":"/dev/nvme0","info_name":"/dev/nvme0","type":"nvme","protocol":"NVMe"},
        {"name":"/dev/bus/0","info_name":"/dev/bus/0 [megaraid_disk_03]","type":"megaraid,3","protocol":"SCSI"}]}"#;

    const ATA: &str = r#"{"smartctl":{"exit_status":0},"device":{"name":"/dev/sda","type":"sat","protocol":"ATA"},
        "model_name":"ST4000NM","serial_number":"ZC1234","smart_status":{"passed":true},"temperature":{"current":34},"power_on_time":{"hours":12000},
        "ata_smart_attributes":{"table":[{"id":5,"name":"Reallocated_Sector_Ct","raw":{"value":8}},
        {"id":197,"name":"Current_Pending_Sector","raw":{"value":0}},{"id":198,"name":"Offline_Uncorrectable","raw":{"value":0}}]}}"#;

    const NVME: &str = r#"{"smartctl":{"exit_status":0},"device":{"name":"/dev/nvme0","type":"nvme","protocol":"NVMe"},
        "model_name":"Samsung 980","wwn":{"naa":5,"oui":9528,"id":43981},"smart_status":{"passed":true},
        "nvme_smart_health_information_log":{"critical_warning":0,"temperature":41,"percentage_used":93,"media_errors":0}}"#;

    #[test]
    fn scans_devices() {
        let devices = parse_scan(SCAN).unwrap();
        let ids: Vec<String> = devices.iter().map(Device::id).collect();
        assert_eq!(ids, ["sda", "nvme0", "bus/0 megaraid,3"]);
        assert_eq!(
            devices[2].args(),
            [
                "--json=c",
                "-a",
                "-n",
                "standby",
                "-d",
                "megaraid,3",
                "/dev/bus/0"
            ]
        );
        assert!(parse_scan("not json").is_err());
    }

    #[test]
    fn ata_sectors_warn_only_when_they_grow() {
        let Read::Detail(d, key) = parse_disk(ATA, Some(0)) else {
            panic!()
        };
        assert_eq!(d.reallocated, Some(8));
        assert_eq!(key.as_deref(), Some("serial ZC1234"));
        assert_eq!(d.temperature_c, Some(34.0));
        assert_eq!(d.protocol.as_deref(), Some("ata"));
        // 처음 본 값이 기준이라 정상
        assert_eq!(judge(&d, &Baseline::of(&d)), (Health::Ok, None));
        let (h, why) = judge(&d, &Baseline::default());
        assert_eq!(h, Health::Warning);
        // 수는 이유에 넣지 않는다(지금 값의 SMART 요약에 있다).
        assert_eq!(why.unwrap(), "reallocated sectors grew");
    }

    #[test]
    fn nvme_wear_and_failures() {
        let Read::Detail(d, key) = parse_disk(NVME, Some(0)) else {
            panic!()
        };
        assert_eq!(d.wear_percent, Some(93));
        assert_eq!(key.as_deref(), Some("wwn 5 002538 00000abcd"));
        assert_eq!(judge(&d, &Baseline::default()).0, Health::Ok);
        let worn = SmartDetail {
            wear_percent: Some(100),
            ..d.clone()
        };
        assert_eq!(judge(&worn, &Baseline::default()).0, Health::Critical);
        let warned = SmartDetail {
            critical_warning: Some(4),
            ..d.clone()
        };
        assert_eq!(
            judge(&warned, &Baseline::default()),
            (Health::Warning, Some("NVMe critical warning 0x04".into()))
        );
        let failed = SmartDetail {
            passed: Some(false),
            ..d
        };
        assert_eq!(judge(&failed, &Baseline::default()).0, Health::Critical);
    }

    #[test]
    fn standby_and_unsupported() {
        let standby = r#"{"smartctl":{"messages":[{"string":"Device is in STANDBY mode, exit(2)","severity":"information"}],"exit_status":2}}"#;
        assert_eq!(parse_disk(standby, Some(2)), Read::Standby);
        let open = r#"{"smartctl":{"messages":[{"string":"Smartctl open device: /dev/sdz failed: No such device","severity":"error"}],"exit_status":2}}"#;
        assert_eq!(
            parse_disk(open, Some(2)),
            Read::Unsupported("cannot open the device".into())
        );
        let bare = r#"{"smartctl":{"exit_status":4},"device":{"name":"/dev/sdb"}}"#;
        assert_eq!(
            parse_disk(bare, Some(4)),
            Read::Unsupported("SMART is not supported".into())
        );
        assert!(matches!(parse_disk("", None), Read::Unsupported(_)));
    }
}
