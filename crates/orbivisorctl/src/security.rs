//! 보안 기준 점검과 잠금 모드(계획 104 §4.4): `security baseline [--failed]`(`GET /security-baseline` — 점수와 항목 표),
//! `settings lockdown <off|normal|strict> [--except u1,u2] [--yes-strict]`(`PATCH /settings`의 `lockdown`).

use std::io::Write;

use anyhow::bail;
use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};

use crate::client::Client;
use crate::output::{cell, json as print_json, table};

/// `security`
#[derive(Subcommand)]
pub(crate) enum SecurityCmd {
    /// 보안 기준 점검: 점수(통과 가중치 ÷ 알 수 없음을 제외한 가중치)와 대상(클러스터·노드·VM)별 항목 결과. 클러스터·노드 항목은
    /// `cluster.read`가 있을 때만, VM은 볼 수 있는 것만 표시된다.
    Baseline {
        /// 실패·경고 항목만
        #[arg(long)]
        failed: bool,
    },
}

/// 잠금 모드(`settings lockdown`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum LockdownModeArg {
    /// 노드의 SSH·Cockpit·콘솔을 처음 상태로 복원한다.
    Off,
    /// SSH(예외 사용자만 허용)와 Cockpit을 비활성화한다. 로컬 콘솔은 비상용으로 유지한다.
    Normal,
    /// normal에 더해 로컬 콘솔 로그인도 비활성화한다(복구는 부트 로더의 rescue.target).
    Strict,
}

impl LockdownModeArg {
    fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Normal => "normal",
            Self::Strict => "strict",
        }
    }
}

const BASELINE_HEADERS: &[&str] = &["TARGET", "CHECK", "RESULT", "WEIGHT", "DETAIL"];

/// 실패·경고 항목인지
fn failed(item: &Value) -> bool {
    matches!(item["result"].as_str(), Some("fail" | "warn"))
}

/// 표의 대상 칸: `cluster`, `node/svc01`, `vm/web`
fn target(item: &Value) -> String {
    match item["target"]["kind"].as_str() {
        Some("cluster") => "cluster".into(),
        kind => format!("{}/{}", kind.unwrap_or("-"), cell(&item["target"]["name"])),
    }
}

pub(crate) async fn security(
    client: &Client,
    cmd: SecurityCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        SecurityCmd::Baseline { failed: only } => {
            let mut baseline = client.get("/security-baseline").await?;
            if only && let Some(items) = baseline["items"].as_array_mut() {
                items.retain(failed);
            }
            write_baseline(out, &baseline, json_out)?;
        }
    }
    Ok(())
}

/// 점수 줄과 항목 표(`-o json`이면 답 그대로 — `--failed`면 거른 항목)
fn write_baseline(
    out: &mut (dyn Write + Send),
    baseline: &Value,
    json_out: bool,
) -> anyhow::Result<()> {
    if json_out {
        print_json(out, baseline)?;
        return Ok(());
    }
    let items = baseline["items"].as_array().cloned().unwrap_or_default();
    let count = |r: &str| items.iter().filter(|i| i["result"] == r).count();
    writeln!(
        out,
        "score: {} (fail {}, warn {}, unknown {}, pass {})",
        cell(&baseline["score"]),
        count("fail"),
        count("warn"),
        count("unknown"),
        count("pass")
    )?;
    let rows: Vec<Vec<String>> = items
        .iter()
        .map(|i| {
            vec![
                target(i),
                cell(&i["check"]),
                cell(&i["result"]),
                cell(&i["weight"]),
                cell(&i["detail"]),
            ]
        })
        .collect();
    table(out, BASELINE_HEADERS, &rows)?;
    Ok(())
}

/// `settings lockdown`의 `PATCH /settings` 본문. strict는 `--yes-strict`가 있어야 하고 보낼 때마다 `confirm: "strict"`를
/// 싣는다(서버 400 `confirmation_required`).
pub(crate) fn lockdown_body(
    mode: LockdownModeArg,
    except: &[String],
    yes_strict: bool,
) -> anyhow::Result<Value> {
    if mode == LockdownModeArg::Strict && !yes_strict {
        bail!(
            "strict lockdown also turns off sign-in on the local console of every node; recovering a node \
             without the API needs the boot loader's rescue mode (systemd.unit=rescue.target, then \
             `orbivisord lockdown release`). Add --yes-strict to go ahead"
        );
    }
    let mut lockdown = json!({ "mode": mode.name(), "exception_users": except });
    if mode == LockdownModeArg::Strict {
        lockdown["confirm"] = json!("strict");
    }
    Ok(json!({ "lockdown": lockdown }))
}

/// `settings lockdown`: 바꾸고 무엇을 했는지와 비상 해제 길을 알린다.
pub(crate) async fn set_lockdown(
    client: &Client,
    mode: LockdownModeArg,
    except: &[String],
    yes_strict: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let body = lockdown_body(mode, except, yes_strict)?;
    client.patch("/settings", &body).await?;
    writeln!(out, "lockdown mode {}", mode.name())?;
    if mode != LockdownModeArg::Off {
        if except.is_empty() {
            writeln!(out, "ssh: off on every node (no exception users)")?;
        } else {
            writeln!(out, "ssh: only {} (root login off)", except.join(", "))?;
        }
        writeln!(
            out,
            "emergency release: run `orbivisord lockdown release` as root on the node's console \
             (`orbivisord lockdown resume` locks it again)"
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockdown_body_asks_for_strict_confirmation() {
        assert_eq!(
            lockdown_body(LockdownModeArg::Normal, &["admin".into()], false).unwrap(),
            json!({ "lockdown": { "mode": "normal", "exception_users": ["admin"] } })
        );
        assert!(lockdown_body(LockdownModeArg::Strict, &[], false).is_err());
        assert_eq!(
            lockdown_body(LockdownModeArg::Strict, &[], true).unwrap(),
            json!({ "lockdown": { "mode": "strict", "exception_users": [], "confirm": "strict" } })
        );
        assert_eq!(
            lockdown_body(LockdownModeArg::Off, &[], false).unwrap(),
            json!({ "lockdown": { "mode": "off", "exception_users": [] } })
        );
    }

    #[test]
    fn baseline_table_shows_score_and_items() {
        let baseline = json!({
            "score": 62,
            "items": [
                { "check": "lockdown", "target": { "kind": "cluster", "name": "cluster" },
                  "result": "fail", "weight": 3, "detail": "lockdown mode is off" },
                { "check": "time-sync", "target": { "kind": "node", "name": "svc01" },
                  "result": "pass", "weight": 1 },
                { "check": "vm-tpm", "target": { "kind": "vm", "name": "web" },
                  "result": "warn", "weight": 1 }
            ]
        });
        let mut out = Vec::new();
        write_baseline(&mut out, &baseline, false).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with("score: 62 (fail 1, warn 1, unknown 0, pass 1)\n"),
            "{text}"
        );
        assert!(text.contains("cluster"), "{text}");
        assert!(text.contains("node/svc01"), "{text}");
        assert!(text.contains("vm/web"), "{text}");
        assert!(text.contains("lockdown mode is off"), "{text}");
        let kept: Vec<&Value> = baseline["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| failed(i))
            .collect();
        assert_eq!(kept.len(), 2);
    }
}
