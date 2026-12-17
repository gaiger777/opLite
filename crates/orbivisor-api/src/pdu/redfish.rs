//! Redfish 랙 PDU(계획 123 §5): DMTF `PowerEquipment/RackPDUs/{id}/Outlets`의 `PowerWatts`·`EnergykWh`·`PowerState`와
//! `#Outlet.PowerControl`. HTTPS만, 지문 고정 [`HttpClient`](계획 72 — 지문이 다르면 TLS 안에서 끊어 Basic 자격 증명을 보내지
//! 않는다). 경로는 고정 틀 + 안전한 id 글자(`safe_id`)만, 리다이렉트는 따르지 않고(3xx는 실패), 답은 1 MiB, 요청 하나 10초.

use std::time::Duration;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use hyper::{Method, Request};
use orbivisor_types::pdu::{MAX_OUTLET_WATTS, safe_id};
use serde_json::Value;

use super::OutletReading;
use crate::vmware::http::{HttpClient, HttpError, basic_auth};

/// 요청 하나의 시간 제한
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// 답 크기 상한
pub const MAX_BODY: usize = 1 << 20;
/// 확장을 모르는 PDU에서 하나씩 읽는 콘센트 수 상한
pub const MAX_SINGLE_READS: usize = 32;

const ROOT: &str = "/redfish/v1/PowerEquipment/RackPDUs";

/// Redfish PDU 하나
pub struct RedfishPdu {
    http: HttpClient,
    user: String,
    password: String,
    rack_pdu: Option<String>,
}

impl std::fmt::Debug for RedfishPdu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedfishPdu")
            .field("http", &self.http)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// 한 번 읽은 것
#[derive(Debug, Clone, Default)]
pub struct RedfishReading {
    pub model: Option<String>,
    pub outlets: Vec<OutletReading>,
    pub inlet_w: Option<f64>,
}

fn http_error(e: HttpError) -> String {
    match e {
        HttpError::Fingerprint { .. } | HttpError::Untrusted { .. } => {
            "the PDU certificate does not match the pinned fingerprint".into()
        }
        HttpError::TooLarge(_) => "the PDU answer is too large".into(),
        HttpError::Connect(_) => "cannot reach the PDU".into(),
    }
}

fn reading(v: &Value, key: &str) -> Option<f64> {
    v.get(key)?
        .get("Reading")?
        .as_f64()
        .filter(|x| x.is_finite())
}

/// 콘센트 리소스 하나를 읽은 것으로(`Id`가 안전한 글자가 아니면 None)
pub fn outlet_of(v: &Value) -> Option<OutletReading> {
    let id = v.get("Id")?.as_str()?;
    if !safe_id(id) {
        return None;
    }
    Some(OutletReading {
        id: id.to_string(),
        name: v
            .get("Name")
            .and_then(Value::as_str)
            .map(|n| n.chars().take(64).collect()),
        watts: reading(v, "PowerWatts").filter(|w| (0.0..=MAX_OUTLET_WATTS).contains(w)),
        energy_wh: reading(v, "EnergykWh")
            .filter(|e| *e >= 0.0)
            .map(|e| e * 1000.0),
        on: match v.get("PowerState").and_then(Value::as_str) {
            Some("On") => Some(true),
            Some("Off") => Some(false),
            _ => None,
        },
    })
}

/// 컬렉션 멤버의 마지막 경로 조각(안전한 글자만)
pub fn member_ids(collection: &Value) -> Vec<String> {
    collection
        .get("Members")
        .and_then(Value::as_array)
        .map(|m| {
            m.iter()
                .filter_map(|x| x.get("@odata.id")?.as_str())
                .filter_map(|p| p.trim_end_matches('/').rsplit('/').next())
                .filter(|id| safe_id(id))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

impl RedfishPdu {
    pub fn new(
        host: &str,
        port: u16,
        fingerprint: &str,
        user: &str,
        password: &str,
        rack_pdu: Option<&str>,
    ) -> Self {
        Self {
            http: HttpClient::new(host, port, fingerprint),
            user: user.to_string(),
            password: password.to_string(),
            rack_pdu: rack_pdu.map(str::to_string),
        }
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(ACCEPT, "application/json")
            .header(AUTHORIZATION, basic_auth(&self.user, &self.password));
        let bytes = match body {
            Some(b) => {
                req = req.header(CONTENT_TYPE, "application/json");
                Bytes::from(b.to_string())
            }
            None => Bytes::new(),
        };
        let req = req
            .body(Full::new(bytes))
            .map_err(|_| "invalid Redfish request".to_string())?;
        let res = tokio::time::timeout(REQUEST_TIMEOUT, self.http.send(req, MAX_BODY))
            .await
            .map_err(|_| "timed out".to_string())?
            .map_err(http_error)?;
        let status = res.status.as_u16();
        match status {
            200..=299 => {}
            401 | 403 => return Err("the PDU rejected the credentials".into()),
            404 => return Err("the PDU has no such Redfish resource".into()),
            _ => return Err(format!("the PDU answered HTTP {status}")),
        }
        if res.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&res.body).map_err(|_| "the PDU answer is not JSON".into())
    }

    async fn rack(&self) -> Result<String, String> {
        if let Some(r) = &self.rack_pdu {
            return Ok(r.clone());
        }
        let list = self.call(Method::GET, ROOT, None).await?;
        member_ids(&list)
            .into_iter()
            .next()
            .ok_or_else(|| "the PDU lists no rack PDU".into())
    }

    /// 모든 콘센트를 확장 한 번으로 읽는다. 확장을 모르면 `wanted`(없으면 앞 32개)만 하나씩.
    pub async fn read(&self, wanted: &[String]) -> Result<RedfishReading, String> {
        let rack = self.rack().await?;
        let base = format!("{ROOT}/{rack}");
        let model = self
            .call(Method::GET, &base, None)
            .await?
            .get("Model")
            .and_then(Value::as_str)
            .map(|m| m.chars().take(64).collect());
        let expanded = self
            .call(
                Method::GET,
                &format!("{base}/Outlets?$expand=.($levels=1)"),
                None,
            )
            .await?;
        let members = expanded
            .get("Members")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut outlets: Vec<OutletReading> = members.iter().filter_map(outlet_of).collect();
        if outlets.is_empty() {
            let ids = member_ids(&expanded);
            let pick: Vec<String> = if wanted.is_empty() {
                ids.into_iter().take(MAX_SINGLE_READS).collect()
            } else {
                wanted
                    .iter()
                    .filter(|w| safe_id(w))
                    .take(MAX_SINGLE_READS)
                    .cloned()
                    .collect()
            };
            for id in pick {
                let one = self
                    .call(Method::GET, &format!("{base}/Outlets/{id}"), None)
                    .await?;
                outlets.extend(outlet_of(&one));
            }
        }
        // 입력(Mains)은 참고 — 읽지 못해도 회차는 실패가 아니다.
        let inlet_w = match self
            .call(
                Method::GET,
                &format!("{base}/Mains?$expand=.($levels=1)"),
                None,
            )
            .await
        {
            Ok(mains) => {
                let w: Vec<f64> = mains
                    .get("Members")
                    .and_then(Value::as_array)
                    .map(|m| m.iter().filter_map(|x| reading(x, "PowerWatts")).collect())
                    .unwrap_or_default();
                (!w.is_empty()).then(|| w.iter().sum())
            }
            Err(_) => None,
        };
        Ok(RedfishReading {
            model,
            outlets,
            inlet_w,
        })
    }

    /// 콘센트 하나를 켜거나 끈다(`PowerControlLocked`면 거절).
    pub async fn switch(&self, outlet: &str, on: bool) -> Result<(), String> {
        if !safe_id(outlet) {
            return Err(format!("outlet {outlet:?} is not a valid outlet id"));
        }
        let rack = self.rack().await?;
        let path = format!("{ROOT}/{rack}/Outlets/{outlet}");
        let current = self.call(Method::GET, &path, None).await?;
        if current.get("PowerControlLocked").and_then(Value::as_bool) == Some(true) {
            return Err(format!("outlet {outlet} is locked against power control"));
        }
        self.call(
            Method::POST,
            &format!("{path}/Actions/Outlet.PowerControl"),
            Some(serde_json::json!({ "PowerState": if on { "On" } else { "Off" } })),
        )
        .await
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_outlets_and_members() {
        let v = json!({ "Id": "OUTLET3", "Name": "svc02", "PowerState": "On",
            "PowerWatts": { "Reading": 188.5 }, "EnergykWh": { "Reading": 12.25 } });
        let o = outlet_of(&v).unwrap();
        assert_eq!(o.id, "OUTLET3");
        assert_eq!(o.watts, Some(188.5));
        assert_eq!(o.energy_wh, Some(12_250.0));
        assert_eq!(o.on, Some(true));
        // 이상한 id·값은 버린다
        assert!(outlet_of(&json!({ "Id": "../x" })).is_none());
        let o = outlet_of(&json!({ "Id": "A1", "PowerWatts": { "Reading": -3 } })).unwrap();
        assert_eq!(o.watts, None);
        let c = json!({ "Members": [
            { "@odata.id": "/redfish/v1/PowerEquipment/RackPDUs/1/Outlets/A1" },
            { "@odata.id": "/redfish/v1/PowerEquipment/RackPDUs/1/Outlets/a b" },
            { "@odata.id": "/redfish/v1/PowerEquipment/RackPDUs/1/Outlets/A2/" }
        ]});
        assert_eq!(member_ids(&c), ["A1", "A2"]);
    }
}
