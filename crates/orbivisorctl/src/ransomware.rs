//! 랜섬웨어 대응(계획 203): `ransomware policy create|list|get|set|delete`, `ransomware watch`,
//! `ransomware list|get|contain|release|close`.

use std::io::Write;

use anyhow::bail;
use clap::{ArgGroup, Args, Subcommand, ValueEnum};
use reqwest::Method;
use reqwest::header::IF_MATCH;
use serde_json::{Value, json};

use crate::cli::{VmsArgs, print_list, unix_time, vms_value};
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum ContainAt {
    /// 디스크 쓰기가 암호화처럼 보일 때부터
    Suspected,
    /// 미끼 파일이 변경되었거나, 의심되는 쓰기 도중에 게스트 에이전트가 중지되었을 때만
    Attack,
}

/// 정책의 값. `set`은 지정한 것만 바꾼다.
#[derive(Args)]
#[command(group(ArgGroup::new("selector").args(["all", "vms", "labels"])))]
pub(crate) struct PolicyOpts {
    #[command(flatten)]
    vms: VmsArgs,
    /// 의심되면 보호 스냅샷을 만든다(기본 true).
    #[arg(long, value_name = "true|false")]
    snapshot: Option<bool>,
    /// 게스트의 사용자 폴더에 미끼 파일을 두고 변경을 감시한다. Orbivisor 게스트 에이전트가 필요하다(기본 false).
    #[arg(long, value_name = "true|false")]
    decoys: Option<bool>,
    /// 네트워크를 격리한다: 모든 NIC의 링크를 내린다(기본 false).
    #[arg(long, value_name = "true|false")]
    isolate: Option<bool>,
    /// 디스크 쓰기를 초당 1 MiB로 제한한다(기본 false).
    #[arg(long, value_name = "true|false")]
    limit_writes: Option<bool>,
    /// 격리와 쓰기 제한을 시작할 단계(기본 attack)
    #[arg(long, value_enum)]
    contain_at: Option<ContainAt>,
    /// 폴더마다 한 시간에 자동으로 격리하거나 제한할 최대 VM 수(1~100, 기본 3). 넘으면 확인을 기다린다.
    #[arg(long, value_name = "N")]
    max_contained: Option<u32>,
    /// 정책을 활성화하거나 비활성화한다.
    #[arg(long, value_name = "true|false")]
    enabled: Option<bool>,
}

impl PolicyOpts {
    /// 지정한 값을 `spec`에 덮어쓴다.
    fn apply(&self, spec: &mut Value) {
        if let Some(vms) = vms_value(&self.vms) {
            spec["vms"] = vms;
        }
        let at = self.contain_at.map(|at| match at {
            ContainAt::Suspected => json!("suspected"),
            ContainAt::Attack => json!("attack"),
        });
        let values = [
            ("snapshot", self.snapshot.map(|v| json!(v))),
            ("canary", self.decoys.map(|v| json!(v))),
            ("isolate", self.isolate.map(|v| json!(v))),
            ("limit_writes", self.limit_writes.map(|v| json!(v))),
            ("contain_at", at),
            ("max_contained", self.max_contained.map(|v| json!(v))),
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
    /// 정책을 생성한다. `--all`·`--vm`·`--label` 중 하나가 필요하다.
    Create {
        name: String,
        #[command(flatten)]
        opts: PolicyOpts,
    },
    /// `NAME ENABLED VMS SNAPSHOT DECOYS CONTAIN AT MAX`
    List,
    Get {
        policy: String,
    },
    /// 지정한 값만 변경한다. 이미 격리한 VM은 그대로이다.
    Set {
        policy: String,
        #[command(flatten)]
        opts: PolicyOpts,
    },
    /// 정책을 삭제한다. 이미 발생한 인시던트와 격리한 VM은 그대로이다.
    Delete {
        policy: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum RansomwareCmd {
    /// 어떤 VM을 감시하고, 의심되면 무엇을 할지 정한다.
    Policy {
        #[command(subcommand)]
        cmd: PolicyCmd,
    },
    /// VM마다 감시 상태와, 감시하지 않는 이유
    Watch,
    /// 인시던트 목록. 종료하지 않은 것만 표시한다.
    List {
        /// 종료한 인시던트도 표시한다.
        #[arg(long)]
        closed: bool,
    },
    /// 인시던트 하나의 신호, 대응 결과, 기록
    Get { incident: String },
    /// 인시던트의 VM을 격리하거나 쓰기를 제한한다. 확인을 기다리는 인시던트도 이 명령으로 승인한다.
    #[command(group(ArgGroup::new("how").args(["isolate", "limit_writes"]).required(true).multiple(true)))]
    Contain {
        incident: String,
        /// 모든 NIC의 링크를 내린다.
        #[arg(long)]
        isolate: bool,
        /// 디스크 쓰기를 초당 1 MiB로 제한한다.
        #[arg(long)]
        limit_writes: bool,
    },
    /// VM의 격리와 쓰기 제한을 해제한다. 인시던트는 종료되지 않는다.
    Release { incident: String },
    /// 인시던트를 종료한다. 격리가 해제되고 복구 지점이 다시 보존 규칙을 따른다.
    Close {
        incident: String,
        /// 오탐이다. 이 VM의 같은 양의 쓰기를 30일 동안 의심하지 않고, 보호 스냅샷을 하루 뒤에 삭제한다.
        #[arg(long)]
        false_alarm: bool,
        #[arg(long, default_value = "")]
        note: String,
    },
}

pub(crate) async fn ransomware(
    client: &Client,
    cmd: RansomwareCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |i: &str| format!("/ransomware-incidents/{}", seg(i));
    match cmd {
        RansomwareCmd::Policy { cmd } => return policy(client, cmd, json_out, out).await,
        RansomwareCmd::Watch => {
            let list = client.get("/ransomware-watch").await?;
            if json_out {
                return Ok(print_json(out, &list)?);
            }
            let rows: Vec<_> = (list.as_array().into_iter().flatten())
                .map(watch_row)
                .collect();
            table(out, WATCH_HEADERS, &rows)?;
        }
        RansomwareCmd::List { closed } => {
            let mut list = client.get("/ransomware-incidents").await?;
            if let Some(items) = list["items"].as_array_mut() {
                items.retain(|i| closed || i["status"]["closed"].is_null());
            }
            print_list(out, json_out, &list, INCIDENT_HEADERS, incident_row)?;
        }
        RansomwareCmd::Get { incident } => {
            let incident = client.get(&path(&incident)).await?;
            match json_out {
                true => print_json(out, &incident)?,
                false => print_incident(out, &incident)?,
            }
        }
        RansomwareCmd::Contain {
            incident,
            isolate,
            limit_writes,
        } => {
            let body = json!({ "isolate": isolate, "limit_writes": limit_writes });
            let act = format!("{}/actions/contain", path(&incident));
            let made = client.post(&act, &body).await?;
            writeln!(
                out,
                "VM {} is being contained",
                cell(&made["spec"]["vm_name"])
            )?;
        }
        RansomwareCmd::Release { incident } => {
            let act = format!("{}/actions/release", path(&incident));
            let made = client.post(&act, &Value::Null).await?;
            writeln!(out, "VM {} is released", cell(&made["spec"]["vm_name"]))?;
        }
        RansomwareCmd::Close {
            incident,
            false_alarm,
            note,
        } => {
            let body = json!({ "false_alarm": false_alarm, "note": note });
            let act = format!("{}/actions/close", path(&incident));
            let made = client.post(&act, &body).await?;
            writeln!(out, "ransomware incident {} closed", cell(&made["name"]))?;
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
    let path = |p: &str| format!("/ransomware-policies/{}", seg(p));
    match cmd {
        PolicyCmd::Create { name, opts } => {
            if vms_value(&opts.vms).is_none() {
                bail!("give --all, --vm or --label");
            }
            let mut spec = json!({});
            opts.apply(&mut spec);
            let body = json!({ "name": name, "spec": spec });
            let made = client.post("/ransomware-policies", &body).await?;
            writeln!(out, "ransomware policy {} created", cell(&made["name"]))?;
        }
        PolicyCmd::List => {
            let list = client.get("/ransomware-policies").await?;
            print_list(out, json_out, &list, POLICY_HEADERS, policy_row)?;
        }
        PolicyCmd::Get { policy } => print_json(out, &client.get(&path(&policy)).await?)?,
        PolicyCmd::Set { policy, opts } => {
            let current = client.get(&path(&policy)).await?;
            let mut spec = current["spec"].clone();
            opts.apply(&mut spec);
            if spec == current["spec"] {
                bail!("nothing to change");
            }
            let body = json!({ "labels": current["labels"], "spec": spec });
            let request = client
                .request(Method::PUT, &path(&policy))
                .header(IF_MATCH, cell(&current["revision"]))
                .json(&body);
            client.send(request).await?;
            writeln!(out, "ransomware policy {policy} updated")?;
        }
        PolicyCmd::Delete { policy } => {
            client.delete(&path(&policy)).await?;
            writeln!(out, "ransomware policy {policy} deleted")?;
        }
    }
    Ok(())
}

const POLICY_HEADERS: &[&str] = &[
    "NAME", "ENABLED", "VMS", "SNAPSHOT", "DECOYS", "CONTAIN", "AT", "MAX",
];

fn policy_row(p: &Value) -> Vec<String> {
    let spec = &p["spec"];
    let vms = match &spec["vms"] {
        v if v["all"] == true => "all".to_string(),
        v if v["names"].is_array() => {
            let names = v["names"].as_array().into_iter().flatten().map(cell);
            names.collect::<Vec<_>>().join(",")
        }
        v => {
            let labels = v["labels"].as_object().into_iter().flatten();
            let labels = labels.map(|(k, v)| format!("{k}={}", cell(v)));
            labels.collect::<Vec<_>>().join(",")
        }
    };
    let yes = |key: &str| if spec[key] == true { "yes" } else { "no" };
    vec![
        cell(&p["name"]),
        yes("enabled").into(),
        vms,
        yes("snapshot").into(),
        yes("canary").into(),
        actions(spec),
        cell(&spec["contain_at"]),
        cell(&spec["max_contained"]),
    ]
}

/// `isolate`·`limit_writes`가 하는 일
fn actions(spec: &Value) -> String {
    match (spec["isolate"] == true, spec["limit_writes"] == true) {
        (true, true) => "isolate+limit-writes",
        (true, false) => "isolate",
        (false, true) => "limit-writes",
        (false, false) => "-",
    }
    .into()
}

const WATCH_HEADERS: &[&str] = &["VM", "POLICY", "WRITES", "DECOYS"];

fn watch_row(v: &Value) -> Vec<String> {
    let writes = match (v["gap"].as_str(), v["writes"]["state"].as_str()) {
        (Some("no-policy"), _) => "no policy covers this VM".into(),
        (Some("container"), _) => "containers are not watched".into(),
        (Some("fault-tolerant"), _) => "not possible while fault tolerance is on".into(),
        (Some("not-running"), _) => "not running".into(),
        (Some("starting"), _) => "starting".into(),
        (Some("node-unreachable"), _) => "the node does not answer".into(),
        (_, Some("learning")) => {
            let minutes = cell(&v["writes"]["minutes"]);
            format!("learning ({minutes}/60 minutes)")
        }
        (_, Some("not-assessed")) => {
            let share = cell(&v["writes"]["incompressible"]);
            format!("not possible: {share}% of its usual data does not compress")
        }
        (_, Some("watching")) => "watching".into(),
        (gap, _) => gap.unwrap_or("-").into(),
    };
    let decoys = match v["decoys"]["state"].as_str() {
        Some("placed") => format!("{} files", cell(&v["decoys"]["files"])),
        Some("unavailable") => format!("not placed: {}", cell(&v["decoys"]["reason"])),
        _ => "-".into(),
    };
    vec![cell(&v["name"]), cell(&v["policy"]), writes, decoys]
}

const INCIDENT_HEADERS: &[&str] = &["NAME", "VM", "LEVEL", "OPENED", "CONTAINED", "REASON"];

fn incident_row(i: &Value) -> Vec<String> {
    vec![
        cell(&i["name"]),
        cell(&i["spec"]["vm_name"]),
        cell(&i["status"]["level"]),
        time(&i["spec"]["opened_at"]),
        containment(&i["status"]),
        cell(&i["status"]["reason"]),
    ]
}

fn containment(status: &Value) -> String {
    let c = &status["containment"];
    if !status["closed"].is_null() {
        return "closed".into();
    }
    match c["state"].as_str() {
        Some("held") => "WAITING for confirmation".into(),
        Some("released") => "released".into(),
        Some("on") if !c["error"].is_null() => format!("FAILED: {}", cell(&c["error"])),
        Some("on") if c["applied_at"].is_null() => format!("{} (applying)", actions(c)),
        Some("on") => actions(c),
        _ => "-".into(),
    }
}

fn time(secs: &Value) -> String {
    secs.as_i64().map_or("-".into(), unix_time)
}

fn print_incident(out: &mut (dyn Write + Send), i: &Value) -> anyhow::Result<()> {
    let (spec, status) = (&i["spec"], &i["status"]);
    writeln!(out, "incident:  {}", cell(&i["name"]))?;
    writeln!(out, "vm:        {}", cell(&spec["vm_name"]))?;
    writeln!(out, "policy:    {}", cell(&spec["policy_name"]))?;
    writeln!(out, "level:     {}", cell(&status["level"]))?;
    writeln!(out, "reason:    {}", cell(&status["reason"]))?;
    writeln!(out, "since:     {}", time(&spec["since"]))?;
    writeln!(out, "contained: {}", containment(status))?;
    for (name, key) in [("backup:   ", "lock"), ("snapshot: ", "snapshot")] {
        if let Some(taken) = status[key].as_object() {
            let result = cell(&taken["result"]);
            writeln!(out, "{name} {result}: {}", cell(&taken["detail"]))?;
        }
    }
    writeln!(out)?;
    for e in status["events"].as_array().into_iter().flatten() {
        let by = e["by"]
            .as_str()
            .map_or(String::new(), |by| format!(" by {by}"));
        let kind = cell(&e["kind"]);
        let detail = cell(&e["detail"]);
        writeln!(out, "{}  {kind}{by}  {detail}", time(&e["at"]))?;
    }
    if status["closed"].is_null() {
        writeln!(
            out,
            "\nRestore points from before the attack: orbivisorctl backup recovery-points {}",
            cell(&spec["vm_name"])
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
        cmd: RansomwareCmd,
    }

    fn parse(args: &str) -> Result<RansomwareCmd, clap::Error> {
        let words = format!("x {args}");
        Cli::try_parse_from(words.split_whitespace()).map(|c| c.cmd)
    }

    #[test]
    fn set_changes_only_the_given_values() {
        let mut spec = json!({ "vms": { "all": true }, "snapshot": true, "max_contained": 3 });
        let cmd = parse("policy set all --isolate true --decoys true --contain-at suspected");
        let Ok(RansomwareCmd::Policy {
            cmd: PolicyCmd::Set { opts, .. },
        }) = cmd
        else {
            panic!("not a policy change");
        };
        opts.apply(&mut spec);
        assert_eq!(
            spec,
            json!({
                "vms": { "all": true }, "snapshot": true, "max_contained": 3,
                "isolate": true, "canary": true, "contain_at": "suspected",
            })
        );
        assert!(parse("contain web-1").is_err(), "say how to contain");
        assert!(parse("contain web-1 --isolate --limit-writes").is_ok());
    }

    #[test]
    fn rows_say_why_a_vm_is_not_watched_and_what_waits() {
        let row = |v: Value| watch_row(&v)[2..].join(" | ");
        assert_eq!(
            row(json!({ "name": "web", "policy": "all",
                "writes": { "state": "learning", "minutes": 12 },
                "decoys": { "state": "unavailable", "reason": "no agent" } })),
            "learning (12/60 minutes) | not placed: no agent"
        );
        assert_eq!(
            row(json!({ "name": "db", "gap": "no-policy" })),
            "no policy covers this VM | -"
        );
        let status = |c: Value| containment(&json!({ "containment": c }));
        assert_eq!(
            status(json!({ "state": "held", "isolate": true })),
            "WAITING for confirmation"
        );
        assert_eq!(
            status(json!({ "state": "on", "isolate": true, "limit_writes": true })),
            "isolate+limit-writes (applying)"
        );
    }
}
