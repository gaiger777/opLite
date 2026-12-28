//! 에너지(계획 93-2): `energy`(클러스터 지금 W·오늘/이번 달 kWh·탄소·노드 줄), `energy history`(노드 하나나 클러스터의 기간
//! kWh·탄소·coverage, `--recompute`면 지금 탄소 설정으로), `energy carbon set`(탄소 강도·시간대·주간 일정·PUE).

use std::io::Write;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

/// `energy`
#[derive(Args)]
pub(crate) struct EnergyArgs {
    #[command(subcommand)]
    cmd: Option<EnergyCmd>,
}

#[derive(Subcommand)]
enum EnergyCmd {
    /// 기간별 kWh·탄소(기본 최근 하루, 노드를 지정하지 않으면 클러스터 합계와 노드별)
    History {
        /// 이 노드만
        #[arg(long)]
        node: Option<String>,
        #[arg(long, value_enum, default_value = "day")]
        range: Range,
        /// 탄소를 현재 설정의 강도로 다시 계산한다(기록은 측정 시점의 강도).
        #[arg(long)]
        recompute: bool,
    },
    /// 탄소 설정
    Carbon {
        #[command(subcommand)]
        cmd: CarbonCmd,
    },
}

#[derive(Subcommand)]
enum CarbonCmd {
    /// 탄소 설정 전체를 교체한다(admin). 이후 기록부터 해당 강도를 적용한다.
    Set {
        /// 기본 강도(g CO2e/kWh, 0~2000)
        #[arg(long)]
        intensity: u16,
        /// 일정의 시간대(IANA, 없으면 UTC)
        #[arg(long)]
        timezone: Option<String>,
        /// 주간 일정 JSON 배열 파일(`[{"days": ["mon"], "from": "09:00", "until": "18:00", "intensity_g_per_kwh": 480}]`,
        /// `-`면 표준 입력)
        #[arg(long, value_name = "FILE")]
        schedule_file: Option<PathBuf>,
        /// PUE(1.0~3.0)
        #[arg(long)]
        pue: Option<f64>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Range {
    Hour,
    Day,
    Week,
    Month,
    Year,
}

impl Range {
    fn as_str(self) -> &'static str {
        match self {
            Range::Hour => "hour",
            Range::Day => "day",
            Range::Week => "week",
            Range::Month => "month",
            Range::Year => "year",
        }
    }
}

fn read_file(path: &PathBuf) -> anyhow::Result<Value> {
    let text = if path.as_os_str() == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut s)
            .context("cannot read standard input")?;
        s
    } else {
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?
    };
    serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))
}

fn watts(v: &Value) -> String {
    v.as_f64().map_or("-".into(), |w| format!("{w:.0} W"))
}

fn kwh(v: &Value) -> String {
    v.as_f64().map_or("-".into(), |k| format!("{k:.3}"))
}

/// 기간 합 한 줄: `12.345 kWh · 5.200 kg CO2e · coverage 98% · standby 1 h (0.010 kWh) · approx · estimated`
fn totals_text(t: &Value) -> String {
    let mut parts = vec![format!("{} kWh", kwh(&t["kwh"]))];
    let coverage = t["coverage"].as_f64().unwrap_or(0.0);
    parts.push(match t["co2_g"].as_f64() {
        Some(g) => format!("{:.3} kg CO2e", g / 1000.0),
        // 기록이 아직 없으면(한 달은 6시간 칸이 차야 한다) 탄소 설정이 있어도 모른다
        None if coverage == 0.0 => "carbon unknown (no data yet)".into(),
        None => "carbon unknown (set it with energy carbon set)".into(),
    });
    parts.push(format!("coverage {:.0}%", coverage * 100.0));
    if let Some(s) = t["standby_s"].as_u64().filter(|s| *s > 0) {
        parts.push(format!(
            "standby {:.1} h ({} kWh)",
            s as f64 / 3600.0,
            kwh(&t["standby_kwh"])
        ));
    }
    if t["approx"] == true {
        parts.push("approx".into());
    }
    if t["estimated"] == true {
        parts.push("estimated".into());
    }
    parts.join(" · ")
}

fn missing(body: &Value, out: &mut (dyn Write + Send)) -> anyhow::Result<()> {
    for (key, what) in [
        ("unsupported", "not upgraded"),
        ("unreachable", "did not answer"),
        ("skewed", "clock skewed, left out"),
    ] {
        let names: Vec<String> = body[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(cell)
            .collect();
        if !names.is_empty() {
            writeln!(out, "{what}: {}", names.join(", "))?;
        }
    }
    Ok(())
}

pub(crate) async fn energy(
    client: &Client,
    args: EnergyArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match args.cmd {
        None => summary(client, json_out, out).await,
        Some(EnergyCmd::History {
            node,
            range,
            recompute,
        }) => {
            let mut path = format!("/energy/history?range={}", range.as_str());
            if let Some(node) = &node {
                path.push_str(&format!("&node={}", seg(node)));
            }
            if recompute {
                path.push_str("&recompute=current");
            }
            let body = client.get(&path).await?;
            if json_out {
                return Ok(print_json(out, &body)?);
            }
            let what = node.as_deref().unwrap_or("cluster");
            let recomputed = if body["recomputed"] == true {
                ", carbon at the current intensity"
            } else {
                ""
            };
            writeln!(
                out,
                "{what} (last {}{recomputed}): {}",
                range.as_str(),
                totals_text(&body["totals"])
            )?;
            if body["pue"].as_f64().is_some_and(|p| p != 1.0) {
                writeln!(out, "PUE {} included", cell(&body["pue"]))?;
            }
            if node.is_none() {
                let rows: Vec<Vec<String>> = body["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| {
                        let t = &n["totals"];
                        vec![
                            cell(&n["name"]),
                            kwh(&t["kwh"]),
                            t["co2_g"]
                                .as_f64()
                                .map_or("-".into(), |g| format!("{:.3}", g / 1000.0)),
                            format!("{:.0}%", t["coverage"].as_f64().unwrap_or(0.0) * 100.0),
                        ]
                    })
                    .collect();
                table(out, &["NODE", "KWH", "KG CO2E", "COVERAGE"], &rows)?;
            }
            missing(&body, out)
        }
        Some(EnergyCmd::Carbon {
            cmd:
                CarbonCmd::Set {
                    intensity,
                    timezone,
                    schedule_file,
                    pue,
                },
        }) => {
            let mut carbon = json!({ "intensity_g_per_kwh": intensity });
            if let Some(tz) = timezone {
                carbon["timezone"] = json!(tz);
            }
            if let Some(file) = &schedule_file {
                carbon["schedule"] = read_file(file)?;
            }
            if let Some(pue) = pue {
                carbon["pue"] = json!(pue);
            }
            let written = client
                .patch("/settings", &json!({ "energy": { "carbon": carbon } }))
                .await?;
            if json_out {
                return Ok(print_json(out, &written["spec"]["energy"])?);
            }
            let c = &written["spec"]["energy"]["carbon"];
            writeln!(
                out,
                "carbon: {} g/kWh ({}, {} schedule rows, PUE {}) — applies to new samples",
                cell(&c["intensity_g_per_kwh"]),
                c["timezone"].as_str().unwrap_or("UTC"),
                c["schedule"].as_array().map_or(0, Vec::len),
                c["pue"].as_f64().unwrap_or(1.0)
            )?;
            Ok(())
        }
    }
}

async fn summary(
    client: &Client,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let body = client.get("/energy").await?;
    if json_out {
        return Ok(print_json(out, &body)?);
    }
    let estimated = body["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|n| n["estimated"] == true);
    let intensity = match body["intensity_g_per_kwh"].as_f64() {
        Some(g) => format!("{g:.0} g/kWh now"),
        None => "carbon intensity not set".into(),
    };
    writeln!(
        out,
        "power: {}{} · {intensity} · PUE {}",
        watts(&body["power_w"]),
        if estimated { " (partly estimated)" } else { "" },
        cell(&body["pue"])
    )?;
    let tz = cell(&body["timezone"]);
    writeln!(out, "today ({tz}): {}", totals_text(&body["today"]))?;
    writeln!(out, "this month: {}", totals_text(&body["month"]))?;
    if let Some(n) = body["standby_nodes"].as_u64().filter(|n| *n > 0) {
        writeln!(out, "standby nodes: {n}")?;
    }
    let rows: Vec<Vec<String>> = body["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| {
            let source = match (n["source"].as_str(), n["estimated"] == true) {
                (Some(s), true) => format!("{s} (estimated)"),
                (Some(s), false) => s.to_string(),
                (None, _) => "-".into(),
            };
            vec![
                cell(&n["name"]),
                watts(&n["power_w"]),
                source,
                n["phase"].as_str().unwrap_or("-").to_string(),
                kwh(&n["today"]["kwh"]),
                kwh(&n["month"]["kwh"]),
            ]
        })
        .collect();
    table(
        out,
        &["NODE", "POWER", "SOURCE", "PHASE", "TODAY KWH", "MONTH KWH"],
        &rows,
    )?;
    missing(&body, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::fake_api;

    fn totals(kwh: f64, co2: Option<f64>) -> Value {
        json!({ "kwh": kwh, "co2_g": co2, "coverage": 0.98, "standby_s": 0, "standby_kwh": 0.0,
                "estimated": false, "approx": false })
    }

    #[test]
    fn totals_without_data_do_not_ask_for_a_carbon_setting() {
        let mut t = totals(0.0, None);
        t["coverage"] = json!(0.0);
        assert_eq!(
            totals_text(&t),
            "0.000 kWh · carbon unknown (no data yet) · coverage 0%"
        );
    }

    #[tokio::test]
    async fn summary_shows_power_totals_and_nodes() {
        let body = json!({
            "power_w": 912.4, "intensity_g_per_kwh": 424.0, "pue": 1.4, "timezone": "Asia/Seoul",
            "today": totals(12.3456, Some(5200.0)), "month": totals(300.0, None),
            "nodes": [
                { "node": "00000000-0000-0000-0000-000000000001", "name": "node1", "power_w": 612.4,
                  "source": "bmc_redfish", "estimated": false, "phase": null,
                  "today": totals(8.0, Some(1.0)), "month": null },
                { "node": "00000000-0000-0000-0000-000000000002", "name": "node2", "power_w": 300.0,
                  "source": "model", "estimated": true, "phase": "active",
                  "today": totals(4.3456, None), "month": null }
            ],
            "standby_nodes": 1, "unreachable": [], "unsupported": ["old"]
        });
        let (client, _) = fake_api(move |_, _| (200, body.clone())).await;
        let mut out = Vec::new();
        energy(&client, EnergyArgs { cmd: None }, false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with(
                "power: 912 W (partly estimated) · 424 g/kWh now · PUE 1.4\n\
                 today (Asia/Seoul): 12.346 kWh · 5.200 kg CO2e · coverage 98%\n\
                 this month: 300.000 kWh · carbon unknown (set it with energy carbon set) · coverage 98%\n\
                 standby nodes: 1\n"
            ),
            "{text}"
        );
        assert!(text.contains("node2"), "{text}");
        assert!(text.contains("model (estimated)"), "{text}");
        assert!(text.ends_with("not upgraded: old\n"), "{text}");
    }

    #[tokio::test]
    async fn history_asks_with_the_range_node_and_recompute() {
        let body = json!({ "totals": totals(0.6, Some(600.0)), "pue": 1.0, "recomputed": true,
                           "nodes": [], "unreachable": [], "unsupported": [], "skewed": [] });
        let (client, seen) = fake_api(move |_, _| (200, body.clone())).await;
        let mut out = Vec::new();
        let args = EnergyArgs {
            cmd: Some(EnergyCmd::History {
                node: Some("node 1".into()),
                range: Range::Week,
                recompute: true,
            }),
        };
        energy(&client, args, false, &mut out).await.unwrap();
        assert_eq!(
            seen.lock().unwrap()[0].path(),
            "/api/v1/energy/history?range=week&node=node%201&recompute=current"
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node 1 (last week, carbon at the current intensity): 0.600 kWh · 0.600 kg CO2e · coverage 98%\n"
        );
    }

    #[tokio::test]
    async fn carbon_set_patches_the_whole_carbon_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("schedule.json");
        std::fs::write(
            &file,
            r#"[{"days": ["sat", "sun"], "from": "00:00", "until": "24:00", "intensity_g_per_kwh": 390}]"#,
        )
        .unwrap();
        let (client, seen) = fake_api(|_, _| {
            (
                200,
                json!({ "spec": { "energy": { "carbon": {
                    "intensity_g_per_kwh": 424, "timezone": "Asia/Seoul", "pue": 1.4,
                    "schedule": [{ "days": ["sat", "sun"], "from": "00:00", "until": "24:00", "intensity_g_per_kwh": 390 }]
                } } } }),
            )
        })
        .await;
        let mut out = Vec::new();
        let args = EnergyArgs {
            cmd: Some(EnergyCmd::Carbon {
                cmd: CarbonCmd::Set {
                    intensity: 424,
                    timezone: Some("Asia/Seoul".into()),
                    schedule_file: Some(file),
                    pue: Some(1.4),
                },
            }),
        };
        energy(&client, args, false, &mut out).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].method(), "PATCH");
        assert_eq!(seen[0].path(), "/api/v1/settings");
        assert_eq!(
            seen[0].body,
            json!({ "energy": { "carbon": {
                "intensity_g_per_kwh": 424, "timezone": "Asia/Seoul", "pue": 1.4,
                "schedule": [{ "days": ["sat", "sun"], "from": "00:00", "until": "24:00", "intensity_g_per_kwh": 390 }]
            } } })
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "carbon: 424 g/kWh (Asia/Seoul, 1 schedule rows, PUE 1.4) — applies to new samples\n"
        );
    }
}
