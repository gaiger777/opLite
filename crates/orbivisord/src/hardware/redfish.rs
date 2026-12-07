//! BMC Redfish 읽기(계획 82-5 §7.3): 시스템 롤업(`Status.HealthRollup`·`PowerState`·`MemorySummary`), 상세(전원 공급 장치·
//! 이중화·팬·온도 — 옛 `Power`/`Thermal` 또는 새 `PowerSubsystem`/`ThermalSubsystem`, 저장 장치 컨트롤러), 이벤트 기록
//! (`LogServices/*/Entries`). 요청은 펜싱과 같은 클라이언트·Basic 인증([`orbivisor_api::power_fence::redfish_json`])이고,
//! 오류는 일반 이유만 담는다(주소·비밀번호 없이). 시간당 요청 수는 [`Budget`]이 막는다. 판정은 순수 함수다.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use orbivisor_types::fence::RedfishFence;
use orbivisor_types::hardware::{ComponentKind, Health, Reading, Redundancy, SourceKind, Unit};
use serde_json::Value;
use tokio::time::Instant;

/// 한 시간에 BMC 하나에 보내는 요청의 상한(롤업 60번 + 전력 60번(계획 93-1) + 상세·기록)
pub const REQUESTS_PER_HOUR: usize = 180;
/// 상세 한 번에 따라가는 멤버(전원 공급 장치·팬·컨트롤러) 요청의 상한
const MAX_MEMBERS: usize = 8;
/// 기억하는 이벤트 기록 항목 id의 상한
const MAX_SEEN: usize = 2000;

/// 한 시간 창의 요청 수 상한
#[derive(Debug, Default)]
pub struct Budget {
    sent: VecDeque<Instant>,
}

impl Budget {
    fn prune(&mut self) {
        let now = Instant::now();
        while self
            .sent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(3600))
        {
            self.sent.pop_front();
        }
    }

    /// 앞으로 `n`개를 보낼 수 있다.
    pub fn allows(&mut self, n: usize) -> bool {
        self.prune();
        self.sent.len() + n <= REQUESTS_PER_HOUR
    }

    fn take(&mut self) -> Result<(), String> {
        if !self.allows(1) {
            return Err("request budget for this hour is used up".into());
        }
        self.sent.push_back(Instant::now());
        Ok(())
    }

    /// 지난 한 시간에 보낸 요청 수
    #[cfg(test)]
    pub fn used(&mut self) -> usize {
        self.prune();
        self.sent.len()
    }
}

/// 스키마(처음 상세에서 정해 기억한다)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Schema {
    /// `Chassis/{id}/Power`·`Thermal`
    Old,
    /// `Chassis/{id}/PowerSubsystem`·`ThermalSubsystem`(Redfish 2020.4+)
    New,
}

/// 롤업 읽기
#[derive(Debug, Clone, PartialEq)]
pub struct Rollup {
    pub health: Health,
    /// `On`·`Off` …(BMC가 알리는 그대로)
    pub power: Option<String>,
    /// `MemorySummary.Status.HealthRollup`(없으면 None)
    pub memory: Option<Health>,
}

/// 상세 읽기
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Detail {
    pub readings: Vec<Reading>,
    pub psu_redundancy: Option<Redundancy>,
}

/// 이벤트 기록의 새 항목
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub level: Health,
    pub text: String,
}

/// 본 기록 항목 id — 본 순서대로 [`MAX_SEEN`]개까지(넘으면 먼저 본 것부터 잊는다). 리뷰 2: id 글자 순으로 버리면 자릿수가
/// 늘 때(9999 → 10000) 새 id가 먼저 버려져 다시 알린다.
#[derive(Debug, Default)]
struct Seen {
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl Seen {
    /// 처음 보면 true
    fn insert(&mut self, id: String) -> bool {
        if !self.set.insert(id.clone()) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > MAX_SEEN {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
        true
    }
}

/// 이번에 읽은 항목 가운데 새것(경고 이상)을 고른다. 처음 읽은 것(`seen`이 None)은 알리지 않는다.
fn fresh_entries(seen: &mut Option<Seen>, all: Vec<(String, Health, String)>) -> Vec<Entry> {
    let first = seen.is_none();
    let seen = seen.get_or_insert_with(Seen::default);
    let mut fresh = Vec::new();
    for (id, level, text) in all {
        if seen.insert(id) && !first && level >= Health::Warning {
            fresh.push(Entry { level, text });
        }
    }
    fresh
}

/// BMC 하나의 Redfish 세션(찾은 경로·스키마·본 기록 항목·요청 수를 기억한다)
pub struct Reader {
    client: reqwest::Client,
    bmc: RedfishFence,
    base: reqwest::Url,
    system: Option<reqwest::Url>,
    chassis: Option<reqwest::Url>,
    storage: Option<reqwest::Url>,
    log_services: Option<reqwest::Url>,
    entries: Option<reqwest::Url>,
    schema: Option<Schema>,
    /// `Chassis/{id}/EnvironmentMetrics`에 `PowerWatts`가 있다(None이면 아직 모름, 계획 93-1)
    environment: Option<bool>,
    /// 본 기록 항목 id(None이면 아직 읽지 않음 — 처음 읽은 항목은 알리지 않는다)
    seen: Option<Seen>,
    pub budget: Budget,
}

/// `Status`의 단계. `State: Absent`면 None(없는 부품).
pub fn status_health(status: &Value) -> Option<Health> {
    if status["State"].as_str() == Some("Absent") {
        return None;
    }
    Some(health_word(
        status["HealthRollup"]
            .as_str()
            .or(status["Health"].as_str()),
    ))
}

fn health_word(word: Option<&str>) -> Health {
    match word {
        Some("OK") => Health::Ok,
        Some("Warning") => Health::Warning,
        Some("Critical") => Health::Critical,
        _ => Health::Unknown,
    }
}

fn reason(h: Health) -> Option<String> {
    match h {
        Health::Ok => None,
        Health::Unknown => Some("no health reported".into()),
        Health::Warning => Some("BMC reports Warning".into()),
        Health::Critical => Some("BMC reports Critical".into()),
    }
}

fn name_of(v: &Value, prefix: &str) -> String {
    v["Name"]
        .as_str()
        .map(str::to_string)
        .or_else(|| {
            v["MemberId"]
                .as_str()
                .or(v["Id"].as_str())
                .map(|id| format!("{prefix}{id}"))
        })
        .unwrap_or_else(|| prefix.to_string())
}

/// 전원 공급 장치 하나(옛 `PowerSupplies[]`·새 `PowerSupplies/{id}`). 빈 슬롯(`Status`가 없거나 `State: Absent`)은 없는
/// 부품이다(리뷰 2 — PSU 하나짜리 서버의 빈 둘째 슬롯이 영원한 "고장·이중화 상실"이 되지 않게, IPMI가 `ns`를 건너뛰는 것과
/// 같다). 있다가 빠진 PSU는 [`super::keep_absent`]가 `absent`로 남긴다.
pub fn psu(v: &Value) -> Option<Reading> {
    if v["Status"].is_null() {
        return None;
    }
    let h = status_health(&v["Status"])?;
    let r = Reading::new(ComponentKind::Psu, name_of(v, "PSU"), SourceKind::Redfish)
        .health(h, reason(h));
    Some(match v["PowerInputWatts"].as_f64() {
        Some(w) => r.value(w, Unit::Watts),
        None => r,
    })
}

/// 이중화 목록(옛 `Redundancy[]`·새 `PowerSupplyRedundancy[]`)의 판정: 하나라도 OK가 아니면 상실
pub fn redundancy(list: &Value) -> Option<Redundancy> {
    let items = list.as_array().filter(|a| !a.is_empty())?;
    let healths: Vec<Health> = items
        .iter()
        .filter_map(|i| status_health(&i["Status"]))
        .collect();
    Some(
        if healths.iter().all(|h| *h == Health::Ok) && !healths.is_empty() {
            Redundancy::Ok
        } else if healths
            .iter()
            .any(|h| matches!(h, Health::Warning | Health::Critical))
        {
            Redundancy::Lost
        } else {
            Redundancy::Unknown
        },
    )
}

/// 옛 `Power`
pub fn old_power(v: &Value) -> Detail {
    Detail {
        readings: v["PowerSupplies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(psu)
            .collect(),
        psu_redundancy: redundancy(&v["Redundancy"]),
    }
}

/// 새 `EnvironmentMetrics`의 시스템 입력 전력(`PowerWatts.Reading`, 계획 93-1)
pub fn environment_watts(v: &Value) -> Option<f64> {
    positive(v["PowerWatts"]["Reading"].as_f64())
}

/// 옛 `Power`의 시스템 전력(`PowerControl[0].PowerConsumedWatts`), 없으면 PSU 입력의 합(계획 93-1)
pub fn old_power_watts(v: &Value) -> Option<f64> {
    positive(v["PowerControl"][0]["PowerConsumedWatts"].as_f64())
        .or_else(|| psu_watts(&old_power(v).readings))
}

/// 전원 공급 장치 입력 W의 합(값이 하나도 없으면 None)
pub fn psu_watts(readings: &[Reading]) -> Option<f64> {
    let w: Vec<f64> = readings
        .iter()
        .filter(|r| r.kind == ComponentKind::Psu && r.unit == Some(Unit::Watts))
        .filter_map(|r| positive(r.value))
        .collect();
    (!w.is_empty()).then(|| w.iter().sum())
}

fn positive(v: Option<f64>) -> Option<f64> {
    v.filter(|w| w.is_finite() && *w > 0.0)
}

/// 팬 하나(옛 `Fans[]`·새 `Fans/{id}`). 빠진 팬은 부품이 아니다.
pub fn fan(v: &Value) -> Option<Reading> {
    let h = status_health(&v["Status"])?;
    let r = Reading::new(ComponentKind::Fan, name_of(v, "Fan"), SourceKind::Redfish)
        .health(h, reason(h));
    let rpm = v["Reading"]
        .as_f64()
        .filter(|_| v["ReadingUnits"].as_str().is_none_or(|u| u == "RPM"))
        .or(v["SpeedPercent"]["SpeedRPM"].as_f64());
    Some(match rpm {
        Some(rpm) => r.value(rpm, Unit::Rpm),
        None => r,
    })
}

/// 옛 `Thermal`(팬·온도)
pub fn old_thermal(v: &Value) -> Vec<Reading> {
    let fans = v["Fans"].as_array().into_iter().flatten().filter_map(fan);
    let temps = v["Temperatures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let h = status_health(&t["Status"])?;
            let r = Reading::new(
                ComponentKind::Temperature,
                name_of(t, "Temp"),
                SourceKind::Redfish,
            )
            .health(h, reason(h));
            Some(match t["ReadingCelsius"].as_f64() {
                Some(c) => r.value(c, Unit::Celsius),
                None => r,
            })
        });
    fans.chain(temps).collect()
}

/// 새 `ThermalSubsystem/ThermalMetrics`의 온도(값만 — 단계는 롤업이 맡는다)
pub fn thermal_metrics(v: &Value) -> Vec<Reading> {
    v["TemperatureReadingsCelsius"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let name = t["DeviceName"].as_str().map(str::to_string).or_else(|| {
                t["DataSourceUri"]
                    .as_str()
                    .and_then(|u| u.rsplit('/').next())
                    .map(str::to_string)
            })?;
            let r = Reading::new(ComponentKind::Temperature, name, SourceKind::Redfish);
            Some(match t["Reading"].as_f64() {
                Some(c) => r.value(c, Unit::Celsius),
                None => r,
            })
        })
        .collect()
}

/// 이벤트 기록 항목(`Members[]` — `Id`·`Severity`·`Message`)
pub fn entries(v: &Value) -> Vec<(String, Health, String)> {
    v["Members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let id = e["Id"].as_str()?.to_string();
            let level = match e["Severity"].as_str() {
                Some("Critical") => Health::Critical,
                Some("Warning") => Health::Warning,
                _ => Health::Ok,
            };
            let text = e["Message"].as_str().unwrap_or("").to_string();
            Some((id, level, text))
        })
        .collect()
}

/// 멤버 목록의 `@odata.id`
fn members(v: &Value) -> Vec<String> {
    v["Members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["@odata.id"].as_str().map(str::to_string))
        .collect()
}

fn link(v: &Value) -> Option<String> {
    v["@odata.id"].as_str().map(str::to_string)
}

impl Reader {
    pub fn new(bmc: RedfishFence, timeout: Duration) -> Result<Self, String> {
        let client = orbivisor_api::power_fence::redfish_client(&bmc, timeout)?;
        let base = reqwest::Url::parse(bmc.url.trim_end_matches('/'))
            .map_err(|_| "invalid BMC url".to_string())?;
        Ok(Self {
            client,
            bmc,
            base,
            system: None,
            chassis: None,
            storage: None,
            log_services: None,
            entries: None,
            schema: None,
            environment: None,
            seen: None,
            budget: Budget::default(),
        })
    }

    /// 같은 출처의 경로만(Basic 인증을 다른 곳으로 보내지 않는다)
    fn url(&self, path: &str) -> Result<reqwest::Url, String> {
        let url = self
            .base
            .join(path)
            .map_err(|_| "the BMC lists a bad link".to_string())?;
        if url.origin() != self.base.origin() {
            return Err("the BMC lists a link on another host".into());
        }
        Ok(url)
    }

    async fn get(&mut self, url: reqwest::Url) -> Result<Value, String> {
        self.budget.take()?;
        orbivisor_api::power_fence::redfish_json(
            &self.client,
            &self.bmc,
            reqwest::Method::GET,
            url,
            None,
        )
        .await
    }

    async fn get_path(&mut self, path: &str) -> Result<Value, String> {
        let url = self.url(path)?;
        self.get(url).await
    }

    /// 시스템 리소스를 읽는다(처음엔 `Systems`에서 찾는다 — `system_id`가 없고 멤버가 하나일 때).
    pub async fn rollup(&mut self) -> Result<Rollup, String> {
        if self.system.is_none() {
            let path = match &self.bmc.system_id {
                Some(id) => format!("/redfish/v1/Systems/{id}"),
                None => {
                    let list = self.get_path("/redfish/v1/Systems").await?;
                    let found = members(&list);
                    let [only] = found.as_slice() else {
                        return Err(format!(
                            "the BMC lists {} systems; set system_id",
                            found.len()
                        ));
                    };
                    only.clone()
                }
            };
            self.system = Some(self.url(&path)?);
        }
        let system = self.system.clone().expect("found above");
        let v = self.get(system).await?;
        if let Some(ch) = v["Links"]["Chassis"]
            .as_array()
            .and_then(|c| c.first())
            .and_then(link)
        {
            self.chassis = Some(self.url(&ch)?);
        }
        if let Some(s) = link(&v["Storage"]) {
            self.storage = Some(self.url(&s)?);
        }
        if let Some(l) = link(&v["LogServices"]) {
            self.log_services = Some(self.url(&l)?);
        }
        Ok(Rollup {
            health: status_health(&v["Status"]).unwrap_or(Health::Unknown),
            power: v["PowerState"].as_str().map(str::to_string),
            memory: v["MemorySummary"]["Status"]
                .is_object()
                .then(|| status_health(&v["MemorySummary"]["Status"]))
                .flatten(),
        })
    }

    /// 멤버 목록을 따라 읽는다(`left`개까지).
    async fn follow(&mut self, list: &Value, left: &mut usize) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        for m in members(list) {
            if *left == 0 {
                break;
            }
            *left -= 1;
            out.push(self.get_path(&m).await?);
        }
        Ok(out)
    }

    /// 상세: 전원 공급 장치·이중화·팬·온도·저장 장치 컨트롤러. 롤업을 먼저 읽어야 한다(섀시·저장 장치 경로).
    pub async fn detail(&mut self) -> Result<Detail, String> {
        let ch = self.chassis_path().await?;
        let mut left = MAX_MEMBERS;
        let mut detail = Detail::default();
        if self.schema != Some(Schema::New) {
            match self.get_path(&format!("{ch}/Power")).await {
                Ok(v) => {
                    self.schema = Some(Schema::Old);
                    detail = old_power(&v);
                    let t = self.get_path(&format!("{ch}/Thermal")).await?;
                    detail.readings.extend(old_thermal(&t));
                }
                Err(e) if e.contains("404") => self.schema = Some(Schema::New),
                Err(e) => return Err(e),
            }
        }
        if self.schema == Some(Schema::New) {
            let ps = self.get_path(&format!("{ch}/PowerSubsystem")).await?;
            detail.psu_redundancy = redundancy(&ps["PowerSupplyRedundancy"]);
            if let Some(l) = link(&ps["PowerSupplies"]) {
                let list = self.get_path(&l).await?;
                for v in self.follow(&list, &mut left).await? {
                    detail.readings.extend(psu(&v));
                }
            }
            let ts = self.get_path(&format!("{ch}/ThermalSubsystem")).await?;
            if let Some(l) = link(&ts["Fans"]) {
                let list = self.get_path(&l).await?;
                for v in self.follow(&list, &mut left).await? {
                    detail.readings.extend(fan(&v));
                }
            }
            if let Some(l) = link(&ts["ThermalMetrics"]) {
                let v = self.get_path(&l).await?;
                detail.readings.extend(thermal_metrics(&v));
            }
        }
        if let Some(storage) = self.storage.clone() {
            let list = self.get(storage).await?;
            for v in self.follow(&list, &mut left).await? {
                if let Some(h) = status_health(&v["Status"]) {
                    detail.readings.push(
                        Reading::new(
                            ComponentKind::Raid,
                            name_of(&v, "Storage"),
                            SourceKind::Redfish,
                        )
                        .health(h, reason(h)),
                    );
                }
            }
        }
        Ok(detail)
    }

    /// 섀시 경로(롤업이 찾지 못했으면 `Chassis` 목록의 첫 멤버)
    async fn chassis_path(&mut self) -> Result<String, String> {
        let chassis = match self.chassis.clone() {
            Some(c) => c,
            None => {
                let list = self.get_path("/redfish/v1/Chassis").await?;
                let first = members(&list)
                    .into_iter()
                    .next()
                    .ok_or_else(|| "the BMC lists no chassis".to_string())?;
                let url = self.url(&first)?;
                self.chassis = Some(url.clone());
                url
            }
        };
        Ok(chassis.path().trim_end_matches('/').to_string())
    }

    /// 노드 전체 전력(계획 93-1, 설계 §4.1): 새 `EnvironmentMetrics.PowerWatts` → 옛 `Power`의 `PowerControl`(없으면 같은
    /// 문서의 PSU 입력 합) → 새 스키마의 PSU 입력 합(`psus` — 마지막 상세, 요청 없음). 찾은 길을 기억해 보통 요청 하나다.
    /// 모르면 None.
    pub async fn power(&mut self, psus: &[Reading]) -> Result<Option<f64>, String> {
        let ch = self.chassis_path().await?;
        if self.environment != Some(false) {
            match self.get_path(&format!("{ch}/EnvironmentMetrics")).await {
                Ok(v) => match environment_watts(&v) {
                    Some(w) => {
                        self.environment = Some(true);
                        return Ok(Some(w));
                    }
                    None => self.environment = Some(false),
                },
                Err(e) if e.contains("404") => self.environment = Some(false),
                Err(e) => return Err(e),
            }
        }
        if self.schema != Some(Schema::New) {
            match self.get_path(&format!("{ch}/Power")).await {
                Ok(v) => {
                    self.schema = Some(Schema::Old);
                    return Ok(old_power_watts(&v));
                }
                Err(e) if e.contains("404") => self.schema = Some(Schema::New),
                Err(e) => return Err(e),
            }
        }
        Ok(psu_watts(psus))
    }

    /// 이벤트 기록의 새 항목(`Sel`이 있으면 그것, 없으면 첫 기록). 처음 읽은 항목은 알리지 않는다.
    pub async fn logs(&mut self) -> Result<Vec<Entry>, String> {
        if self.entries.is_none() {
            let Some(services) = self.log_services.clone() else {
                return Ok(Vec::new());
            };
            let list = self.get(services).await?;
            let all = members(&list);
            let Some(service) = all
                .iter()
                .find(|m| m.trim_end_matches('/').ends_with("/Sel"))
                .or(all.first())
                .cloned()
            else {
                return Ok(Vec::new());
            };
            let s = self.get_path(&service).await?;
            let entries = link(&s["Entries"])
                .unwrap_or_else(|| format!("{}/Entries", service.trim_end_matches('/')));
            self.entries = Some(self.url(&entries)?);
        }
        let url = self.entries.clone().expect("found above");
        let v = self.get(url).await?;
        Ok(fresh_entries(&mut self.seen, entries(&v)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn old_power_and_thermal() {
        let power = json!({
            "PowerSupplies": [
                { "MemberId": "1", "Name": "PSU1", "Status": { "State": "Enabled", "Health": "OK" }, "PowerInputWatts": 180 },
                { "MemberId": "2", "Name": "PSU2", "Status": { "State": "Absent" } }
            ],
            "Redundancy": [{ "Status": { "State": "Enabled", "Health": "Critical" } }]
        });
        let d = old_power(&power);
        assert_eq!(d.psu_redundancy, Some(Redundancy::Lost));
        assert_eq!(d.readings[0].health, Health::Ok);
        assert_eq!(d.readings[0].value, Some(180.0));
        // 빈 슬롯은 부품이 아니다(리뷰 2)
        assert_eq!(d.readings.len(), 1);
        assert!(psu(&json!({ "Name": "PSU3" })).is_none());
        let thermal = json!({
            "Fans": [
                { "Name": "Fan3", "Reading": 0, "ReadingUnits": "RPM", "Status": { "State": "Enabled", "Health": "Critical" } },
                { "Name": "Fan4", "Status": { "State": "Absent" } }
            ],
            "Temperatures": [{ "Name": "CPU1 Temp", "ReadingCelsius": 45, "Status": { "Health": "OK" } }]
        });
        let r = old_thermal(&thermal);
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].kind, r[0].health),
            (ComponentKind::Fan, Health::Critical)
        );
        assert_eq!(r[1].value, Some(45.0));
        assert_eq!(redundancy(&json!([])), None);
        assert_eq!(
            redundancy(&json!([{ "Status": { "Health": "OK" } }])),
            Some(Redundancy::Ok)
        );
    }

    /// 리뷰 2: 본 id는 본 순서로 잊는다 — 자릿수가 늘어난 새 id(10000)를 먼저 버려 다시 알리지 않는다.
    #[test]
    fn seen_entries_forget_the_oldest_first() {
        let warn = |id: &str| (id.to_string(), Health::Warning, format!("event {id}"));
        let mut seen = None;
        let first: Vec<_> = (8000..=9999).map(|i| warn(&i.to_string())).collect();
        assert!(
            fresh_entries(&mut seen, first).is_empty(),
            "the first read is not announced"
        );
        let fresh = fresh_entries(&mut seen, vec![warn("9999"), warn("10000")]);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].text, "event 10000");
        // 다음 읽기에 같은 페이지가 와도 10000은 다시 알리지 않는다
        assert!(fresh_entries(&mut seen, vec![warn("9999"), warn("10000")]).is_empty());
        assert_eq!(seen.as_ref().unwrap().order.len(), MAX_SEEN);
    }

    #[test]
    fn new_schema_members_and_metrics() {
        let p = psu(&json!({ "Id": "2", "Status": { "State": "Enabled", "Health": "Warning" } }))
            .unwrap();
        assert_eq!((p.id.as_str(), p.health), ("PSU2", Health::Warning));
        let f = fan(&json!({ "Id": "1", "Name": "Fan1", "Status": { "Health": "OK" }, "SpeedPercent": { "SpeedRPM": 5800 } })).unwrap();
        assert_eq!(f.value, Some(5800.0));
        let t = thermal_metrics(&json!({ "TemperatureReadingsCelsius": [
            { "DataSourceUri": "/redfish/v1/Chassis/1/Sensors/CPU1Temp", "Reading": 50 },
            { "DeviceName": "Inlet Temp", "Reading": 24 }
        ]}));
        assert_eq!(t[0].id, "CPU1Temp");
        assert_eq!(t[1].id, "Inlet Temp");
        assert_eq!(
            status_health(&json!({ "Health": "Bogus" })),
            Some(Health::Unknown)
        );
    }

    /// 계획 93-1 고정물(DMTF 목업 모양): 새 `EnvironmentMetrics`, 옛 `Power.PowerControl`, 둘 다 없으면 PSU 입력 합
    #[test]
    fn system_power_from_new_old_and_psus() {
        let env = json!({
            "@odata.id": "/redfish/v1/Chassis/1U/EnvironmentMetrics",
            "@odata.type": "#EnvironmentMetrics.v1_3_0.EnvironmentMetrics",
            "Id": "EnvironmentMetrics",
            "PowerWatts": { "DataSourceUri": "/redfish/v1/Chassis/1U/Sensors/PowerConsumption", "Reading": 374.0 },
            "EnergykWh": { "Reading": 32019.0 }
        });
        assert_eq!(environment_watts(&env), Some(374.0));
        assert_eq!(environment_watts(&json!({ "PowerWatts": {} })), None);
        let old = json!({
            "PowerControl": [{
                "@odata.id": "/redfish/v1/Chassis/1U/Power#/PowerControl/0",
                "MemberId": "0",
                "Name": "System Power Control",
                "PowerConsumedWatts": 344.0,
                "PowerCapacityWatts": 800,
                "PowerMetrics": { "IntervalInMin": 30, "MinConsumedWatts": 271, "MaxConsumedWatts": 489, "AverageConsumedWatts": 319 }
            }],
            "PowerSupplies": [
                { "Name": "PSU1", "Status": { "State": "Enabled", "Health": "OK" }, "PowerInputWatts": 180 },
                { "Name": "PSU2", "Status": { "State": "Enabled", "Health": "OK" }, "PowerInputWatts": 170 }
            ]
        });
        assert_eq!(old_power_watts(&old), Some(344.0));
        // PowerControl이 없거나 0이면 같은 문서의 PSU 입력 합
        let mut no_control = old.clone();
        no_control["PowerControl"][0]["PowerConsumedWatts"] = json!(0);
        assert_eq!(old_power_watts(&no_control), Some(350.0));
        no_control.as_object_mut().unwrap().remove("PowerControl");
        assert_eq!(old_power_watts(&no_control), Some(350.0));
        assert_eq!(old_power_watts(&json!({})), None);
        assert_eq!(psu_watts(&[]), None);
    }

    #[test]
    fn entries_have_levels() {
        let e = entries(&json!({ "Members": [
            { "Id": "1", "Severity": "OK", "Message": "fine" },
            { "Id": "2", "Severity": "Critical", "Message": "PSU2 lost AC" }
        ]}));
        assert_eq!(e[1], ("2".into(), Health::Critical, "PSU2 lost AC".into()));
    }

    #[tokio::test]
    async fn the_budget_caps_an_hour() {
        let mut b = Budget::default();
        for _ in 0..REQUESTS_PER_HOUR {
            b.take().unwrap();
        }
        assert!(!b.allows(1));
        assert!(b.take().is_err());
        assert_eq!(b.used(), REQUESTS_PER_HOUR);
    }
}
