//! `orbivisorctl usage`(계획 87-4 — 설계 §7.4): VM별 기간 합(`usage`), VM 하나의 할당 구간·단계 막대(`usage vm`), 폴더별
//! 합(`usage folders`), 볼륨 GiB·시간(`usage volumes --unattached`). `-o csv`는 서버의 내보내기(`/usage/export` — 열·차례
//! 고정, 바이트까지 결정적)를 그대로, `-o json`은 질의 답을 그대로 낸다. 표의 시각은 연도를 넣은 절대 시각(시간대 — 기본은 이
//! 컴퓨터의 시간대)이다. `--include energy`(계획 93-3)면 표에 VM 전력 kWh·탄소 kg 열을, CSV에 내보내기 끝 두 열을 더한다.
//! `--include gpu`(계획 94)면 표에 GPU 단위·시간 합 열을, CSV에 풀·프로필마다 `gpu_hours_*` 열을 더한다(함께 쓰면 `energy,gpu`).

use std::io::Write;

use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::Value;

use crate::access::resolve_folder;
use crate::client::{Client, failure, seg};
use crate::output::{bytes, cell, json as print_json, table};

/// 출력 모양
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UsageOut {
    Table,
    Csv,
    Json,
}

/// 기간·시간대
#[derive(Debug, Clone, Default, Args)]
pub(crate) struct UsageRange {
    /// 고정 기간: `1h`·`1d`·`1w`·`1mo`·`1y`(현재까지), `today`·`yesterday`·`this-week`·`prev-week`·`this-month`·`prev-month`·
    /// `this-year`·`prev-year`(기본 `this-month`)
    #[arg(long, conflicts_with_all = ["from", "until"])]
    period: Option<String>,
    /// 시작(RFC 3339 또는 유닉스 밀리초)
    #[arg(long)]
    from: Option<String>,
    /// 종료(없으면 현재)
    #[arg(long, requires = "from")]
    until: Option<String>,
    /// 달력 경계·표 시각의 시간대(IANA, 기본은 이 컴퓨터의 시간대)
    #[arg(long)]
    tz: Option<String>,
}

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct UsageArgs {
    #[command(subcommand)]
    cmd: Option<UsageCmd>,
    #[command(flatten)]
    range: UsageRange,
    /// 이 폴더(경로 `/prod` 또는 id)와 그 하위에 있던 구간만
    #[arg(long)]
    folder: Option<String>,
    /// 이름에 이 문자열이 포함된 VM만
    #[arg(long)]
    search: Option<String>,
    /// 삭제된 VM도 포함
    #[arg(long)]
    deleted: bool,
    /// 템플릿이던 구간도 포함
    #[arg(long)]
    templates: bool,
    /// 추가로 표시할 항목(쉼표로 구분): `energy`(VM 전력 kWh·탄소 kg 열), `gpu`(GPU 단위·시간 열)
    #[arg(long, value_name = "WHAT", value_parser = ["energy", "gpu"], value_delimiter = ',')]
    include: Vec<String>,
    /// 정렬(`name`·`folder`·`vcpu_hours_running`·`net_rx_packets`·`energy_kwh` …)
    #[arg(long)]
    sort: Option<String>,
}

#[derive(Subcommand)]
pub(crate) enum UsageCmd {
    /// VM 하나(삭제된 VM도 id로): 할당 구간과 단계별 막대
    Vm {
        /// VM 이름 또는 id
        vm: String,
        #[command(flatten)]
        range: UsageRange,
        /// 단계: `hour`·`day`·`week`·`month`·`year`(기본은 기간 길이에 따라 결정)
        #[arg(long)]
        step: Option<String>,
        /// 추가로 표시할 항목(쉼표로 구분): `energy`(VM 전력 kWh·탄소 kg 열), `gpu`(GPU 단위·시간 열)
        #[arg(long, value_name = "WHAT", value_parser = ["energy", "gpu"], value_delimiter = ',')]
        include: Vec<String>,
    },
    /// 폴더별 합계(하위 폴더 포함 — 구간마다 당시 폴더로 분할)
    Folders {
        #[command(flatten)]
        range: UsageRange,
        /// 이 폴더(경로 또는 id)와 그 하위만
        #[arg(long)]
        folder: Option<String>,
        /// 삭제된 VM도 포함
        #[arg(long)]
        deleted: bool,
        /// 추가로 표시할 항목(쉼표로 구분): `energy`(VM 전력 kWh·탄소 kg 열), `gpu`(GPU 단위·시간 열)
        #[arg(long, value_name = "WHAT", value_parser = ["energy", "gpu"], value_delimiter = ',')]
        include: Vec<String>,
    },
    /// 볼륨 GiB·시간
    Volumes {
        #[command(flatten)]
        range: UsageRange,
        /// 어느 VM에도 연결되지 않은 동안만
        #[arg(long)]
        unattached: bool,
        /// 삭제된 볼륨도 포함
        #[arg(long)]
        deleted: bool,
    },
    /// 구성원별 계량 장부 요약(적용 위치·요약·누락 구간) — 장부가 같은지 확인한다(클러스터 읽기 권한)
    Ledger,
}

/// 이 컴퓨터의 시간대(IANA 이름 — 모르면 UTC)
fn system_tz() -> String {
    jiff::tz::TimeZone::system()
        .iana_name()
        .map_or_else(|| "UTC".to_string(), str::to_string)
}

impl UsageRange {
    fn query(&self, q: &mut Vec<(String, String)>) -> String {
        let tz = self.tz.clone().unwrap_or_else(system_tz);
        if let Some(p) = &self.period {
            q.push(("period".into(), p.replace('-', "_")));
        }
        if let Some(f) = &self.from {
            q.push(("from".into(), f.clone()));
        }
        if let Some(u) = &self.until {
            q.push(("until".into(), u.clone()));
        }
        q.push(("tz".into(), tz.clone()));
        tz
    }
}

/// 유닉스 ms를 시간대 `tz`의 `2026-12-03 14:00`(연도 포함 절대 시각)
pub(crate) fn local_time(ms: u64, tz: &str) -> String {
    let zone = jiff::tz::TimeZone::get(tz).unwrap_or(jiff::tz::TimeZone::UTC);
    match jiff::Timestamp::from_millisecond(ms as i64) {
        Ok(t) => t
            .to_zoned_datetime(zone)
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => ms.to_string(),
    }
}

/// 답 머리 한 줄: 기간(절대 시각·시간대), 사용 칸 창, 지금 시간 포함·확정, 가려진 구간
fn period_line(v: &Value, tz: &str) -> String {
    let t = |k: &Value| {
        k.as_u64()
            .map_or_else(|| "-".into(), |ms| local_time(ms, tz))
    };
    let mut s = format!("period {} – {} ({tz})", t(&v["from_ms"]), t(&v["until_ms"]));
    let (wf, wu) = (&v["window"]["from_ms"], &v["window"]["until_ms"]);
    if wf != &v["from_ms"] || wu != &v["until_ms"] {
        s.push_str(&format!("; hourly usage {} – {}", t(wf), t(wu)));
    }
    if v["open"] == true {
        s.push_str("; includes the current hour — not final");
    } else if v["final"] == true {
        s.push_str("; final");
    }
    if v["hour_aligned"] == false {
        s.push_str("; usage counted in whole UTC hours");
    }
    if let Some(n) = v["hidden_segments"].as_u64().filter(|n| *n > 0) {
        s.push_str(&format!("; {n} segment(s) hidden (no permission)"));
    }
    s
}

/// 천분수 수를 `12.345`(표 — 고정 셋째 자리)
fn dec(v: &Value) -> String {
    v.as_f64().map_or_else(|| "-".into(), |f| format!("{f:.3}"))
}

fn quality(v: &Value) -> String {
    let q: Vec<&str> = v["quality"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if q.is_empty() {
        "-".into()
    } else {
        q.join(",")
    }
}

/// 합 칸(표)
const AMOUNT_HEADERS: [&str; 11] = [
    "RUN_H",
    "VCPU_H",
    "MEM_GIB_H",
    "DISK_GIB_H",
    "CPU_S",
    "RX",
    "TX",
    "RX_PKT",
    "TX_PKT",
    "COVER",
    "QUALITY",
];

/// `--include`가 더하는 열
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Extra {
    energy: bool,
    gpu: bool,
}

impl Extra {
    fn of(include: &[String]) -> Self {
        let has = |w: &str| include.iter().any(|i| i == w);
        Extra {
            energy: has("energy"),
            gpu: has("gpu"),
        }
    }
}

/// 합 칸 머리(`energy`면 TX_PKT 뒤에 KWH·CO2_KG, `gpu`면 그 뒤에 GPU_H)
fn amount_headers(x: Extra) -> Vec<&'static str> {
    let mut h = AMOUNT_HEADERS.to_vec();
    let mut at = 9;
    if x.energy {
        h.splice(at..at, ["KWH", "CO2_KG"]);
        at += 2;
    }
    if x.gpu {
        h.insert(at, "GPU_H");
    }
    h
}

/// GPU 단위·시간 합(풀·프로필마다 칸의 합 — 쓰지 않았으면 `-`)
fn gpu_cell(v: &Value) -> String {
    let hours: Vec<f64> = v["gpu"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["hours"].as_f64())
        .collect();
    if hours.is_empty() {
        "-".into()
    } else {
        format!("{:.3}", hours.iter().sum::<f64>())
    }
}

/// 전력 칸(0이면 서버가 싣지 않는다 — `-`)
fn energy_cell(v: &Value) -> String {
    if v.is_null() { "-".into() } else { dec(v) }
}

fn amounts(v: &Value, x: Extra) -> Vec<String> {
    let mut row = vec![
        dec(&v["running_hours"]),
        dec(&v["vcpu_hours_running"]),
        dec(&v["memory_gib_hours_running"]),
        dec(&v["disk_gib_hours"]),
        dec(&v["cpu_seconds"]),
        bytes(&v["net_rx_bytes"]),
        bytes(&v["net_tx_bytes"]),
        cell(&v["net_rx_packets"]),
        cell(&v["net_tx_packets"]),
        v["coverage"]
            .as_f64()
            .map_or_else(|| "-".into(), |c| format!("{:.1}%", c * 100.0)),
        quality(v),
    ];
    let mut at = 9;
    if x.energy {
        row.splice(
            at..at,
            [energy_cell(&v["energy_kwh"]), energy_cell(&v["co2_kg"])],
        );
        at += 2;
    }
    if x.gpu {
        row.insert(at, gpu_cell(v));
    }
    row
}

/// 내보내기(CSV)를 그대로
async fn export_csv(
    client: &Client,
    kind: &str,
    mut query: Vec<(String, String)>,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    query.push(("kind".into(), kind.into()));
    query.push(("format".into(), "csv".into()));
    let resp = client
        .request(Method::GET, "/usage/export")
        .query(&query)
        .send()
        .await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let text = resp.text().await?;
    if !status.is_success() {
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        return Err(failure(status, &headers, &body));
    }
    out.write_all(text.as_bytes())?;
    Ok(())
}

async fn get(client: &Client, path: &str, query: &[(String, String)]) -> anyhow::Result<Value> {
    client
        .send(client.request(Method::GET, path).query(query))
        .await
}

async fn folder_id(client: &Client, folder: Option<&str>) -> anyhow::Result<Option<String>> {
    match folder {
        Some(f) => Ok(Some(resolve_folder(client, "vm", f).await?.ok_or_else(
            || anyhow::anyhow!("--folder / is every VM; leave --folder out"),
        )?)),
        None => Ok(None),
    }
}

fn include(deleted: bool, templates: bool, x: Extra, q: &mut Vec<(String, String)>) {
    let mut inc = Vec::new();
    if deleted {
        inc.push("deleted");
    }
    if templates {
        inc.push("templates");
    }
    if x.energy {
        inc.push("energy");
    }
    if x.gpu {
        inc.push("gpu");
    }
    if !inc.is_empty() {
        q.push(("include".into(), inc.join(",")));
    }
}

pub(crate) async fn usage(
    client: &Client,
    args: UsageArgs,
    output: UsageOut,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    match args.cmd {
        None => {
            let mut q = Vec::new();
            let tz = args.range.query(&mut q);
            if let Some(f) = folder_id(client, args.folder.as_deref()).await? {
                q.push(("folder".into(), f));
            }
            if let Some(s) = &args.search {
                q.push(("q".into(), s.clone()));
            }
            if let Some(s) = &args.sort {
                q.push(("sort".into(), s.clone()));
            }
            let extra = Extra::of(&args.include);
            include(args.deleted, args.templates, extra, &mut q);
            if output == UsageOut::Csv {
                return export_csv(client, "vms", q, out).await;
            }
            q.push(("per_page".into(), "1000".into()));
            let mut list = get(client, "/usage/vms", &q).await?;
            // 1,000줄 넘으면 이어 읽는다.
            let total = list["total_rows"].as_u64().unwrap_or(0) as usize;
            let mut page = 1;
            while list["rows"].as_array().map_or(total, Vec::len) < total {
                page += 1;
                let mut more = q.clone();
                more.push(("page".into(), page.to_string()));
                let next = get(client, "/usage/vms", &more).await?;
                let rows = next["rows"].as_array().cloned().unwrap_or_default();
                if rows.is_empty() {
                    break;
                }
                if let Some(a) = list["rows"].as_array_mut() {
                    a.extend(rows);
                }
            }
            if output == UsageOut::Json {
                return Ok(print_json(out, &list)?);
            }
            writeln!(out, "{}", period_line(&list, &tz))?;
            let mut headers = vec!["NAME", "FOLDER"];
            headers.extend(amount_headers(extra));
            let mut rows: Vec<Vec<String>> = list["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| {
                    let mut name = cell(&r["name"]);
                    if r["deleted"] == true {
                        name.push_str(" (deleted)");
                    }
                    let mut row = vec![name, cell(&r["folder_path"])];
                    row.extend(amounts(r, extra));
                    row
                })
                .collect();
            let mut total_row = vec!["TOTAL".to_string(), String::new()];
            total_row.extend(amounts(&list["totals"], extra));
            rows.push(total_row);
            table(out, &headers, &rows)?;
        }
        Some(UsageCmd::Vm {
            vm,
            range,
            step,
            include: inc,
        }) => {
            let mut q = Vec::new();
            let tz = range.query(&mut q);
            if let Some(s) = &step {
                q.push(("step".into(), s.clone()));
            }
            let extra = Extra::of(&inc);
            include(false, false, extra, &mut q);
            if output == UsageOut::Csv {
                q.push(("vm".into(), vm.clone()));
                return export_csv(client, "vm", q, out).await;
            }
            let v = get(client, &format!("/usage/vms/{}", seg(&vm)), &q).await?;
            if output == UsageOut::Json {
                return Ok(print_json(out, &v)?);
            }
            let mut title = format!("{} ({})", cell(&v["name"]), cell(&v["vm"]));
            if v["deleted"] == true {
                title.push_str(" — deleted");
            }
            writeln!(out, "{title}")?;
            writeln!(out, "{}", period_line(&v, &tz))?;
            writeln!(out)?;
            let t = |k: &Value| {
                k.as_u64()
                    .map_or_else(|| "-".into(), |ms| local_time(ms, &tz))
            };
            let segments: Vec<Vec<String>> = v["segments"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| {
                    let mut vcpus = cell(&s["vcpus"]);
                    if let Some(c) = s["configured_vcpus"].as_u64() {
                        vcpus.push_str(&format!(" (→{c})"));
                    }
                    let mut mem = cell(&s["memory_mib"]);
                    if let Some(c) = s["configured_memory_mib"].as_u64() {
                        mem.push_str(&format!(" (→{c})"));
                    }
                    let by = match (
                        s["changed_by"]["actor"].as_str(),
                        s["changed_by"]["source"].as_str(),
                    ) {
                        (Some(a), Some(src)) => format!("{a} ({src})"),
                        (None, Some(src)) => src.to_string(),
                        _ => "system".into(),
                    };
                    vec![
                        t(&s["from_ms"]),
                        t(&s["until_ms"]),
                        cell(&s["power"]),
                        vcpus,
                        mem,
                        s["disks"].as_array().map_or(0, Vec::len).to_string(),
                        cell(&s["folder_path"]),
                        by,
                    ]
                })
                .collect();
            table(
                out,
                &[
                    "FROM",
                    "UNTIL",
                    "POWER",
                    "VCPUS",
                    "MEMORY_MIB",
                    "DISKS",
                    "FOLDER",
                    "CHANGED_BY",
                ],
                &segments,
            )?;
            writeln!(out)?;
            let mut headers = vec!["PERIOD"];
            headers.extend(amount_headers(extra));
            let mut bars: Vec<Vec<String>> = v["bars"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|b| {
                    let mut row = vec![cell(&b["label"])];
                    row.extend(amounts(b, extra));
                    row
                })
                .collect();
            let mut total_row = vec!["TOTAL".to_string()];
            total_row.extend(amounts(&v["totals"], extra));
            bars.push(total_row);
            table(out, &headers, &bars)?;
        }
        Some(UsageCmd::Folders {
            range,
            folder,
            deleted,
            include: inc,
        }) => {
            let mut q = Vec::new();
            let tz = range.query(&mut q);
            if let Some(f) = folder_id(client, folder.as_deref()).await? {
                q.push(("folder".into(), f));
            }
            let extra = Extra::of(&inc);
            include(deleted, false, extra, &mut q);
            if output == UsageOut::Csv {
                return export_csv(client, "folders", q, out).await;
            }
            let v = get(client, "/usage/folders", &q).await?;
            if output == UsageOut::Json {
                return Ok(print_json(out, &v)?);
            }
            writeln!(out, "{}", period_line(&v, &tz))?;
            let mut headers = vec!["PATH", "VMS"];
            headers.extend(amount_headers(extra));
            let rows: Vec<Vec<String>> = v["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| {
                    let mut path = cell(&r["path"]);
                    if r["deleted"] == true {
                        path.push_str(" (deleted)");
                    }
                    let mut row = vec![path, cell(&r["vms"])];
                    row.extend(amounts(r, extra));
                    row
                })
                .collect();
            table(out, &headers, &rows)?;
        }
        Some(UsageCmd::Ledger) => {
            let v = get(client, "/usage/ledger", &[]).await?;
            if output == UsageOut::Json {
                return Ok(print_json(out, &v)?);
            }
            let rows: Vec<Vec<String>> = v["members"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| {
                    let ranges = |key: &str| {
                        let s = m[key]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|g| format!("{}-{}", cell(&g[0]), cell(&g[1])))
                            .collect::<Vec<_>>()
                            .join(",");
                        if s.is_empty() { "-".to_string() } else { s }
                    };
                    vec![
                        m["name"]
                            .as_str()
                            .map_or_else(|| cell(&m["node"]), str::to_string),
                        cell(&m["index"]),
                        cell(&m["digest"]),
                        ranges("gaps"),
                        ranges("lost"),
                        cell(&m["error"]),
                    ]
                })
                .collect();
            table(
                out,
                &["NODE", "INDEX", "DIGEST", "GAPS", "LOST", "ERROR"],
                &rows,
            )?;
            writeln!(
                out,
                "{}",
                if v["agree"] == true {
                    "ledgers agree"
                } else {
                    "ledgers differ (or a member did not answer)"
                }
            )?;
        }
        Some(UsageCmd::Volumes {
            range,
            unattached,
            deleted,
        }) => {
            let mut q = Vec::new();
            let tz = range.query(&mut q);
            if unattached {
                q.push(("attached".into(), "false".into()));
            }
            include(deleted, false, Extra::default(), &mut q);
            if output == UsageOut::Csv {
                return export_csv(client, "volumes", q, out).await;
            }
            let v = get(client, "/usage/volumes", &q).await?;
            if output == UsageOut::Json {
                return Ok(print_json(out, &v)?);
            }
            writeln!(out, "{}", period_line(&v, &tz))?;
            let rows: Vec<Vec<String>> = v["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| {
                    let mut name = cell(&r["name"]);
                    if r["deleted"] == true {
                        name.push_str(" (deleted)");
                    }
                    let hours = r["ms"].as_u64().map_or_else(
                        || "-".into(),
                        |ms| format!("{:.3}", ms as f64 / 3_600_000.0),
                    );
                    vec![
                        name,
                        cell(&r["pool"]["name"]),
                        bytes(&r["size_bytes"]),
                        hours,
                        dec(&r["gib_hours"]),
                    ]
                })
                .collect();
            table(out, &["NAME", "POOL", "SIZE", "HOURS", "GIB_H"], &rows)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::fake_api::{Reply, fake_api_with};

    fn amounts_json(hours: f64, packets: u64) -> Value {
        json!({
            "running_hours": hours, "vcpu_hours_running": hours * 2.0, "memory_gib_hours_running": hours,
            "disk_gib_hours": 240.0, "cpu_seconds": 1800.5, "net_rx_bytes": 3u64 << 30, "net_tx_bytes": 512,
            "net_rx_packets": packets, "net_tx_packets": packets / 2, "coverage": 1.0, "quality": []
        })
    }

    fn list() -> Value {
        let mut a = amounts_json(24.0, 1000);
        a["name"] = json!("web");
        a["folder_path"] = json!("/prod");
        let mut b = amounts_json(1.5, 10);
        b["name"] = json!("old");
        b["folder_path"] = json!("/");
        b["deleted"] = json!(true);
        b["coverage"] = json!(0.5);
        b["quality"] = json!(["partial", "late"]);
        json!({
            "from_ms": 1_793_491_200_000u64, "until_ms": 1_793_577_600_000u64, "tz": "Asia/Seoul",
            "window": { "from_ms": 1_793_491_200_000u64, "until_ms": 1_793_577_600_000u64 },
            "hour_aligned": true, "open": false, "final": true, "hidden_segments": 2,
            "total_rows": 2, "rows": [a, b], "totals": amounts_json(25.5, 1010)
        })
    }

    /// 표 스냅숏: 머리 한 줄(연도 포함 절대 시각·시간대·확정·가려진 구간), 열, 합계 줄.
    #[tokio::test]
    async fn the_vm_table_shows_absolute_times_and_a_total() {
        let (client, seen) = fake_api_with(|_| Reply::Json(200, list())).await;
        let mut out = Vec::new();
        let args = UsageArgs {
            cmd: None,
            range: UsageRange {
                period: Some("prev-month".into()),
                tz: Some("Asia/Seoul".into()),
                ..UsageRange::default()
            },
            folder: None,
            search: None,
            deleted: true,
            templates: false,
            include: vec![],
            sort: None,
        };
        usage(&client, args, UsageOut::Table, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "period 2026-11-01 09:00 – 2026-11-02 09:00 (Asia/Seoul); final; 2 segment(s) hidden (no permission)\n\
             NAME           FOLDER  RUN_H   VCPU_H  MEM_GIB_H  DISK_GIB_H  CPU_S     RX      TX    RX_PKT  TX_PKT  COVER   QUALITY\n\
             web            /prod   24.000  48.000  24.000     240.000     1800.500  3.0GiB  512B  1000    500     100.0%  -\n\
             old (deleted)  /       1.500   3.000   1.500      240.000     1800.500  3.0GiB  512B  10      5       50.0%   partial,late\n\
             TOTAL                  25.500  51.000  25.500     240.000     1800.500  3.0GiB  512B  1010    505     100.0%  -\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen[0].path(),
            "/api/v1/usage/vms?period=prev_month&tz=Asia%2FSeoul&include=deleted&per_page=1000"
        );
    }

    /// 장부 요약: 구성원마다 한 줄(이름, 없으면 id), 빈 구간·답하지 못한 까닭, 끝에 같은지
    #[tokio::test]
    async fn ledger_lists_members_and_whether_they_agree() {
        let body = json!({ "agree": false, "members": [
            { "node": "00000000-0000-0000-0000-000000000001", "name": "svc01", "index": 120,
              "digest": "00000000000000ab", "gaps": [[3, 9]], "lost": [[1, 2]] },
            { "node": "00000000-0000-0000-0000-000000000002", "error": "no answer in time" }
        ]});
        let (client, seen) = fake_api_with(move |_| Reply::Json(200, body.clone())).await;
        let mut out = Vec::new();
        let args = UsageArgs {
            cmd: Some(UsageCmd::Ledger),
            range: UsageRange::default(),
            folder: None,
            search: None,
            deleted: false,
            templates: false,
            include: vec![],
            sort: None,
        };
        usage(&client, args, UsageOut::Table, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("svc01"), "{text}");
        assert!(
            text.contains("00000000000000ab") && text.contains("3-9") && text.contains("1-2"),
            "{text}"
        );
        assert!(
            text.contains("00000000-0000-0000-0000-000000000002")
                && text.contains("no answer in time"),
            "{text}"
        );
        assert!(
            text.ends_with("ledgers differ (or a member did not answer)\n"),
            "{text}"
        );
        assert_eq!(seen.lock().unwrap()[0].path(), "/api/v1/usage/ledger");
    }

    /// CSV는 서버의 내보내기를 바이트 그대로 낸다(`kind`·`format=csv`와 같은 조건).
    #[tokio::test]
    async fn csv_is_the_server_export_verbatim() {
        let body = "period_from,period_until,tz,volume,name\n2026-11-01T00:00:00Z,2026-11-02T00:00:00Z,UTC,x,\"a,b\"\n";
        let (client, seen) =
            fake_api_with(move |_| Reply::Text(200, "text/csv", body.into())).await;
        let mut out = Vec::new();
        let args = UsageArgs {
            cmd: Some(UsageCmd::Volumes {
                range: UsageRange {
                    from: Some("2026-11-01T00:00:00Z".into()),
                    until: Some("2026-11-02T00:00:00Z".into()),
                    tz: Some("UTC".into()),
                    ..UsageRange::default()
                },
                unattached: true,
                deleted: false,
            }),
            range: UsageRange::default(),
            folder: None,
            search: None,
            deleted: false,
            templates: false,
            include: vec![],
            sort: None,
        };
        usage(&client, args, UsageOut::Csv, &mut out).await.unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), body);
        assert_eq!(
            seen.lock().unwrap()[0].path(),
            "/api/v1/usage/export?from=2026-11-01T00%3A00%3A00Z&until=2026-11-02T00%3A00%3A00Z&tz=UTC&attached=false&kind=volumes&format=csv"
        );
    }

    /// VM 하나: 구간 표(보류 값 →, 누가·출처)와 단계 표
    #[tokio::test]
    async fn one_vm_shows_segments_and_bars() {
        let mut bar = amounts_json(24.0, 100);
        bar["label"] = json!("2026-11-01");
        let detail = json!({
            "from_ms": 1_793_491_200_000u64, "until_ms": 1_793_577_600_000u64, "tz": "UTC",
            "window": { "from_ms": 1_793_491_200_000u64, "until_ms": 1_793_577_600_000u64 },
            "hour_aligned": true, "open": true, "final": false, "hidden_segments": 0,
            "vm": "00000000-0000-0000-0000-000000000001", "name": "web", "deleted": false, "step": "day",
            "segments": [
                { "from_ms": 1_793_491_200_000u64, "until_ms": 1_793_534_400_000u64, "power": "running", "vcpus": 1,
                  "memory_mib": 1024, "nics": 1, "nics_tap": 1, "name": "web", "folder_path": "/", "raft_index": 3,
                  "changed_by": { "actor": "admin", "source": "web" } },
                { "from_ms": 1_793_534_400_000u64, "until_ms": 1_793_577_600_000u64, "power": "running", "vcpus": 2,
                  "configured_vcpus": 4, "memory_mib": 1024, "disks": ["d"], "nics": 1, "nics_tap": 1, "name": "web",
                  "folder_path": "/", "raft_index": 9 }
            ],
            "disks": [], "bars": [bar], "totals": amounts_json(24.0, 100)
        });
        let (client, _) = fake_api_with(move |_| Reply::Json(200, detail.clone())).await;
        let mut out = Vec::new();
        let args = UsageArgs {
            cmd: Some(UsageCmd::Vm {
                vm: "web".into(),
                range: UsageRange {
                    tz: Some("UTC".into()),
                    ..UsageRange::default()
                },
                step: None,
                include: vec![],
            }),
            range: UsageRange::default(),
            folder: None,
            search: None,
            deleted: false,
            templates: false,
            include: vec![],
            sort: None,
        };
        usage(&client, args, UsageOut::Table, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "web (00000000-0000-0000-0000-000000000001)\n\
             period 2026-11-01 00:00 – 2026-11-02 00:00 (UTC); includes the current hour — not final\n\
             \n\
             FROM              UNTIL             POWER    VCPUS   MEMORY_MIB  DISKS  FOLDER  CHANGED_BY\n\
             2026-11-01 00:00  2026-11-01 12:00  running  1       1024        0      /       admin (web)\n\
             2026-11-01 12:00  2026-11-02 00:00  running  2 (→4)  1024        1      /       system\n\
             \n\
             PERIOD      RUN_H   VCPU_H  MEM_GIB_H  DISK_GIB_H  CPU_S     RX      TX    RX_PKT  TX_PKT  COVER   QUALITY\n\
             2026-11-01  24.000  48.000  24.000     240.000     1800.500  3.0GiB  512B  100     50      100.0%  -\n\
             TOTAL       24.000  48.000  24.000     240.000     1800.500  3.0GiB  512B  100     50      100.0%  -\n"
        );
    }

    /// 계획 93-3: `--include energy`면 `include=energy`를 보내고 TX_PKT 뒤에 KWH·CO2_KG 열(없으면 `-`). CSV는 내보내기 그대로.
    #[tokio::test]
    async fn include_energy_adds_kwh_and_carbon_columns() {
        let mut v = list();
        v["rows"][0]["energy_kwh"] = json!(1.2);
        v["rows"][0]["co2_kg"] = json!(0.509);
        v["totals"]["energy_kwh"] = json!(1.2);
        v["totals"]["co2_kg"] = json!(0.509);
        let (client, seen) = fake_api_with(move |_| Reply::Json(200, v.clone())).await;
        let mut out = Vec::new();
        let args = UsageArgs {
            cmd: None,
            range: UsageRange {
                period: Some("today".into()),
                tz: Some("UTC".into()),
                ..UsageRange::default()
            },
            folder: None,
            search: None,
            deleted: false,
            templates: false,
            include: vec!["energy".into()],
            sort: Some("energy_kwh".into()),
        };
        usage(&client, args, UsageOut::Table, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[1].contains("TX_PKT  KWH    CO2_KG  COVER"), "{text}");
        assert!(
            lines[2].contains("  500     1.200  0.509   100.0%"),
            "{text}"
        );
        assert!(
            lines[3].contains("  5       -      -       50.0%"),
            "{text}"
        );
        assert_eq!(
            seen.lock().unwrap()[0].path(),
            "/api/v1/usage/vms?period=today&tz=UTC&sort=energy_kwh&include=energy&per_page=1000"
        );

        let (client, seen) =
            fake_api_with(|_| Reply::Text(200, "text/csv", "a,energy_kwh\n".into())).await;
        let args = UsageArgs {
            cmd: Some(UsageCmd::Folders {
                range: UsageRange {
                    tz: Some("UTC".into()),
                    ..UsageRange::default()
                },
                folder: None,
                deleted: false,
                include: vec!["energy".into()],
            }),
            range: UsageRange::default(),
            folder: None,
            search: None,
            deleted: false,
            templates: false,
            include: vec![],
            sort: None,
        };
        let mut out = Vec::new();
        usage(&client, args, UsageOut::Csv, &mut out).await.unwrap();
        assert_eq!(out, b"a,energy_kwh\n");
        assert_eq!(
            seen.lock().unwrap()[0].path(),
            "/api/v1/usage/export?tz=UTC&include=energy&kind=folders&format=csv"
        );
    }

    /// 계획 94: `--include energy,gpu`면 `include=energy,gpu`를 보내고 CO2_KG 뒤에 GPU_H(풀·프로필 합, 없으면 `-`)
    #[tokio::test]
    async fn include_gpu_adds_gpu_hours_column() {
        let mut v = list();
        v["rows"][0]["gpu"] = json!([{ "pool": "a100", "hours": 2.5 }, { "pool": "mig", "profile": "1g.10gb", "hours": 1.0 }]);
        v["totals"]["gpu"] = v["rows"][0]["gpu"].clone();
        let (client, seen) = fake_api_with(move |_| Reply::Json(200, v.clone())).await;
        let mut out = Vec::new();
        #[derive(clap::Parser)]
        struct T {
            #[command(flatten)]
            args: UsageArgs,
        }
        let t = <T as clap::Parser>::try_parse_from([
            "usage",
            "--period",
            "today",
            "--tz",
            "UTC",
            "--include",
            "energy,gpu",
        ])
        .unwrap();
        usage(&client, t.args, UsageOut::Table, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[1].contains("KWH  CO2_KG  GPU_H  COVER"), "{text}");
        assert!(lines[2].contains("  -    -       3.500  100.0%"), "{text}");
        assert!(lines[3].contains("  -    -       -      50.0%"), "{text}");
        assert_eq!(
            seen.lock().unwrap()[0].path(),
            "/api/v1/usage/vms?period=today&tz=UTC&include=energy%2Cgpu&per_page=1000"
        );
    }
}
