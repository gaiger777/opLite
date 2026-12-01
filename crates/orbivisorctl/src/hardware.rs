//! `node hardware show NODE`(계획 82): 노드 하드웨어의 전체 단계·원천·전원 이중화·메모리 오류·마지막 이벤트와 부품 표
//! (지금 값이 있으면 값까지, 없으면 노드 상태의 요약만).

use std::io::Write;

use serde_json::Value;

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
