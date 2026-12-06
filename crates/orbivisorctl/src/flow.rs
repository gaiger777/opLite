//! `orbivisorctl flow …`(계획 89): 흐름 관측 범위 `flow watch create|list|extend|delete`(89-2), 보안 그룹 제안
//! `flow suggest`·`flow suggestion list|get|dismiss`(89-6). 범위는 하나 — `--vm`(여럿)·`--folder`·`--network`·
//! `--security-group`·`--label k=v`(여럿, 모두 맞는 VM). 이름은 CLI가 id로 바꿔 보낸다.

use std::io::Write;

use anyhow::{Context, bail};
use clap::{ArgGroup, Args, Subcommand};
use serde_json::{Map, Value, json};

use crate::cli::items;
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

#[derive(Debug, Subcommand)]
pub(crate) enum FlowCmd {
    /// 흐름 관측 범위(어느 VM NIC의 새 연결을 언제까지 기록하나)
    Watch {
        #[command(subcommand)]
        cmd: WatchCmd,
    },
    /// 기록된 흐름에서 보안 그룹을 제안한다(셈이 끝날 때까지 기다려 요약을 보인다)
    Suggest(SuggestArgs),
    /// 보안 그룹 제안 보기·버리기
    Suggestion {
        #[command(subcommand)]
        cmd: SuggestionCmd,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum SuggestionCmd {
    /// 볼 수 있는 제안
    List,
    /// 제안 하나: 묶음·규칙(확신도)·고치기·경고
    Get { suggestion: String },
    /// 버린다(이미 버렸거나 실패한 제안은 지운다)
    Dismiss { suggestion: String },
}

#[derive(Debug, Clone, Args)]
pub(crate) struct SuggestArgs {
    /// 제안 이름(없으면 서버가 `suggestion-<8자>`)
    #[arg(long)]
    pub name: Option<String>,
    #[command(flatten)]
    pub scope: ScopeArgs,
    /// 기간: 지금까지 `7d`·`36h`(기본: 7일, 관측이 늦게 시작했으면 그때부터)
    #[arg(long, value_parser = parse_since)]
    pub since: Option<u64>,
    /// 묶기: `auto`(기본)·`label:<키>`·`folder`·`behavior`·`none`
    #[arg(long)]
    pub group_by: Option<String>,
    /// 나가기 규칙도(+ 끝 out drop)
    #[arg(long)]
    pub egress: bool,
    /// 막힌(막힐 뻔한) 흐름도 규칙으로(확신도 낮음)
    #[arg(long)]
    pub include_denied: bool,
    /// 셈을 기다리지 않는다
    #[arg(long)]
    pub no_wait: bool,
}

/// `7d`·`36h` → 초
fn parse_since(s: &str) -> Result<u64, String> {
    let (n, unit) = s.split_at(s.len().saturating_sub(1));
    let n: u64 = n
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("expected a duration like 7d or 36h, not {s:?}"))?;
    match unit {
        "d" if n <= 90 => Ok(n * 86_400),
        "h" if n <= 90 * 24 => Ok(n * 3_600),
        "d" | "h" => Err("at most 90 days".into()),
        _ => Err(format!("expected a duration like 7d or 36h, not {s:?}")),
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum WatchCmd {
    /// 관측을 만든다(범위는 하나, 기본 7일·최대 30일). 범위는 늘 다시 셈한다(폴더에 새로 든 VM도).
    Create(CreateArgs),
    /// 볼 수 있는 관측
    List,
    /// 관측을 지금부터 `--days`일 뒤까지로(끝난 관측도 다시 켠다)
    Extend {
        watch: String,
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=30))]
        days: u64,
    },
    Delete {
        watch: String,
    },
}

#[derive(Debug, Clone, Args)]
pub(crate) struct CreateArgs {
    /// 관측 이름(없으면 서버가 `watch-<8자>`)
    #[arg(long)]
    pub name: Option<String>,
    #[command(flatten)]
    pub scope: ScopeArgs,
    /// 관측 일수(1~30)
    #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u64).range(1..=30))]
    pub days: u64,
    /// 막힌(그리고 막힐 뻔한) 연결만 기록한다.
    #[arg(long)]
    pub denied_only: bool,
    #[arg(long)]
    pub note: Option<String>,
}

/// 범위(칸 하나)
#[derive(Debug, Clone, Args)]
#[command(group(ArgGroup::new("scope").required(true).args(["vms", "folder", "network", "security_group", "labels"])))]
pub(crate) struct ScopeArgs {
    /// 이 VM들(이름 또는 id, 여럿)
    #[arg(long = "vm")]
    pub vms: Vec<String>,
    /// 이 VM 폴더(경로 `/prod` 또는 id)와 그 하위 폴더
    #[arg(long)]
    pub folder: Option<String>,
    /// `--folder`의 하위 폴더는 빼고
    #[arg(long, requires = "folder", conflicts_with_all = ["vms", "network", "security_group", "labels"])]
    pub no_recursive: bool,
    /// 이 네트워크에 붙은 NIC
    #[arg(long)]
    pub network: Option<String>,
    /// 이 보안 그룹을 건 NIC
    #[arg(long)]
    pub security_group: Option<String>,
    /// 레이블이 모두 맞는 VM(`k=v`, 여럿)
    #[arg(long = "label", value_parser = parse_label)]
    pub labels: Vec<(String, String)>,
}

fn parse_label(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((k, v)) if !k.is_empty() => Ok((k.to_string(), v.to_string())),
        _ => Err(format!("expected key=value, not {s:?}")),
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 이름 또는 id → id(`GET {path}/{key}`)
async fn id_of(client: &Client, path: &str, key: &str) -> anyhow::Result<String> {
    let got = client.get(&format!("{path}/{}", seg(key))).await?;
    Ok(cell(&got["id"]))
}

/// 인자의 범위(이름은 id로)
async fn scope(client: &Client, a: &ScopeArgs) -> anyhow::Result<Value> {
    if !a.vms.is_empty() {
        let mut ids = vec![];
        for vm in &a.vms {
            ids.push(id_of(client, "/vms", vm).await?);
        }
        return Ok(json!({ "vms": ids }));
    }
    if let Some(folder) = &a.folder {
        let Some(id) = crate::access::resolve_folder(client, "vm", folder).await? else {
            bail!("give a VM folder, not the root");
        };
        let mut s = json!({ "folder": id });
        if a.no_recursive {
            s["recursive"] = json!(false);
        }
        return Ok(s);
    }
    if let Some(network) = &a.network {
        return Ok(json!({ "network": id_of(client, "/networks", network).await? }));
    }
    if let Some(group) = &a.security_group {
        return Ok(json!({ "security_group": id_of(client, "/security-groups", group).await? }));
    }
    let labels: Map<String, Value> = a
        .labels
        .iter()
        .map(|(k, v)| (k.clone(), json!(v)))
        .collect();
    Ok(json!({ "labels": labels }))
}

/// `flow watch create`의 본문
fn create_body(a: &CreateArgs, scope: Value, now: u64) -> Value {
    let mut body = json!({ "scope": scope, "until": now + a.days * 86_400 });
    if let Some(name) = &a.name {
        body["name"] = json!(name);
    }
    if a.denied_only {
        body["log"] = json!({ "allowed": false, "denied": true });
    }
    if let Some(note) = &a.note {
        body["note"] = json!(note);
    }
    body
}

/// 범위를 한 칸으로(`folder <id>`, `vms 3`, `labels tier=web` …)
fn scope_cell(s: &Value) -> String {
    if let Some(vms) = s["vms"].as_array() {
        return format!("vms {}", vms.len());
    }
    if s["folder"].is_string() {
        let sub = if s["recursive"] == json!(false) {
            ""
        } else {
            "/…"
        };
        return format!("folder {}{sub}", cell(&s["folder"]));
    }
    for key in ["network", "security_group"] {
        if s[key].is_string() {
            return format!("{} {}", key.replace('_', "-"), cell(&s[key]));
        }
    }
    let labels: Vec<String> = s["labels"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("{k}={}", cell(v)))
        .collect();
    format!("labels {}", labels.join(","))
}

fn log_cell(log: &Value) -> &'static str {
    match (
        log["allowed"] != json!(false),
        log["denied"] != json!(false),
    ) {
        (true, true) => "all",
        (false, _) => "denied",
        (true, false) => "allowed",
    }
}

const HEADERS: &[&str] = &["NAME", "SCOPE", "LOG", "NICS", "UNTIL", "STATE", "NOTE"];

fn row(w: &Value) -> Vec<String> {
    vec![
        cell(&w["name"]),
        scope_cell(&w["spec"]["scope"]),
        log_cell(&w["spec"]["log"]).into(),
        w["status"]["nics"].as_u64().unwrap_or(0).to_string(),
        w["spec"]["until"]
            .as_i64()
            .map_or_else(|| "-".into(), crate::cli::unix_time),
        if w["status"]["expired"] == json!(true) {
            "expired".into()
        } else {
            "watching".into()
        },
        cell(&w["spec"]["note"]),
    ]
}

pub(crate) async fn flow(
    client: &Client,
    cmd: FlowCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let cmd = match cmd {
        FlowCmd::Watch { cmd } => cmd,
        FlowCmd::Suggest(a) => return suggest(client, a, json_out, out).await,
        FlowCmd::Suggestion { cmd } => return suggestion(client, cmd, json_out, out).await,
    };
    match cmd {
        WatchCmd::Create(a) => {
            let scope = scope(client, &a.scope).await?;
            let created = client
                .post("/flow-watches", &create_body(&a, scope, now()))
                .await
                .context("cannot create the flow watch")?;
            if json_out {
                print_json(out, &created)?;
            } else {
                writeln!(
                    out,
                    "flow watch {} created ({} NICs)",
                    cell(&created["name"]),
                    created["status"]["nics"].as_u64().unwrap_or(0)
                )?;
            }
        }
        WatchCmd::List => {
            let list = items(&client.get("/flow-watches").await?);
            if json_out {
                print_json(out, &Value::Array(list))?;
            } else {
                let rows: Vec<_> = list.iter().map(row).collect();
                table(out, HEADERS, &rows)?;
            }
        }
        WatchCmd::Extend { watch, days } => {
            let got = client
                .patch(
                    &format!("/flow-watches/{}", seg(&watch)),
                    &json!({ "until": now() + days * 86_400 }),
                )
                .await?;
            writeln!(
                out,
                "flow watch {watch} until {}",
                got["spec"]["until"]
                    .as_i64()
                    .map_or_else(|| "-".into(), crate::cli::unix_time)
            )?;
        }
        WatchCmd::Delete { watch } => {
            client
                .delete(&format!("/flow-watches/{}", seg(&watch)))
                .await?;
            writeln!(out, "flow watch {watch} deleted")?;
        }
    }
    Ok(())
}

/// `flow suggest`의 본문
fn suggest_body(a: &SuggestArgs, scope: Value, now: u64) -> Value {
    let mut body = json!({ "scope": scope });
    if let Some(name) = &a.name {
        body["name"] = json!(name);
    }
    if let Some(secs) = a.since {
        body["window"] = json!({ "from": now.saturating_sub(secs), "to": now });
    }
    if let Some(g) = &a.group_by {
        body["group_by"] = json!(g);
    }
    if a.egress {
        body["egress"] = json!(true);
    }
    if a.include_denied {
        body["include_denied"] = json!(true);
    }
    body
}

async fn suggest(
    client: &Client,
    a: SuggestArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let scope = scope(client, &a.scope).await?;
    let task = client
        .post("/flow-suggestions", &suggest_body(&a, scope, now()))
        .await
        .context("cannot create the flow suggestion")?;
    let name = cell(&task["labels"]["target-name"]);
    if a.no_wait {
        if json_out {
            print_json(out, &task)?;
        } else {
            writeln!(
                out,
                "flow suggestion {name} computing (task {})",
                cell(&task["id"])
            )?;
        }
        return Ok(());
    }
    client.wait_task(&task).await?;
    let got = client
        .get(&format!(
            "/flow-suggestions/{}",
            cell(&task["spec"]["target"])
        ))
        .await?;
    if json_out {
        Ok(print_json(out, &got)?)
    } else {
        show(out, &got)
    }
}

const SUGGESTION_HEADERS: &[&str] = &[
    "NAME", "STATE", "GROUP BY", "GROUPS", "RULES", "FIXES", "WINDOW",
];

fn suggestion_row(s: &Value) -> Vec<String> {
    let len = |k: &str| s["status"][k].as_array().map_or(0, Vec::len).to_string();
    let w = &s["spec"]["window"];
    let days = w["to"]
        .as_u64()
        .unwrap_or(0)
        .saturating_sub(w["from"].as_u64().unwrap_or(0)) as f64
        / 86_400.0;
    vec![
        cell(&s["name"]),
        cell(&s["status"]["state"]),
        cell(&s["status"]["group_by"]),
        len("groups"),
        len("rules"),
        len("fixes"),
        format!("{days:.1}d"),
    ]
}

/// 규칙 한 줄(`in tcp 443 from @sg-web`)
fn rule_text(r: &Value) -> String {
    let mut t = format!("{} {}", cell(&r["direction"]), cell(&r["action"]));
    if let Some(p) = r["protocol"].as_str() {
        t.push_str(&format!(" {p}"));
    }
    if let Some(p) = r["ports"].as_str() {
        t.push_str(&format!(" {p}"));
    }
    let from = if r["direction"] == "in" { "from" } else { "to" };
    if let Some(g) = r["remote_group"].as_str() {
        t.push_str(&format!(" {from} @{g}"));
    } else if let Some(c) = r["remote"].as_str() {
        t.push_str(&format!(" {from} {c}"));
    }
    t
}

/// 제안 요약: 묶음·규칙(확신도·연결 수)·고치기·경고
fn show(out: &mut (dyn Write + Send), s: &Value) -> anyhow::Result<()> {
    let st = &s["status"];
    writeln!(
        out,
        "suggestion {}: {} (group by {})",
        cell(&s["name"]),
        cell(&st["state"]),
        cell(&st["group_by"])
    )?;
    if let Some(e) = st["error"].as_str() {
        writeln!(out, "error: {e}")?;
    }
    let groups: Vec<Vec<String>> = st["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| {
            let members: Vec<String> = g["members"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| cell(&m["name"]))
                .collect();
            vec![
                cell(&g["security_group"]),
                cell(&g["basis"]),
                members.join(","),
            ]
        })
        .collect();
    if !groups.is_empty() {
        table(out, &["GROUP", "BASIS", "MEMBERS"], &groups)?;
    }
    let rules: Vec<Vec<String>> = st["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            vec![
                cell(&r["group"]),
                rule_text(&r["rule"]),
                cell(&r["confidence"]),
                r["connections"].as_u64().unwrap_or(0).to_string(),
                r["days"].as_u64().unwrap_or(0).to_string(),
            ]
        })
        .collect();
    if !rules.is_empty() {
        table(
            out,
            &["GROUP", "RULE", "CONFIDENCE", "CONNECTIONS", "DAYS"],
            &rules,
        )?;
    }
    let fixes: Vec<Vec<String>> = st["fixes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            let to: Vec<String> = f["replacement"]
                .as_array()
                .into_iter()
                .flatten()
                .map(rule_text)
                .collect();
            vec![
                cell(&f["group"]),
                (f["index"].as_u64().unwrap_or(0) + 1).to_string(),
                cell(&f["kind"]),
                rule_text(&f["rule"]),
                if to.is_empty() {
                    "-".into()
                } else {
                    to.join("; ")
                },
            ]
        })
        .collect();
    if !fixes.is_empty() {
        table(out, &["GROUP", "RULE#", "FIX", "NOW", "BECOMES"], &fixes)?;
    }
    for w in st["warnings"].as_array().into_iter().flatten() {
        writeln!(out, "warning: {}", cell(&w["message"]))?;
    }
    Ok(())
}

async fn suggestion(
    client: &Client,
    cmd: SuggestionCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        SuggestionCmd::List => {
            let list = items(&client.get("/flow-suggestions").await?);
            if json_out {
                print_json(out, &Value::Array(list))?;
            } else {
                let rows: Vec<_> = list.iter().map(suggestion_row).collect();
                table(out, SUGGESTION_HEADERS, &rows)?;
            }
        }
        SuggestionCmd::Get { suggestion } => {
            let got = client
                .get(&format!("/flow-suggestions/{}", seg(&suggestion)))
                .await?;
            if json_out {
                print_json(out, &got)?;
            } else {
                show(out, &got)?;
            }
        }
        SuggestionCmd::Dismiss { suggestion } => {
            client
                .delete(&format!("/flow-suggestions/{}", seg(&suggestion)))
                .await?;
            writeln!(out, "flow suggestion {suggestion} dismissed")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: FlowCmd,
    }

    fn parse(args: &[&str]) -> Result<FlowCmd, clap::Error> {
        T::try_parse_from(std::iter::once("flow").chain(args.iter().copied())).map(|t| t.cmd)
    }

    fn create(args: &[&str]) -> CreateArgs {
        match parse(&[&["watch", "create"][..], args].concat()).unwrap() {
            FlowCmd::Watch {
                cmd: WatchCmd::Create(a),
            } => a,
            _ => unreachable!(),
        }
    }

    /// 범위는 꼭 하나, 일수 1~30, 레이블은 `k=v`
    #[test]
    fn parsing() {
        let a = create(&["--folder", "/prod", "--days", "3", "--denied-only"]);
        assert_eq!(a.scope.folder.as_deref(), Some("/prod"));
        assert!(a.denied_only && a.days == 3);
        let a = create(&["--vm", "web-1", "--vm", "web-2"]);
        assert_eq!(a.scope.vms, vec!["web-1", "web-2"]);
        assert_eq!(a.days, 7);
        let a = create(&["--label", "tier=web", "--label", "env=prod"]);
        assert_eq!(a.scope.labels.len(), 2);
        for bad in [
            &["watch", "create"][..],
            &["watch", "create", "--vm", "a", "--folder", "/x"],
            &["watch", "create", "--vm", "a", "--days", "31"],
            &["watch", "create", "--label", "novalue"],
            &["watch", "create", "--network", "lan", "--no-recursive"],
            &["watch", "extend", "w", "--days", "0"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse(&["watch", "list"]).is_ok());
        assert!(parse(&["watch", "delete", "w"]).is_ok());
        assert!(parse(&["watch", "extend", "w", "--days", "30"]).is_ok());
    }

    /// 본문: 끝 시각 = 지금 + 일수, 막힘만이면 `log`, 이름·메모는 줄 때만
    #[test]
    fn body_and_rows() {
        let a = create(&["--folder", "/prod", "--denied-only", "--name", "w1"]);
        assert_eq!(
            create_body(&a, json!({ "folder": "f-id" }), 100),
            json!({ "scope": { "folder": "f-id" }, "until": 100 + 7 * 86_400, "name": "w1",
                    "log": { "allowed": false, "denied": true } })
        );
        let a = create(&["--network", "lan", "--note", "why"]);
        assert_eq!(
            create_body(&a, json!({ "network": "n" }), 0),
            json!({ "scope": { "network": "n" }, "until": 7 * 86_400, "note": "why" })
        );
        let w = json!({
            "name": "w1",
            "spec": { "scope": { "labels": { "tier": "web" } }, "until": 0, "log": { "allowed": true, "denied": true } },
            "status": { "nics": 3, "expired": true },
        });
        assert_eq!(
            row(&w),
            vec![
                "w1",
                "labels tier=web",
                "all",
                "3",
                "1970-01-01 00:00 UTC",
                "expired",
                "-"
            ]
        );
        assert_eq!(scope_cell(&json!({ "vms": ["a", "b"] })), "vms 2");
        assert_eq!(scope_cell(&json!({ "folder": "f" })), "folder f/…");
        assert_eq!(
            scope_cell(&json!({ "folder": "f", "recursive": false })),
            "folder f"
        );
        assert_eq!(
            scope_cell(&json!({ "security_group": "g" })),
            "security-group g"
        );
        assert_eq!(
            log_cell(&json!({ "allowed": false, "denied": true })),
            "denied"
        );
    }

    fn suggest_args(args: &[&str]) -> SuggestArgs {
        match parse(&[&["suggest"][..], args].concat()).unwrap() {
            FlowCmd::Suggest(a) => a,
            _ => unreachable!(),
        }
    }

    /// `flow suggest`: 범위 하나, `--since 7d|36h`(90일까지), 본문은 준 것만. `flow suggestion list|get|dismiss`
    #[test]
    fn suggest_parsing_and_body() {
        let a = suggest_args(&[
            "--folder",
            "/prod",
            "--since",
            "3d",
            "--group-by",
            "label:tier",
            "--egress",
        ]);
        assert_eq!(a.since, Some(3 * 86_400));
        assert_eq!(
            suggest_body(&a, json!({ "folder": "f" }), 1_000_000),
            json!({ "scope": { "folder": "f" }, "window": { "from": 1_000_000 - 3 * 86_400, "to": 1_000_000 },
                    "group_by": "label:tier", "egress": true })
        );
        let a = suggest_args(&[
            "--vm",
            "a",
            "--name",
            "s1",
            "--include-denied",
            "--since",
            "36h",
        ]);
        assert_eq!(a.since, Some(36 * 3_600));
        assert_eq!(
            suggest_body(
                &SuggestArgs { since: None, ..a },
                json!({ "vms": ["x"] }),
                0
            ),
            json!({ "scope": { "vms": ["x"] }, "name": "s1", "include_denied": true })
        );
        for bad in [
            &["suggest"][..],
            &["suggest", "--vm", "a", "--folder", "/x"],
            &["suggest", "--vm", "a", "--since", "91d"],
            &["suggest", "--vm", "a", "--since", "0d"],
            &["suggest", "--vm", "a", "--since", "7w"],
            &["suggestion", "get"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        for ok in [
            &["suggestion", "list"][..],
            &["suggestion", "get", "s1"],
            &["suggestion", "dismiss", "s1"],
        ] {
            assert!(parse(ok).is_ok(), "{ok:?}");
        }
    }

    /// 표 한 줄·규칙 글
    #[test]
    fn suggestion_rows() {
        let s = json!({
            "name": "s1", "spec": { "window": { "from": 0, "to": 7 * 86_400 } },
            "status": { "state": "ready", "group_by": "auto", "groups": [{}, {}], "rules": [{}], "fixes": [] },
        });
        assert_eq!(
            suggestion_row(&s),
            vec!["s1", "ready", "auto", "2", "1", "0", "7.0d"]
        );
        assert_eq!(
            rule_text(
                &json!({ "direction": "in", "action": "allow", "protocol": "tcp", "ports": "443", "remote_group": "sg-web" })
            ),
            "in allow tcp 443 from @sg-web"
        );
        assert_eq!(
            rule_text(&json!({ "direction": "out", "action": "drop" })),
            "out drop"
        );
    }
}
