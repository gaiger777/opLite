//! `orbivisorctl flow …`(계획 89): 흐름 관측 범위 `flow watch create|list|extend|delete`(89-2). 범위는 하나 —
//! `--vm`(여럿)·`--folder`·`--network`·`--security-group`·`--label k=v`(여럿, 모두 맞는 VM). 이름은 CLI가 id로 바꿔 보낸다.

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
#[command(group(ArgGroup::new("scope").required(true).args(["vms", "folder", "network", "security_group", "labels"])))]
pub(crate) struct CreateArgs {
    /// 관측 이름(없으면 서버가 `watch-<8자>`)
    #[arg(long)]
    pub name: Option<String>,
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
    /// 관측 일수(1~30)
    #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u64).range(1..=30))]
    pub days: u64,
    /// 막힌(그리고 막힐 뻔한) 연결만 기록한다.
    #[arg(long)]
    pub denied_only: bool,
    #[arg(long)]
    pub note: Option<String>,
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
async fn scope(client: &Client, a: &CreateArgs) -> anyhow::Result<Value> {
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
    let FlowCmd::Watch { cmd } = cmd;
    match cmd {
        WatchCmd::Create(a) => {
            let scope = scope(client, &a).await?;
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
        assert_eq!(a.folder.as_deref(), Some("/prod"));
        assert!(a.denied_only && a.days == 3);
        let a = create(&["--vm", "web-1", "--vm", "web-2"]);
        assert_eq!(a.vms, vec!["web-1", "web-2"]);
        assert_eq!(a.days, 7);
        let a = create(&["--label", "tier=web", "--label", "env=prod"]);
        assert_eq!(a.labels.len(), 2);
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
}
