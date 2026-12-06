//! `orbivisorctl flow …`(계획 89): 흐름 관측 범위 `flow watch create|list|extend|delete`(89-2). 범위는 하나 —
//! `--vm`(여럿)·`--folder`·`--network`·`--security-group`·`--label k=v`(여럿, 모두 맞는 VM). 이름은 CLI가 id로 바꿔 보낸다.
//! 기록 읽기 `flow list`(시간 칸, `GET /flows`)·`flow top`("지금" 분 칸, `GET /flows/live`)(89-5).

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
    /// 기록한 흐름(시간 칸 — UTC 정시 단위로 합침). 수가 큰 것부터
    List(ListArgs),
    /// "지금" 흐름: 최근 `--minutes`분(기본 10)의 분 칸, 기본 상대마다
    Top(TopArgs),
}

/// 읽을 범위(하나까지 — 없으면 볼 수 있는 모든 VM)와 거르기
#[derive(Debug, Clone, Args)]
#[command(group(ArgGroup::new("read_scope").args(["vm", "folder", "network", "security_group"])))]
pub(crate) struct ReadArgs {
    /// 이 VM(이름 또는 id)
    #[arg(long)]
    pub vm: Option<String>,
    /// 이 VM 폴더(경로 `/prod` 또는 id)와 그 하위 폴더
    #[arg(long)]
    pub folder: Option<String>,
    /// 이 네트워크에 붙은 NIC
    #[arg(long)]
    pub network: Option<String>,
    /// 이 보안 그룹을 건 NIC
    #[arg(long)]
    pub security_group: Option<String>,
    /// 묶기
    #[arg(long, value_parser = ["flow", "peer", "port", "vm-pair", "rule"])]
    pub group_by: Option<String>,
    #[arg(long, value_parser = ["in", "out"])]
    pub dir: Option<String>,
    /// 판정(쉼표로 여럿: allow,deny,would_deny,observe)
    #[arg(long)]
    pub verdict: Option<String>,
    /// tcp·udp·icmp·icmpv6 또는 번호
    #[arg(long)]
    pub proto: Option<String>,
    #[arg(long)]
    pub port: Option<u16>,
    /// 줄 수(1~10000, 기본 1000)
    #[arg(long)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct ListArgs {
    #[command(flatten)]
    pub read: ReadArgs,
    /// 이 시각부터: `24h`·`7d`(지금에서 뺌), 유닉스 밀리초나 RFC 3339(기본 24시간 전)
    #[arg(long)]
    pub since: Option<String>,
    /// 이 시각까지(같은 형식, 기본 지금)
    #[arg(long)]
    pub until: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct TopArgs {
    #[command(flatten)]
    pub read: ReadArgs,
    /// 최근 분 수(1~60)
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..=60))]
    pub minutes: u32,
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

/// 흐름 질의(이름은 id로 — 폴더는 경로도)
async fn read_query(client: &Client, a: &ReadArgs) -> anyhow::Result<Vec<(&'static str, String)>> {
    let mut q = vec![];
    if let Some(vm) = &a.vm {
        q.push(("vm", vm.clone()));
    }
    if let Some(folder) = &a.folder {
        let Some(id) = crate::access::resolve_folder(client, "vm", folder).await? else {
            bail!("give a VM folder, not the root");
        };
        q.push(("folder", id));
    }
    if let Some(n) = &a.network {
        q.push(("network", n.clone()));
    }
    if let Some(g) = &a.security_group {
        q.push(("security_group", g.clone()));
    }
    q.extend(filter_query(a));
    Ok(q)
}

/// 범위 밖 거르기·묶기 질의
fn filter_query(a: &ReadArgs) -> Vec<(&'static str, String)> {
    [
        ("group_by", a.group_by.as_ref().map(|g| g.replace('-', "_"))),
        ("dir", a.dir.clone()),
        ("verdict", a.verdict.clone()),
        ("proto", a.proto.clone()),
        ("port", a.port.map(|p| p.to_string())),
        ("limit", a.limit.map(|n| n.to_string())),
    ]
    .into_iter()
    .filter_map(|(k, v)| v.map(|v| (k, v)))
    .collect()
}

const FLOW_HEADERS: &[&str] = &[
    "VM", "NIC", "DIR", "PEER", "PROTO", "PORT", "VERDICT", "RULE", "COUNT", "LAST",
];

fn proto_cell(v: &Value) -> String {
    match v.as_u64() {
        Some(6) => "tcp".into(),
        Some(17) => "udp".into(),
        Some(1) => "icmp".into(),
        Some(58) => "icmpv6".into(),
        Some(n) => n.to_string(),
        None => "-".into(),
    }
}

/// 상대: 주소 + 풀기(`vm <id>`·`vm_hidden`·`external` …)
fn peer_cell(r: &Value) -> String {
    let addr = cell(&r["peer"]);
    let kind = &r["peer_ref"]["kind"];
    if kind.is_null() {
        return addr;
    }
    match r["peer_ref"]["id"].as_str() {
        Some(id) => format!("{addr} ({} {id})", cell(kind)),
        None => format!("{addr} ({})", cell(kind)),
    }
}

/// 규칙: `group <12자>#<1부터>`·`default_in` …
fn rule_cell(rule: &Value) -> String {
    match rule {
        Value::Object(m) if m.contains_key("group") => format!(
            "{}#{}",
            cell(&m["group"]),
            m["index"].as_u64().map_or(0, |i| i + 1)
        ),
        v => cell(v),
    }
}

fn flow_row(r: &Value) -> Vec<String> {
    let mut port = cell(&r["port"]);
    if r["sampled"] == json!(true) {
        port.push('*');
    }
    vec![
        cell(&r["vm"]),
        cell(&r["nic"]),
        cell(&r["dir"]),
        peer_cell(r),
        proto_cell(&r["proto"]),
        port,
        cell(&r["verdict"]),
        rule_cell(&r["rule"]),
        r["count"].as_u64().unwrap_or(0).to_string(),
        r["last_ms"]
            .as_i64()
            .map_or_else(|| "-".into(), crate::metrics::ms_time),
    ]
}

/// 흐름 답을 표로, 빠진 노드·잘림·지운 기간은 stderr에
fn print_flows(resp: &Value, json_out: bool, out: &mut (dyn Write + Send)) -> anyhow::Result<()> {
    if json_out {
        return Ok(print_json(out, resp)?);
    }
    let rows: Vec<Vec<String>> = resp["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(flow_row)
        .collect();
    table(out, FLOW_HEADERS, &rows)?;
    if let Some(nodes) = resp["incomplete_nodes"].as_array()
        && !nodes.is_empty()
    {
        let names: Vec<String> = nodes.iter().map(cell).collect();
        eprintln!(
            "warning: no answer from {} — their flows are missing",
            names.join(", ")
        );
    }
    if resp["truncated"] == json!(true) {
        eprintln!("warning: only the largest rows are shown (--limit)");
    }
    if let Some(ms) = resp["truncated_before_ms"].as_i64() {
        eprintln!(
            "warning: a node dropped flows before {} to stay within its file cap",
            crate::metrics::ms_time(ms)
        );
    }
    Ok(())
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
        FlowCmd::List(a) => {
            let mut q = read_query(client, &a.read).await?;
            let now = crate::metrics::now_ms();
            for (k, v) in [("from", &a.since), ("to", &a.until)] {
                if let Some(v) = v {
                    q.push((k, crate::metrics::time_ms(v, now)?.to_string()));
                }
            }
            let resp = client
                .send(client.request(reqwest::Method::GET, "/flows").query(&q))
                .await?;
            return print_flows(&resp, json_out, out);
        }
        FlowCmd::Top(mut a) => {
            a.read.group_by.get_or_insert_with(|| "peer".into());
            let mut q = read_query(client, &a.read).await?;
            q.push(("minutes", a.minutes.to_string()));
            let resp = client
                .send(
                    client
                        .request(reqwest::Method::GET, "/flows/live")
                        .query(&q),
                )
                .await?;
            return print_flows(&resp, json_out, out);
        }
    };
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
        let FlowCmd::List(a) = parse(&[
            "list",
            "--vm",
            "web",
            "--since",
            "7d",
            "--group-by",
            "vm-pair",
        ])
        .unwrap() else {
            unreachable!()
        };
        assert_eq!(
            (a.read.vm.as_deref(), a.since.as_deref()),
            (Some("web"), Some("7d"))
        );
        assert_eq!(
            filter_query(&a.read),
            vec![("group_by", "vm_pair".to_string())]
        );
        let FlowCmd::Top(a) = parse(&[
            "top",
            "--folder",
            "/prod",
            "--verdict",
            "deny",
            "--port",
            "22",
        ])
        .unwrap() else {
            unreachable!()
        };
        assert_eq!(a.minutes, 10);
        assert_eq!(
            filter_query(&a.read),
            vec![("verdict", "deny".to_string()), ("port", "22".to_string())]
        );
        for bad in [
            &["list", "--vm", "a", "--folder", "/x"][..],
            &["list", "--group-by", "nope"],
            &["top", "--minutes", "61"],
            &["top", "--since", "1h"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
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
        let r = json!({ "vm": "v", "nic": 1, "dir": "in", "peer": "10.0.0.5/32",
                        "peer_ref": { "kind": "vm_hidden" }, "proto": 6, "port": 22, "verdict": "deny",
                        "rule": { "group": "0c1d2e3f4a5b", "index": 0 }, "count": 3, "first_ms": 0,
                        "last_ms": 0, "sampled": true });
        assert_eq!(
            flow_row(&r),
            vec![
                "v",
                "1",
                "in",
                "10.0.0.5/32 (vm_hidden)",
                "tcp",
                "22*",
                "deny",
                "0c1d2e3f4a5b#1",
                "3",
                "1970-01-01T00:00:00Z"
            ]
        );
        assert_eq!(rule_cell(&json!("default_in")), "default_in");
        assert_eq!(proto_cell(&json!(132)), "132");
    }
}
