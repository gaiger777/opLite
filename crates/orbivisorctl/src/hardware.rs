//! `node hardware show NODE`(계획 82): 노드 하드웨어의 전체 단계·원천·전원 이중화·메모리 오류·마지막 이벤트와 부품 표
//! (지금 값이 있으면 값까지, 없으면 노드 상태의 요약만). `set`·`test`·`ignore`(계획 82-6)는 BMC 연결·무시 목록을 다룬다
//! (`/nodes/{key}/hardware-settings`, admin). 계획 93-1: `node power NODE`(`GET /nodes/{key}/power`)와 `set`의 전력 칸
//! (`--power-source`·`--idle-w`·`--max-w`·`--rapl-overhead-w`).

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, bail};
use reqwest::Method;
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

/// 값과 단위(`45 °C`·`5880 RPM`·`12.10 V`)
fn value_text(r: &Value) -> String {
    let Some(v) = r["value"].as_f64() else {
        return "-".into();
    };
    match r["unit"].as_str() {
        Some("celsius") => format!("{v:.0} °C"),
        Some("rpm") => format!("{v:.0} RPM"),
        Some("volts") => format!("{v:.2} V"),
        Some("watts") => format!("{v:.0} W"),
        Some("amps") => format!("{v:.2} A"),
        Some("percent") => format!("{v:.0} %"),
        _ => format!("{v}"),
    }
}

/// 원천 줄(`hwmon ok · smart unavailable (smartctl not found…) · ipmi error (…)`)
fn sources_text(sources: &Value) -> String {
    let list: Vec<String> = sources
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let mut text = format!("{} {}", cell(&s["kind"]), cell(&s["state"]));
            if let Some(e) = s["error"].as_str() {
                text.push_str(&format!(" ({e})"));
            }
            text
        })
        .collect();
    if list.is_empty() {
        "-".into()
    } else {
        list.join(" · ")
    }
}

/// 부품 표의 줄: 지금 값이 있으면 그것(값 포함), 없으면 요약의 부품
fn rows(info: &Value) -> Vec<Vec<String>> {
    let live = info["live"]["readings"].as_array();
    let parts = live.or(info["hardware"]["components"].as_array());
    let mut rows: Vec<Vec<String>> = parts
        .into_iter()
        .flatten()
        .map(|r| {
            let wear = r["smart"]["wear_percent"]
                .as_u64()
                .or(r["wear_percent"].as_u64())
                .map(|w| format!(" (wear {w} %)"))
                .unwrap_or_default();
            vec![
                cell(&r["kind"]),
                cell(&r["id"]),
                cell(&r["health"]),
                value_text(r),
                format!("{}{wear}", r["reason"].as_str().unwrap_or("-")),
                cell(&r["source"]),
            ]
        })
        .collect();
    // 나쁜 것 먼저(지금 값은 종류·id 순으로 온다)
    let rank = |h: &str| match h {
        "critical" => 0,
        "warning" => 1,
        "unknown" => 2,
        _ => 3,
    };
    rows.sort_by_key(|r| rank(&r[2]));
    rows
}

pub(crate) async fn node_hardware_show(
    client: &Client,
    node: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let info = client
        .get(&format!("/nodes/{}/hardware", seg(node)))
        .await?;
    if json_out {
        return Ok(print_json(out, &info)?);
    }
    print_hardware(&info, out)
}

/// `node hardware set`
#[derive(clap::Args, Debug, Clone, Default)]
#[command(group = clap::ArgGroup::new("bmc").multiple(false))]
pub(crate) struct HardwareSetArgs {
    pub node: String,
    /// BMC Redfish 주소(`https://10.0.9.11`)
    #[arg(long, value_name = "URL", group = "bmc", requires = "user")]
    pub redfish: Option<String>,
    /// BMC IPMI over LAN 주소
    #[arg(long, value_name = "ADDRESS", group = "bmc", requires = "user")]
    pub ipmi: Option<String>,
    /// 이 노드 강제 차단 설정의 첫 Redfish·IPMI 방법을 그대로 읽기에 사용한다.
    #[arg(long, group = "bmc")]
    pub from_fence: bool,
    /// BMC를 읽지 않는다.
    #[arg(long, group = "bmc")]
    pub no_bmc: bool,
    /// BMC 계정(읽기 전용 계정 권장 — Redfish `ReadOnly`, IPMI `USER`)
    #[arg(long)]
    pub user: Option<String>,
    /// 비밀번호를 표준 입력 한 줄로 받는다.
    #[arg(long)]
    pub password_stdin: bool,
    /// Redfish: 인증서를 검사하지 않는다(자체 서명 BMC).
    #[arg(long)]
    pub insecure: bool,
    /// Redfish: BMC 인증서를 신뢰할 CA(PEM 파일)
    #[arg(long, value_name = "FILE")]
    pub ca_file: Option<PathBuf>,
    /// Redfish: 시스템 id(BMC가 여러 시스템을 가질 때)
    #[arg(long)]
    pub system_id: Option<String>,
    /// IPMI: 포트(기본 623)
    #[arg(long)]
    pub port: Option<u16>,
    /// IPMI: lanplus(IPMI 2.0)를 사용하지 않는다.
    #[arg(long)]
    pub no_lanplus: bool,
    /// `/dev/ipmi0`가 있으면 호스트의 인밴드 IPMI로 읽는다(기본 활성화).
    #[arg(long, value_name = "BOOL")]
    pub inband_ipmi: Option<bool>,
    /// `smartctl`로 디스크 SMART를 읽는다(기본 활성화).
    #[arg(long, value_name = "BOOL")]
    pub smart: Option<bool>,
    /// 전력 소스(계획 93-1): `auto`(순서대로 — 기본)·`pdu`·`bmc`·`ipmi_inband`·`hwmon`·`rapl`·`model`·`none`
    #[arg(long, value_name = "SOURCE", value_parser = ["auto", "pdu", "bmc", "ipmi_inband", "hwmon", "rapl", "model", "none"])]
    pub power_source: Option<String>,
    /// 이 노드에 전원을 공급하는 스마트 PDU 콘센트(계획 123, `PDU/콘센트` — 이중 전원이면 두 번). 지정하면 현재 목록을 변경한다.
    #[arg(long, value_name = "PDU/OUTLET", conflicts_with = "no_pdu_outlets")]
    pub pdu_outlet: Vec<String>,
    /// PDU 콘센트 매핑을 삭제한다.
    #[arg(long)]
    pub no_pdu_outlets: bool,
    /// 유휴 W(모델 소스의 하한·VM별 전력의 유휴 기준 — 없으면 학습). 0이면 삭제한다.
    #[arg(long, value_name = "WATTS")]
    pub idle_w: Option<u32>,
    /// CPU 사용률이 최대일 때의 W(모델 소스의 상한). 0이면 삭제한다.
    #[arg(long, value_name = "WATTS")]
    pub max_w: Option<u32>,
    /// RAPL 값에 추가할 W(팬·디스크·NIC·전원 손실). 0이면 삭제한다.
    #[arg(long, value_name = "WATTS")]
    pub rapl_overhead_w: Option<u32>,
}

impl HardwareSetArgs {
    /// 전력 칸을 `power`에 옮긴다(0은 지움, `auto`는 칸 없음). 비면 `power`를 뺀다.
    fn edit_power(&self, body: &mut Value) {
        let mut power = body["power"].as_object().cloned().unwrap_or_default();
        if let Some(source) = &self.power_source {
            if source == "auto" {
                power.remove("source");
            } else {
                power.insert("source".into(), json!(source));
            }
        }
        for (key, value) in [
            ("idle_w", self.idle_w),
            ("max_w", self.max_w),
            ("rapl_overhead_w", self.rapl_overhead_w),
        ] {
            match value {
                Some(0) => {
                    power.remove(key);
                }
                Some(w) => {
                    power.insert(key.into(), json!(w));
                }
                None => {}
            }
        }
        if self.no_pdu_outlets {
            power.remove("outlets");
        } else if !self.pdu_outlet.is_empty() {
            let outlets: Vec<Value> = self
                .pdu_outlet
                .iter()
                .map(|o| {
                    let (pdu, outlet) = o.split_once('/').unwrap_or((o, ""));
                    json!({ "pdu": pdu, "outlet": outlet })
                })
                .collect();
            power.insert("outlets".into(), Value::Array(outlets));
        }
        let o = body.as_object_mut().expect("an object body");
        if power.is_empty() {
            o.remove("power");
        } else {
            o.insert("power".into(), Value::Object(power));
        }
    }
}

fn settings_path(node: &str) -> String {
    format!("/nodes/{}/hardware-settings", seg(node))
}

/// 응답의 BMC(비밀번호 없이)를 PUT 몸으로: `has_password`·`method`를 뺀다(비밀번호를 빼면 서버가 저장된 것을 쓴다).
fn bmc_body(view: &Value) -> Value {
    let mut bmc = view.clone();
    if let Some(o) = bmc.as_object_mut() {
        o.remove("has_password");
        o.remove("method");
    }
    bmc
}

/// 지금 설정을 읽어 `edit`으로 고친 몸을 `If-Match`(읽은 리비전)로 둔다.
async fn put_settings(
    client: &Client,
    node: &str,
    edit: impl FnOnce(&mut Value) -> anyhow::Result<()>,
) -> anyhow::Result<Value> {
    let view = client.get(&settings_path(node)).await?;
    let mut body = json!({
        "inband_ipmi": view["inband_ipmi"].as_bool().unwrap_or(true),
        "smart": view["smart"].as_bool().unwrap_or(true),
        "ignore": view["ignore"].clone(),
    });
    if view["bmc"].is_object() {
        body["bmc"] = bmc_body(&view["bmc"]);
    }
    if view["power"].is_object() {
        body["power"] = view["power"].clone();
    }
    edit(&mut body)?;
    let mut r = client
        .request(Method::PUT, &settings_path(node))
        .json(&body);
    if let Some(revision) = view["revision"].as_u64() {
        r = r.header(reqwest::header::IF_MATCH, revision.to_string());
    }
    client.send(r).await
}

/// BMC 한 줄(`redfish https://10.0.9.11 as monitor (password saved)`)
fn bmc_text(bmc: &Value) -> String {
    let saved = if bmc["has_password"].as_bool() == Some(true) {
        " (password saved)"
    } else {
        ""
    };
    match bmc["kind"].as_str() {
        Some("redfish") => format!(
            "redfish {} as {}{saved}",
            cell(&bmc["url"]),
            cell(&bmc["user"])
        ),
        Some("ipmi") => format!(
            "ipmi {}:{} as {}{saved}",
            cell(&bmc["address"]),
            cell(&bmc["port"]),
            cell(&bmc["user"])
        ),
        Some("from_fence") => match bmc["method"].as_str() {
            Some(m) => format!("from power fencing ({m})"),
            None => "from power fencing (no IPMI or Redfish method)".into(),
        },
        _ => "none".into(),
    }
}

pub(crate) async fn node_hardware_set(
    client: &Client,
    a: &HardwareSetArgs,
    password: Option<String>,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let ca_pem = match &a.ca_file {
        Some(path) => Some(
            std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?,
        ),
        None => None,
    };
    if password.is_some() && a.redfish.is_none() && a.ipmi.is_none() {
        bail!("--password-stdin needs --redfish or --ipmi");
    }
    let view = put_settings(client, &a.node, |body| {
        let mut bmc = if let Some(url) = &a.redfish {
            json!({ "kind": "redfish", "url": url, "user": a.user, "insecure": a.insecure })
        } else if let Some(address) = &a.ipmi {
            json!({ "kind": "ipmi", "address": address, "user": a.user, "lanplus": !a.no_lanplus })
        } else if a.from_fence {
            json!({ "kind": "from_fence" })
        } else if a.no_bmc {
            body.as_object_mut().unwrap().remove("bmc");
            Value::Null
        } else {
            Value::Null
        };
        if let Some(o) = bmc.as_object_mut() {
            if let Some(p) = &password {
                o.insert("password".into(), json!(p));
            }
            if a.redfish.is_some() {
                if let Some(id) = &a.system_id {
                    o.insert("system_id".into(), json!(id));
                }
                if let Some(pem) = &ca_pem {
                    o.insert("ca_pem".into(), json!(pem));
                }
            }
            if let (Some(port), true) = (a.port, a.ipmi.is_some()) {
                o.insert("port".into(), json!(port));
            }
            body["bmc"] = bmc;
        }
        if let Some(v) = a.inband_ipmi {
            body["inband_ipmi"] = json!(v);
        }
        if let Some(v) = a.smart {
            body["smart"] = json!(v);
        }
        a.edit_power(body);
        Ok(())
    })
    .await?;
    if json_out {
        return Ok(print_json(out, &view)?);
    }
    writeln!(
        out,
        "node {}: hardware settings saved (bmc: {})",
        a.node,
        bmc_text(&view["bmc"])
    )?;
    if view["bmc"]["kind"] == "from_fence" {
        writeln!(
            out,
            "note: the power fencing account can power the node off; a read-only BMC account is safer for monitoring"
        )?;
    }
    Ok(())
}

/// W 값(`238 W`), 없으면 `-`
fn watts_text(v: &Value) -> String {
    v.as_f64().map_or("-".into(), |w| format!("{w:.0} W"))
}

/// `node power NODE`(계획 93-1): 지금 W·원천·나이, 유휴, 원천마다 값, WoL 포트
pub(crate) async fn node_power_show(
    client: &Client,
    node: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let info = client.get(&format!("/nodes/{}/power", seg(node))).await?;
    if json_out {
        return Ok(print_json(out, &info)?);
    }
    print_power(&info, out)
}

fn print_power(info: &Value, out: &mut (dyn Write + Send)) -> anyhow::Result<()> {
    let name = cell(&info["node"]);
    let live = &info["live"];
    let summary = &info["summary"];
    match live["source"].as_str() {
        Some(source) => {
            let estimated = if live["estimated"].as_bool() == Some(true) {
                ", estimated"
            } else {
                ""
            };
            writeln!(
                out,
                "node {name}: {} ({source}{estimated}, {} s old)",
                watts_text(&live["watts"]),
                live["age_s"].as_u64().unwrap_or(0)
            )?;
        }
        None => match info["live_missing"].as_str() {
            Some(why) => writeln!(
                out,
                "node {name}: live power {why} (source {})",
                summary["source"].as_str().unwrap_or("unknown")
            )?,
            None => writeln!(out, "node {name}: no power source")?,
        },
    }
    let idle = if live.is_object() { live } else { summary };
    if let Some(w) = idle["idle_w"].as_u64() {
        let how = if idle["idle_learned"].as_bool() == Some(true) {
            "learned"
        } else {
            "set"
        };
        writeln!(out, "idle: {w} W ({how})")?;
    }
    let sources: Vec<String> = live["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| match s["error"].as_str() {
            Some(e) if s["watts"].is_null() => format!("{} - ({e})", cell(&s["source"])),
            _ => format!("{} {}", cell(&s["source"]), watts_text(&s["watts"])),
        })
        .collect();
    if !sources.is_empty() {
        writeln!(out, "sources: {}", sources.join(" · "))?;
    }
    // PDU 매핑 확인(계획 123 §7): 5분 넘게 어긋남
    let check = &summary["pdu_check"];
    if check.is_object() {
        let other = match check["other"].as_str() {
            Some(o) => format!("{o} {} W", cell(&check["other_w"])),
            None => "a powered-on node".into(),
        };
        writeln!(
            out,
            "pdu check: outlets read {} W but {other} disagrees — check the outlet mapping",
            cell(&check["pdu_w"])
        )?;
    }
    let wol = live["wol"].as_array().or(summary["wol"].as_array());
    let ports: Vec<String> = wol
        .into_iter()
        .flatten()
        .map(|p| {
            let state = match (p["supported"].as_bool(), p["enabled"].as_bool()) {
                (Some(true), Some(true)) => "on",
                (Some(true), _) => "off",
                _ => "unsupported",
            };
            format!("{} {} {state}", cell(&p["iface"]), cell(&p["mac"]))
        })
        .collect();
    if !ports.is_empty() {
        writeln!(out, "wake-on-lan: {}", ports.join(" · "))?;
    }
    Ok(())
}

pub(crate) async fn node_hardware_test(
    client: &Client,
    node: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let r = client
        .post(&format!("{}/test", settings_path(node)), &json!({}))
        .await?;
    if json_out {
        return Ok(print_json(out, &r)?);
    }
    if r["reachable"].as_bool() == Some(true) {
        let mut line = format!("node {node}: {} BMC reachable", cell(&r["kind"]));
        if let Some(h) = r["health"].as_str() {
            line.push_str(&format!(", health {h}"));
        }
        if let Some(p) = r["power"].as_str() {
            line.push_str(&format!(", power {p}"));
        }
        writeln!(out, "{line}")?;
        Ok(())
    } else {
        bail!(
            "node {node}: {} BMC unreachable: {}",
            cell(&r["kind"]),
            r["error"].as_str().unwrap_or("no reason given")
        )
    }
}

pub(crate) async fn node_hardware_ignore(
    client: &Client,
    node: &str,
    parts: &[String],
    remove: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let view = put_settings(client, node, |body| {
        let mut list: Vec<String> = body["ignore"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if remove {
            list.retain(|p| !parts.contains(p));
        } else {
            for p in parts {
                if !list.contains(p) {
                    list.push(p.clone());
                }
            }
        }
        body["ignore"] = json!(list);
        Ok(())
    })
    .await?;
    let list: Vec<&str> = view["ignore"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    writeln!(
        out,
        "node {node}: ignoring {}",
        if list.is_empty() {
            "nothing".to_string()
        } else {
            list.join(", ")
        }
    )?;
    Ok(())
}

fn print_hardware(info: &Value, out: &mut (dyn Write + Send)) -> anyhow::Result<()> {
    let hw = &info["hardware"];
    writeln!(
        out,
        "node {}: {}",
        cell(&info["node"]),
        hw["overall"].as_str().unwrap_or("not reported")
    )?;
    let sources = if info["live"]["sources"].is_array() {
        &info["live"]["sources"]
    } else {
        &hw["sources"]
    };
    writeln!(out, "sources: {}", sources_text(sources))?;
    if let Some(r) = hw["psu_redundancy"].as_str() {
        writeln!(out, "psu redundancy: {r}")?;
    }
    if let Some(m) = hw["memory"].as_object() {
        writeln!(
            out,
            "memory errors: corrected {} ({} in the last hour), uncorrected {}",
            cell(&m["corrected_total"]),
            cell(&m["corrected_1h"]),
            cell(&m["uncorrected_total"])
        )?;
    }
    if let Some(b) = hw["bmc"].as_object() {
        let state = if b["reachable"].as_bool() == Some(true) {
            "reachable".to_string()
        } else {
            format!("unreachable ({})", b["error"].as_str().unwrap_or("-"))
        };
        writeln!(out, "bmc: {} {state}", cell(&b["kind"]))?;
    }
    if let Some(e) = hw["last_event"].as_object() {
        writeln!(
            out,
            "last event: {} {}: {}",
            cell(&e["level"]),
            cell(&e["source"]),
            cell(&e["text"])
        )?;
    }
    if let Some(missing) = info["live_missing"].as_str() {
        writeln!(out, "live values: {missing}")?;
    }
    let rows = rows(info);
    if !rows.is_empty() {
        table(
            out,
            &["KIND", "ID", "HEALTH", "VALUE", "REASON", "SOURCE"],
            &rows,
        )?;
    }
    if hw["truncated"].as_bool() == Some(true) && info["live"].is_null() {
        writeln!(out, "(more than 128 parts; showing the worst first)")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::fake_api::fake_api;

    #[tokio::test]
    async fn shows_the_summary_and_live_values() {
        let info = json!({
            "node": "svc01",
            "hardware": {
                "overall": "critical",
                "sources": [{ "kind": "ipmi", "state": "ok" }],
                "components": [{ "kind": "psu", "id": "PSU2", "health": "critical", "reason": "Power Supply AC lost", "source": "ipmi" }],
                "psu_redundancy": "lost",
                "memory": { "corrected_total": 5, "uncorrected_total": 0, "corrected_1h": 2 },
                "last_event": { "at": 1, "level": "critical", "source": "ipmi", "text": "Power Supply PS2 | AC lost" }
            },
            "live": {
                "at": 2,
                "sources": [
                    { "kind": "hwmon", "state": "ok", "read_at": 2 },
                    { "kind": "smart", "state": "unavailable", "error": "smartctl not found: install smartmontools" }
                ],
                "readings": [
                    { "kind": "psu", "id": "PSU2", "health": "critical", "reason": "Power Supply AC lost", "source": "ipmi" },
                    { "kind": "temperature", "id": "coretemp Package id 0", "health": "ok", "source": "hwmon", "value": 45.0, "unit": "celsius" },
                    { "kind": "disk", "id": "nvme0", "health": "ok", "source": "smart", "value": 41.0, "unit": "celsius", "smart": { "wear_percent": 93 } }
                ]
            }
        });
        let reply = info.clone();
        let (client, seen) = fake_api(move |method, path| match (method, path) {
            ("GET", "/api/v1/nodes/svc01/hardware") => (200, reply.clone()),
            _ => (404, json!({ "code": "not_found", "message": path })),
        })
        .await;
        let mut out = Vec::new();
        node_hardware_show(&client, "svc01", false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("node svc01: critical\n"), "{text}");
        assert!(
            text.contains(
                "sources: hwmon ok · smart unavailable (smartctl not found: install smartmontools)"
            ),
            "{text}"
        );
        assert!(text.contains("psu redundancy: lost"), "{text}");
        assert!(
            text.contains("memory errors: corrected 5 (2 in the last hour), uncorrected 0"),
            "{text}"
        );
        assert!(
            text.contains("last event: critical ipmi: Power Supply PS2 | AC lost"),
            "{text}"
        );
        let lines: Vec<&str> = text.lines().collect();
        let header = lines.iter().position(|l| l.starts_with("KIND")).unwrap();
        assert!(lines[header + 1].contains("PSU2"), "{text}");
        assert!(text.contains("45 °C"), "{text}");
        assert!(text.contains("- (wear 93 %)"), "{text}");
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    /// `set`은 지금 설정을 읽어(리비전·무시 목록·원천 켜기 그대로) 새 BMC를 `If-Match`로 두고, `ignore`는 저장된 BMC를
    /// 비밀번호 없이(서버가 저장된 것을 씀) 다시 보내며 무시 목록만 바꾼다. `test`가 닿지 않으면 오류다.
    #[tokio::test]
    async fn set_ignore_and_test_keep_the_rest() {
        let view = json!({
            "node": "svc01", "revision": 7,
            "bmc": { "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "insecure": true, "has_password": true },
            "inband_ipmi": false, "smart": true, "ignore": ["PSU3"]
        });
        let reply = view.clone();
        let (client, seen) = fake_api(move |method, path| match (method, path) {
            ("GET" | "PUT", "/api/v1/nodes/svc01/hardware-settings") => (200, reply.clone()),
            ("POST", "/api/v1/nodes/svc01/hardware-settings/test") => (
                200,
                json!({ "node": "svc01", "kind": "redfish", "reachable": false, "error": "GET returned 401 Unauthorized" }),
            ),
            _ => (404, json!({ "code": "not_found", "message": path })),
        })
        .await;
        let args = HardwareSetArgs {
            node: "svc01".into(),
            ipmi: Some("10.0.9.12".into()),
            user: Some("ro".into()),
            port: Some(624),
            ..Default::default()
        };
        let mut out = Vec::new();
        node_hardware_set(&client, &args, Some("s3cret".into()), false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("hardware settings saved (bmc: redfish https://10.0.9.11 as monitor (password saved))"), "{text}");
        {
            let seen = seen.lock().unwrap();
            let put = &seen[1];
            assert!(put.line.starts_with("PUT "), "{}", put.line);
            assert_eq!(put.if_match.as_deref(), Some("7"));
            assert_eq!(
                put.body,
                json!({
                    "bmc": { "kind": "ipmi", "address": "10.0.9.12", "user": "ro", "lanplus": true, "password": "s3cret", "port": 624 },
                    "inband_ipmi": false, "smart": true, "ignore": ["PSU3"]
                })
            );
        }
        let mut out = Vec::new();
        node_hardware_ignore(&client, "svc01", &["Fan9".into()], false, &mut out)
            .await
            .unwrap();
        {
            let seen = seen.lock().unwrap();
            let put = &seen[3];
            assert_eq!(put.body["ignore"], json!(["PSU3", "Fan9"]));
            assert_eq!(
                put.body["bmc"],
                json!({ "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "insecure": true })
            );
        }
        let mut out = Vec::new();
        let err = node_hardware_test(&client, "svc01", false, &mut out)
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "node svc01: redfish BMC unreachable: GET returned 401 Unauthorized"
        );
        let no_bmc = HardwareSetArgs {
            node: "svc01".into(),
            no_bmc: true,
            ..Default::default()
        };
        node_hardware_set(&client, &no_bmc, None, true, &mut Vec::new())
            .await
            .unwrap();
        assert!(seen.lock().unwrap()[6].body.get("bmc").is_none());
        assert!(
            node_hardware_set(&client, &no_bmc, Some("x".into()), false, &mut Vec::new())
                .await
                .is_err()
        );
    }

    /// 계획 93-1: `set`의 전력 칸은 지금 `power`에 겹쳐 쓰고(0은 지움, `auto`는 칸 없음), 다른 `set`은 `power`를 그대로 둔다.
    #[tokio::test]
    async fn set_power_fields_keep_the_rest() {
        let view = json!({
            "node": "svc01", "revision": 3, "inband_ipmi": true, "smart": true, "ignore": [],
            "power": { "source": "rapl", "rapl_overhead_w": 60 }
        });
        let reply = view.clone();
        let (client, seen) = fake_api(move |method, path| match (method, path) {
            ("GET" | "PUT", "/api/v1/nodes/svc01/hardware-settings") => (200, reply.clone()),
            _ => (404, json!({ "code": "not_found", "message": path })),
        })
        .await;
        let args = HardwareSetArgs {
            node: "svc01".into(),
            power_source: Some("model".into()),
            idle_w: Some(90),
            max_w: Some(400),
            rapl_overhead_w: Some(0),
            ..Default::default()
        };
        node_hardware_set(&client, &args, None, false, &mut Vec::new())
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap()[1].body["power"],
            json!({ "source": "model", "idle_w": 90, "max_w": 400 })
        );
        let smart = HardwareSetArgs {
            node: "svc01".into(),
            smart: Some(false),
            ..Default::default()
        };
        node_hardware_set(&client, &smart, None, false, &mut Vec::new())
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap()[3].body["power"],
            json!({ "source": "rapl", "rapl_overhead_w": 60 })
        );
        let auto = HardwareSetArgs {
            node: "svc01".into(),
            power_source: Some("auto".into()),
            rapl_overhead_w: Some(0),
            ..Default::default()
        };
        node_hardware_set(&client, &auto, None, false, &mut Vec::new())
            .await
            .unwrap();
        assert!(seen.lock().unwrap()[5].body.get("power").is_none());
    }

    #[tokio::test]
    async fn power_shows_the_source_idle_and_ports() {
        let reply = json!({
            "node": "svc01",
            "summary": { "source": "bmc_redfish", "sources": ["bmc_redfish", "rapl"], "idle_w": 142, "idle_learned": true },
            "live": {
                "watts": 238.4, "source": "bmc_redfish", "age_s": 41,
                "sources": [
                    { "source": "bmc_redfish", "watts": 238.4, "age_s": 41 },
                    { "source": "rapl", "watts": 61.0, "age_s": 2 },
                    { "source": "ipmi_inband", "error": "ipmitool not found: install ipmitool" }
                ],
                "idle_w": 142, "idle_learned": true,
                "wol": [{ "iface": "eno1", "mac": "3c:ec:ef:00:00:01", "supported": true, "enabled": false }]
            }
        });
        let (client, _) = fake_api(move |method, path| match (method, path) {
            ("GET", "/api/v1/nodes/svc01/power") => (200, reply.clone()),
            _ => (404, json!({ "code": "not_found", "message": path })),
        })
        .await;
        let mut out = Vec::new();
        node_power_show(&client, "svc01", false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node svc01: 238 W (bmc_redfish, 41 s old)\nidle: 142 W (learned)\n\
             sources: bmc_redfish 238 W · rapl 61 W · ipmi_inband - (ipmitool not found: install ipmitool)\n\
             wake-on-lan: eno1 3c:ec:ef:00:00:01 off\n"
        );
        let mut out = Vec::new();
        print_power(
            &json!({ "node": "w", "live_missing": "unsupported" }),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node w: live power unsupported (source unknown)\n"
        );
    }

    #[test]
    fn a_node_without_a_summary_says_so() {
        let mut out = Vec::new();
        print_hardware(
            &json!({ "node": "w", "live_missing": "unsupported" }),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node w: not reported\nsources: -\nlive values: unsupported\n"
        );
    }
}
