//! 라이선스(계획 119): `license show|add|preview|remove|join-check|report|cluster-id`. 옛 `subscription`은 그대로 둔다.
//!
//! 응답은 `Value`로 읽는다(새 서버가 더한 칸은 지나친다).

use std::io::Write;
use std::path::PathBuf;

use anyhow::Context;
use clap::{ArgGroup, Subcommand};
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

#[derive(Debug, Subcommand)]
pub(crate) enum LicenseCmd {
    /// 상태(기준, 사용/보유, 유예, 업데이트 권리, 향후 부족)와 키 목록
    Show,
    /// 키를 추가한다(여러 키의 보유량을 합산한다. 새 키의 `replaces`는 이전 키를 새 키의 시작일에 제외한다).
    #[command(group(ArgGroup::new("source").required(true).args(["key", "file"])))]
    Add {
        /// `opl2.<payload>.<signature>`
        key: Option<String>,
        /// 키가 든 파일(`-`면 표준 입력)
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// 키를 추가하면 무엇이 변경되는지 미리 본다(저장하지 않는다).
    #[command(group(ArgGroup::new("source").required(true).args(["key", "file"])))]
    Preview {
        key: Option<String>,
        /// 키가 든 파일(`-`면 표준 입력)
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// 키 하나를 삭제한다(키 id나 지문).
    Remove { key: String },
    /// 노드를 추가하면 보유 라이선스가 부족한지 확인한다.
    JoinCheck {
        /// 추가할 노드의 CPU 소켓 수
        #[arg(long, default_value_t = 1)]
        sockets: u32,
        /// 추가할 노드의 물리 코어 수(모르면 소켓당 16으로 계산한다)
        #[arg(long)]
        cores: Option<u32>,
        /// 위트니스 노드(집계에서 제외)
        #[arg(long)]
        witness: bool,
    },
    /// 공급자에게 보낼 서명된 사용 보고서(JSON)를 저장한다.
    Report {
        /// 저장할 파일(없으면 표준 출력)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 키를 클러스터에 바인딩할 때 사용하는 클러스터 ID(폐쇄망에서 공급자에게 보낸다)
    ClusterId,
}

fn date(at: &Value) -> String {
    at.as_u64()
        .map_or_else(|| "-".into(), orbivisor_types::subscription::date)
}

fn unit(metric: &Value) -> &'static str {
    if metric == "core" { "cores" } else { "nodes" }
}

/// `license show`의 줄(요약 → 키 표는 따로)
pub(crate) fn status_lines(s: &Value) -> Vec<String> {
    let mut state = cell(&s["state"]);
    if s["development"] == true {
        state.push_str(" (development key)");
    }
    let mut lines = vec![format!("state: {state}")];
    if !s["metric"].is_null() {
        lines.push(format!("metric: {}", cell(&s["metric"])));
    }
    lines.push(format!(
        "{}: {}/{}",
        unit(&s["metric"]),
        cell(&s["used"]),
        cell(&s["entitled"])
    ));
    for key in ["customer", "level"] {
        if !s[key].is_null() {
            lines.push(format!("{key}: {}", cell(&s[key])));
        }
    }
    if !s["ends_at"].is_null() {
        lines.push(format!("ends: {}", date(&s["ends_at"])));
    }
    if !s["over_since"].is_null() {
        lines.push(format!(
            "short since: {} (grace until {}{})",
            date(&s["over_since"]),
            date(&s["grace_until"]),
            if s["join_blocked"] == true {
                "; adding nodes is blocked"
            } else {
                ""
            }
        ));
    }
    if !s["updates_until"].is_null() {
        lines.push(format!(
            "updates: until {}{}",
            date(&s["updates_until"]),
            if s["updates_blocked"] == true {
                " (blocked)"
            } else {
                ""
            }
        ));
    }
    if s["build_after_support"] == true {
        lines.push("warning: this build is newer than the maintenance period".into());
    }
    for f in s["shortfalls"].as_array().into_iter().flatten() {
        lines.push(format!(
            "warning: on {} the license drops to {} {} (using {})",
            date(&f["at"]),
            cell(&f["entitled"]),
            unit(&s["metric"]),
            cell(&f["used"])
        ));
    }
    lines.push(format!("cluster id: {}", cell(&s["cluster_id"])));
    lines
}

fn key_rows(s: &Value) -> Vec<Vec<String>> {
    s["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|k| {
            let period = match (k["starts_at"].as_u64(), k["term"].as_str()) {
                (Some(_), Some("perpetual")) => {
                    format!(
                        "{}~ (support {})",
                        date(&k["starts_at"]),
                        date(&k["support_until"])
                    )
                }
                (Some(_), _) => format!("{}~{}", date(&k["starts_at"]), date(&k["expires_at"])),
                _ => "-".into(),
            };
            let mut state = cell(&k["state"]);
            if let Some(by) = k["replaced_by"].as_str() {
                state.push_str(&format!(" (by {by})"));
            } else if let Some(e) = k["error"].as_str() {
                state.push_str(&format!(" ({e})"));
            }
            vec![
                k["id"].as_str().unwrap_or("-").to_string(),
                cell(&k["fingerprint"]),
                format!(
                    "{} {}",
                    k["quantity"].as_u64().map_or("-".into(), |q| q.to_string()),
                    k["metric"].as_str().unwrap_or("")
                )
                .trim()
                .to_string(),
                k["term"].as_str().unwrap_or("-").to_string(),
                period,
                state,
            ]
        })
        .collect()
}

fn print_status(out: &mut (dyn Write + Send), json_out: bool, s: &Value) -> anyhow::Result<()> {
    if json_out {
        print_json(out, s)?;
        return Ok(());
    }
    for line in status_lines(s) {
        writeln!(out, "{line}")?;
    }
    let rows = key_rows(s);
    if !rows.is_empty() {
        writeln!(out)?;
        table(
            out,
            &["ID", "FINGERPRINT", "QUANTITY", "TERM", "PERIOD", "STATE"],
            &rows,
        )?;
    }
    Ok(())
}

/// `license preview`의 줄
pub(crate) fn preview_lines(p: &Value) -> Vec<String> {
    if p["ok"] != true {
        return vec![format!("cannot add: {}", cell(&p["error"]))];
    }
    let metric = if p["after"]["metric"].is_null() {
        &p["before"]["metric"]
    } else {
        &p["after"]["metric"]
    };
    let mut lines = vec![format!(
        "{}: {}/{} -> {}/{} ({} -> {})",
        unit(metric),
        cell(&p["before"]["used"]),
        cell(&p["before"]["entitled"]),
        cell(&p["after"]["used"]),
        cell(&p["after"]["entitled"]),
        cell(&p["before"]["state"]),
        cell(&p["after"]["state"]),
    )];
    for id in p["retires"].as_array().into_iter().flatten() {
        lines.push(format!("retires: {}", cell(id)));
    }
    for f in p["after"]["shortfalls"].as_array().into_iter().flatten() {
        lines.push(format!(
            "warning: on {} the license drops to {} (using {})",
            date(&f["at"]),
            cell(&f["entitled"]),
            cell(&f["used"])
        ));
    }
    lines
}

fn read_key(key: Option<String>, file: Option<PathBuf>) -> anyhow::Result<String> {
    Ok(match key {
        Some(key) => key,
        None => match file {
            Some(path) if path.as_os_str() == "-" => {
                crate::cli::read_stdin_key(&mut std::io::stdin().lock())?
            }
            file => crate::cli::read_password(file.as_ref(), "")?,
        },
    }
    .trim()
    .to_string())
}

pub(crate) async fn license(
    client: &Client,
    cmd: LicenseCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        LicenseCmd::Show => {
            let s = client.get("/license").await?;
            print_status(out, json_out, &s)?;
        }
        LicenseCmd::Add { key, file } => {
            let key = read_key(key, file)?;
            let s = client.post("/license/keys", &json!({ "key": key })).await?;
            print_status(out, json_out, &s)?;
        }
        LicenseCmd::Preview { key, file } => {
            let key = read_key(key, file)?;
            let p = client
                .post("/license/keys/preview", &json!({ "key": key }))
                .await?;
            if json_out {
                print_json(out, &p)?;
            } else {
                for line in preview_lines(&p) {
                    writeln!(out, "{line}")?;
                }
            }
        }
        LicenseCmd::Remove { key } => {
            let s = client
                .delete(&format!("/license/keys/{}", seg(&key)))
                .await?;
            print_status(out, json_out, &s)?;
        }
        LicenseCmd::JoinCheck {
            sockets,
            cores,
            witness,
        } => {
            let mut path = format!("/license/join-check?sockets={sockets}&witness={witness}");
            if let Some(c) = cores {
                path.push_str(&format!("&cores={c}"));
            }
            let j = client.get(&path).await?;
            if json_out {
                print_json(out, &j)?;
            } else {
                writeln!(
                    out,
                    "{}: {} -> {} / {}",
                    unit(&j["metric"]),
                    cell(&j["used"]),
                    cell(&j["after"]),
                    cell(&j["entitled"])
                )?;
                if j["allowed"] != true {
                    writeln!(
                        out,
                        "blocked: {} short and the grace period is over; add a license key first",
                        cell(&j["shortfall"])
                    )?;
                } else if j["over"] == true {
                    writeln!(
                        out,
                        "warning: {} short; allowed until {} (grace period)",
                        cell(&j["shortfall"]),
                        date(&j["grace_until"])
                    )?;
                } else {
                    writeln!(out, "ok")?;
                }
            }
        }
        LicenseCmd::Report { out: file } => {
            let report = client.get("/license/report").await?;
            let text = serde_json::to_string_pretty(&report)? + "\n";
            match file {
                Some(path) => std::fs::write(&path, text)
                    .with_context(|| format!("cannot write {}", path.display()))?,
                None => out.write_all(text.as_bytes())?,
            }
        }
        LicenseCmd::ClusterId => {
            let s = client.get("/license").await?;
            writeln!(out, "{}", cell(&s["cluster_id"]))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::fake_api;

    fn status() -> Value {
        json!({
            "state": "over_limit", "metric": "core", "used": 52, "entitled": 48,
            "used_nodes": 3, "used_cores": 52, "customer": "Acme", "level": "standard",
            "ends_at": 1_800_000_000u64, "over_since": 1_790_000_000u64,
            "grace_until": 1_792_592_000u64, "join_blocked": false,
            "updates_until": 1_830_000_000u64, "updates_blocked": false,
            "shortfalls": [{ "at": 1_800_000_000u64, "entitled": 32, "used": 52 }],
            "keys": [
                { "fingerprint": "0123456789ab", "state": "active", "id": "acme-a", "metric": "core",
                  "quantity": 32, "term": "subscription", "starts_at": 1_780_000_000u64,
                  "expires_at": 1_830_000_000u64, "replaced_by": "acme-c" },
                { "fingerprint": "ba9876543210", "state": "invalid", "error": "bad signature" }
            ],
            "nodes": [], "cluster_id": "ab"
        })
    }

    #[test]
    fn show_lines_and_rows() {
        assert_eq!(
            status_lines(&status()),
            [
                "state: over_limit",
                "metric: core",
                "cores: 52/48",
                "customer: Acme",
                "level: standard",
                "ends: 2027-01-15",
                "short since: 2026-09-21 (grace until 2026-10-21)",
                "updates: until 2027-12-28",
                "warning: on 2027-01-15 the license drops to 32 cores (using 52)",
                "cluster id: ab",
            ]
        );
        let rows = key_rows(&status());
        assert_eq!(
            rows[0],
            [
                "acme-a",
                "0123456789ab",
                "32 core",
                "subscription",
                "2026-05-28~2027-12-28",
                "active (by acme-c)"
            ]
        );
        assert_eq!(rows[1][0], "-");
        assert_eq!(rows[1][5], "invalid (bad signature)");
    }

    #[test]
    fn preview_lines_say_what_changes() {
        let p = json!({
            "ok": true,
            "before": { "state": "over_limit", "metric": "core", "used": 52, "entitled": 48 },
            "after": { "state": "active", "metric": "core", "used": 52, "entitled": 64 },
            "retires": ["acme-a"]
        });
        assert_eq!(
            preview_lines(&p),
            [
                "cores: 52/48 -> 52/64 (over_limit -> active)",
                "retires: acme-a"
            ]
        );
        let bad = json!({ "ok": false, "error": "this cluster counts cores; the key counts nodes",
                          "before": {}, "after": {} });
        assert_eq!(
            preview_lines(&bad),
            ["cannot add: this cluster counts cores; the key counts nodes"]
        );
    }

    #[tokio::test]
    async fn commands_call_the_license_api() {
        let (client, seen) = fake_api(|_, path| {
            if path.starts_with("/api/v1/license/join-check") {
                (200, json!({ "allowed": true, "over": true, "metric": "core", "used": 16,
                              "after": 48, "entitled": 32, "shortfall": 16,
                              "grace_until": 1_800_000_000u64 }))
            } else if path == "/api/v1/license/keys/preview" {
                (200, json!({ "ok": true, "before": { "used": 1, "entitled": 0, "state": "none" },
                              "after": { "used": 1, "entitled": 3, "state": "active", "metric": "node" } }))
            } else {
                (200, status())
            }
        })
        .await;
        let mut out = Vec::new();
        for cmd in [
            LicenseCmd::Show,
            LicenseCmd::Add {
                key: Some(" opl2.a.b ".into()),
                file: None,
            },
            LicenseCmd::Preview {
                key: Some("opl2.a.b".into()),
                file: None,
            },
            LicenseCmd::Remove {
                key: "acme a".into(),
            },
            LicenseCmd::JoinCheck {
                sockets: 2,
                cores: None,
                witness: false,
            },
            LicenseCmd::ClusterId,
        ] {
            license(&client, cmd, false, &mut out).await.unwrap();
        }
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .map(|s| s.line.as_str())
                .collect::<Vec<_>>(),
            [
                "GET /api/v1/license HTTP/1.1",
                "POST /api/v1/license/keys HTTP/1.1",
                "POST /api/v1/license/keys/preview HTTP/1.1",
                "DELETE /api/v1/license/keys/acme%20a HTTP/1.1",
                "GET /api/v1/license/join-check?sockets=2&witness=false HTTP/1.1",
                "GET /api/v1/license HTTP/1.1",
            ]
        );
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("nodes: 1/0 -> 1/3 (none -> active)"),
            "{text}"
        );
        assert!(
            text.contains("cores: 16 -> 48 / 32\nwarning: 16 short; allowed until 2027-01-15"),
            "{text}"
        );
        assert!(text.ends_with("\nab\n"), "{text}");
    }
}
