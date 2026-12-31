//! 승인형 AI 운영(계획 204): `remediation policy create|list|get|set|delete`, `remediation list|get|reject`. 승인은 웹 콘솔에서만
//! 한다 — CLI는 API 토큰을 쓰고, API 토큰으로는 승인할 수 없다.

use std::io::Write;

use anyhow::bail;
use clap::{Args, Subcommand, ValueEnum};
use reqwest::Method;
use reqwest::header::IF_MATCH;
use serde_json::{Value, json};

use crate::ask::{clean, clean_value};
use crate::cli::{print_list, unix_time};
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Action {
    VmStart,
    VmReboot,
    VmMigrate,
    VmShutdown,
    VmStop,
    HistoryRestore,
    Apply,
    NodeDrain,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum MinSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Language {
    Ko,
    En,
}

fn name<T: ValueEnum>(v: &T) -> Value {
    json!(v.to_possible_value().map(|v| v.get_name().to_string()))
}

/// 정책의 값. `set`은 지정한 것만 바꾼다.
#[derive(Args)]
pub(crate) struct PolicyOpts {
    /// 조사 계정(사용자 이름). AI는 이 계정이 볼 수 있는 대상만 조사하고, 이 계정이 할 수 있는 조치만 제안한다.
    #[arg(long, value_name = "USER")]
    account: Option<String>,
    /// 조사할 경보 규칙(여러 번 지정할 수 있다). 생략하면 모든 규칙
    #[arg(long = "rule", value_name = "RULE")]
    rules: Vec<String>,
    /// 조사할 최소 심각도(기본 warning)
    #[arg(long, value_enum)]
    min_severity: Option<MinSeverity>,
    /// 제안할 수 있는 조치(쉼표로 구분, 기본 vm-start,vm-reboot,vm-migrate,history-restore)
    #[arg(long = "action", value_enum, value_delimiter = ',')]
    actions: Vec<Action>,
    /// 필요한 승인 수(1 또는 2, 기본 1)
    #[arg(long, value_name = "N")]
    approvals: Option<u32>,
    /// 실행한 뒤 경보가 해제되기를 기다리는 시간(5~120분, 기본 10)
    #[arg(long, value_name = "MINUTES")]
    verify_minutes: Option<u32>,
    /// 한 시간에 시작할 최대 조사 수(1~20, 기본 4)
    #[arg(long, value_name = "N")]
    max_per_hour: Option<u32>,
    /// AI가 요약을 작성하는 언어(기본 ko)
    #[arg(long, value_enum)]
    language: Option<Language>,
    /// 정책을 활성화하거나 비활성화한다(기본 false). 활성화하면 경보가 발생할 때 클러스터 정보가 AI 공급자로 전송된다.
    #[arg(long, value_name = "true|false")]
    enabled: Option<bool>,
}

impl PolicyOpts {
    /// 지정한 값을 `spec`에 덮어쓴다.
    async fn apply(&self, client: &Client, spec: &mut Value) -> anyhow::Result<()> {
        if let Some(account) = &self.account {
            let users = client.get("/users").await?;
            let mut users = users["items"].as_array().into_iter().flatten();
            let Some(user) = users.find(|u| u["name"] == account.as_str()) else {
                bail!("user {account} does not exist");
            };
            spec["account"] = user["id"].clone();
        }
        self.apply_values(spec);
        Ok(())
    }

    fn apply_values(&self, spec: &mut Value) {
        if !self.rules.is_empty() {
            spec["rules"] = json!(self.rules);
        }
        if !self.actions.is_empty() {
            spec["actions"] = self.actions.iter().map(name).collect();
        }
        let values = [
            ("min_severity", self.min_severity.as_ref().map(name)),
            ("approvals", self.approvals.map(|v| json!(v))),
            ("verify_minutes", self.verify_minutes.map(|v| json!(v))),
            ("max_per_hour", self.max_per_hour.map(|v| json!(v))),
            ("language", self.language.as_ref().map(name)),
            ("enabled", self.enabled.map(|v| json!(v))),
        ];
        for (key, value) in values {
            if let Some(value) = value {
                spec[key] = value;
            }
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum PolicyCmd {
    /// 정책을 생성한다. `--account`가 필요하다. `--enabled true`를 지정하지 않으면 비활성화된 상태로 생성한다.
    Create {
        name: String,
        #[command(flatten)]
        opts: PolicyOpts,
    },
    /// `NAME ENABLED SEVERITY RULES ACTIONS APPROVALS MAX/H`
    List,
    Get {
        policy: String,
    },
    /// 지정한 값만 변경한다. 비활성화하거나 조사 계정을 변경하면 진행 중인 조사가 중지된다.
    Set {
        policy: String,
        #[command(flatten)]
        opts: PolicyOpts,
    },
    /// 정책을 삭제한다. 이미 생성된 조치 제안은 그대로이다.
    Delete {
        policy: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum RemediationCmd {
    /// 어떤 경보를 AI가 조사하고, 어떤 조치를 제안할 수 있는지 정한다.
    Policy {
        #[command(subcommand)]
        cmd: PolicyCmd,
    },
    /// 조치 제안 목록(최신순). 완료하지 않은 것만 표시한다.
    List {
        /// 완료한 조치 제안도 표시한다.
        #[arg(long)]
        closed: bool,
    },
    /// 조치 제안 하나의 경보, AI의 요약, 조치, 승인, 결과. 승인은 웹 콘솔에서 한다.
    Get { remediation: String },
    /// 조치 제안을 거절한다. 같은 대상은 6시간 동안 다시 조사하지 않는다.
    Reject {
        remediation: String,
        #[arg(long, default_value = "")]
        note: String,
    },
}

pub(crate) async fn remediation(
    client: &Client,
    cmd: RemediationCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |r: &str| format!("/remediations/{}", seg(r));
    match cmd {
        RemediationCmd::Policy { cmd } => return policy(client, cmd, json_out, out).await,
        RemediationCmd::List { closed } => {
            let mut list = client.get("/remediations").await?;
            if let Some(items) = list["items"].as_array_mut() {
                items.retain(|r| closed || r["status"]["closed_at"].is_null());
            }
            print_list(out, json_out, &list, HEADERS, row)?;
        }
        RemediationCmd::Get { remediation } => {
            let r = client.get(&path(&remediation)).await?;
            match json_out {
                true => print_json(out, &r)?,
                false => print_remediation(out, &r)?,
            }
        }
        RemediationCmd::Reject { remediation, note } => {
            let act = format!("{}/reject", path(&remediation));
            client.post(&act, &json!({ "note": note })).await?;
            writeln!(out, "remediation {remediation} rejected")?;
        }
    }
    Ok(())
}

async fn policy(
    client: &Client,
    cmd: PolicyCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |p: &str| format!("/remediation-policies/{}", seg(p));
    match cmd {
        PolicyCmd::Create { name, opts } => {
            if opts.account.is_none() {
                bail!("give --account");
            }
            let mut spec = json!({});
            opts.apply(client, &mut spec).await?;
            let body = json!({ "name": name, "spec": spec });
            let made = client.post("/remediation-policies", &body).await?;
            writeln!(out, "remediation policy {} created", cell(&made["name"]))?;
            if made["spec"]["enabled"] != true {
                writeln!(out, "it is disabled; enable it with `--enabled true`")?;
            }
        }
        PolicyCmd::List => {
            let list = client.get("/remediation-policies").await?;
            print_list(out, json_out, &list, POLICY_HEADERS, policy_row)?;
        }
        PolicyCmd::Get { policy } => print_json(out, &client.get(&path(&policy)).await?)?,
        PolicyCmd::Set { policy, opts } => {
            let current = client.get(&path(&policy)).await?;
            let mut spec = current["spec"].clone();
            opts.apply(client, &mut spec).await?;
            if spec == current["spec"] {
                bail!("nothing to change");
            }
            let body = json!({ "labels": current["labels"], "spec": spec });
            let request = client
                .request(Method::PUT, &path(&policy))
                .header(IF_MATCH, cell(&current["revision"]))
                .json(&body);
            client.send(request).await?;
            writeln!(out, "remediation policy {policy} updated")?;
        }
        PolicyCmd::Delete { policy } => {
            client.delete(&path(&policy)).await?;
            writeln!(out, "remediation policy {policy} deleted")?;
        }
    }
    Ok(())
}

const POLICY_HEADERS: &[&str] = &[
    "NAME",
    "ENABLED",
    "SEVERITY",
    "RULES",
    "ACTIONS",
    "APPROVALS",
    "MAX/H",
];

fn joined(list: &Value) -> String {
    let all: Vec<_> = list.as_array().into_iter().flatten().map(cell).collect();
    all.join(",")
}

fn policy_row(p: &Value) -> Vec<String> {
    let spec = &p["spec"];
    let rules = joined(&spec["rules"]);
    vec![
        cell(&p["name"]),
        if spec["enabled"] == true { "yes" } else { "no" }.into(),
        cell(&spec["min_severity"]),
        if rules.is_empty() {
            "all".into()
        } else {
            rules
        },
        joined(&spec["actions"]),
        cell(&spec["approvals"]),
        cell(&spec["max_per_hour"]),
    ]
}

const HEADERS: &[&str] = &["NAME", "STATE", "ALERT", "SUBJECT", "ACTION", "OPENED"];

fn row(r: &Value) -> Vec<String> {
    let r = &clean_value(r);
    let alert = &r["spec"]["alert"];
    vec![
        cell(&r["name"]),
        cell(&r["status"]["state"]),
        cell(&alert["rule_name"]),
        subject(alert),
        action(&r["status"]),
        time(&r["spec"]["opened"]),
    ]
}

fn subject(alert: &Value) -> String {
    let s = &alert["subject"];
    format!("{}/{}", cell(&s["kind"]), cell(&s["name"]))
}

fn action(status: &Value) -> String {
    match &status["proposal"] {
        Value::Null => "-".into(),
        p => format!("{} {}", cell(&p["action"]), cell(&p["target"])),
    }
}

fn time(secs: &Value) -> String {
    secs.as_i64().map_or("-".into(), unix_time)
}

fn print_remediation(out: &mut (dyn Write + Send), r: &Value) -> anyhow::Result<()> {
    // 모델과 게스트가 쓴 글이 섞여 있다.
    let summary = clean(r["status"]["summary"].as_str().unwrap_or_default());
    let r = &clean_value(r);
    let (spec, status) = (&r["spec"], &r["status"]);
    let alert = &spec["alert"];
    writeln!(out, "remediation: {}", cell(&r["name"]))?;
    writeln!(out, "policy:      {}", cell(&spec["policy_name"]))?;
    let severity = cell(&alert["severity"]);
    let rule = cell(&alert["rule_name"]);
    writeln!(
        out,
        "alert:       {rule} ({severity}) on {}",
        subject(alert)
    )?;
    if spec["related_total"].as_u64().unwrap_or(0) > 0 {
        let more = cell(&spec["related_total"]);
        writeln!(out, "related:     {more} more alerts")?;
    }
    writeln!(out, "opened:      {}", time(&spec["opened"]))?;
    writeln!(out, "state:       {}", cell(&status["state"]))?;
    if let Some(detail) = status["detail"].as_str() {
        writeln!(out, "detail:      {detail}")?;
    }
    writeln!(out, "action:      {}", action(status))?;
    for a in status["approvals"].as_array().into_iter().flatten() {
        let at = time(&a["at"]);
        writeln!(out, "approved by: {} at {at}", cell(&a["name"]))?;
    }
    if let Some(by) = status["rejected_by"].as_str() {
        writeln!(out, "rejected by: {by}")?;
    }
    if !summary.is_empty() {
        writeln!(out, "\nWritten by AI:\n{summary}")?;
    } else if let needs @ [_, ..] = status["needs"].as_array().map_or(&[][..], Vec::as_slice) {
        let needs: Vec<_> = needs.iter().map(cell).collect();
        writeln!(
            out,
            "\nThe AI summary was written from logs or audit records; it needs the privileges {}",
            needs.join(", ")
        )?;
    }
    if status["state"] == "proposed" {
        writeln!(
            out,
            "\nReview the preview and approve it in the web console: Alerts > AI remediation"
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        cmd: RemediationCmd,
    }

    #[test]
    fn set_changes_only_the_given_values() {
        let args = "x policy set ops --action vm-start,node-drain --approvals 2 --min-severity critical --enabled true";
        let RemediationCmd::Policy {
            cmd: PolicyCmd::Set { opts, .. },
        } = Cli::parse_from(args.split_whitespace()).cmd
        else {
            panic!("not a policy change");
        };
        let mut spec = json!({ "account": "a", "approvals": 1, "language": "ko" });
        opts.apply_values(&mut spec);
        assert_eq!(
            spec,
            json!({ "account": "a", "approvals": 2, "language": "ko", "min_severity": "critical",
                "actions": ["vm-start", "node-drain"], "enabled": true })
        );
        // 이름은 서버가 아는 것이다.
        let known: Vec<orbivisor_types::remediation::RemediationAction> =
            serde_json::from_value(Action::value_variants().iter().map(name).collect()).unwrap();
        assert_eq!(known.len(), Action::value_variants().len());
    }

    #[test]
    fn a_proposal_shows_what_the_ai_wrote_and_where_to_approve() {
        let r = json!({ "name": "fix-1", "spec": { "policy_name": "ops", "opened": 1_798_800_000,
            "alert": { "rule_name": "vm-down", "severity": "critical",
                "subject": { "kind": "vm", "name": "web" } } },
            "status": { "state": "proposed", "summary": "The VM is off.",
                "proposal": { "action": "vm-start", "target": "web" } } });
        assert_eq!(
            row(&r)[..5],
            ["fix-1", "proposed", "vm-down", "vm/web", "vm-start web"]
        );
        let mut out = Vec::new();
        print_remediation(&mut out, &r).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Written by AI:\nThe VM is off."), "{text}");
        assert!(text.contains("approve it in the web console"), "{text}");
    }

    #[test]
    fn text_from_the_model_cannot_drive_the_terminal() {
        let r = json!({ "name": "fix-1", "status": { "state": "unresolved", "detail": "x\u{1b}[2Jy\nstate: resolved",
            "summary": "a\u{1b}]0;title\u{7}b\nc" } });
        let mut out = Vec::new();
        print_remediation(&mut out, &r).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(
            text.contains("detail:      xy state: resolved\n"),
            "{text:?}"
        );
        assert!(text.contains("Written by AI:\nab\nc"), "{text:?}");
    }
}
