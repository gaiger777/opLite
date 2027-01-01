//! `orbivisorctl flow …`(계획 89): 흐름 관측 범위 `flow watch create|list|extend|delete`(89-2), 보안 그룹 제안
//! `flow suggest`·`flow suggestion list|get|dismiss`(89-6)·`simulate|apply|enforce|manifest`(89-7). 범위는 하나 —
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
    /// 흐름 관측 범위(어느 VM NIC의 신규 연결을 언제까지 기록할지)
    Watch {
        #[command(subcommand)]
        cmd: WatchCmd,
    },
    /// 기록한 흐름(시간 단위 — UTC 정시 기준으로 집계). 수가 큰 순
    List(ListArgs),
    /// "지금" 흐름: 최근 `--minutes`분(기본 10)의 분 단위 집계, 기본은 상대별
    Top(TopArgs),
    /// 기록된 흐름에서 보안 그룹을 제안한다(계산이 완료될 때까지 대기한 뒤 요약을 표시한다)
    Suggest(SuggestArgs),
    /// 보안 그룹 제안 조회·폐기
    Suggestion {
        #[command(subcommand)]
        cmd: SuggestionCmd,
    },
}

/// 읽을 범위(하나까지 — 없으면 볼 수 있는 모든 VM)와 필터
#[derive(Debug, Clone, Args)]
#[command(group(ArgGroup::new("read_scope").args(["vm", "folder", "network", "security_group"])))]
pub(crate) struct ReadArgs {
    /// 이 VM(이름 또는 id)
    #[arg(long)]
    pub vm: Option<String>,
    /// 이 VM 폴더(경로 `/prod` 또는 id)와 그 하위 폴더
    #[arg(long)]
    pub folder: Option<String>,
    /// 이 네트워크에 연결된 NIC
    #[arg(long)]
    pub network: Option<String>,
    /// 이 보안 그룹을 적용한 NIC
    #[arg(long)]
    pub security_group: Option<String>,
    /// 그룹 기준
    #[arg(long, value_parser = ["flow", "peer", "port", "vm-pair", "rule"])]
    pub group_by: Option<String>,
    #[arg(long, value_parser = ["in", "out"])]
    pub dir: Option<String>,
    /// 판정(쉼표로 여러 개: allow,deny,would_deny,observe)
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
    /// 이 시각부터: `24h`·`7d`(현재 시각 기준 이전), 유닉스 밀리초나 RFC 3339(기본 24시간 전)
    #[arg(long)]
    pub since: Option<String>,
    /// 이 시각까지(같은 형식, 기본 현재 시각)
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
pub(crate) enum SuggestionCmd {
    /// 볼 수 있는 제안
    List,
    /// 제안 하나: 그룹·규칙(신뢰도)·수정·경고
    Get { suggestion: String },
    /// 폐기한다(이미 폐기했거나 실패한 제안은 삭제한다)
    Dismiss { suggestion: String },
    /// 기록된 흐름으로 시뮬레이션한다: 새 그룹을 집행하면 차단될 흐름·허용될 흐름(그룹별)
    Simulate {
        suggestion: String,
        #[command(flatten)]
        pick: PickArgs,
        /// 다른 기간: 현재까지 `7d`·`36h`(기본: 제안의 기간)
        #[arg(long, value_parser = parse_since)]
        since: Option<u64>,
    },
    /// 적용한다(기본 기록 전용 — 차단할 연결을 기록하고 통과, 나중에 `enforce`로 전환). 완료될 때까지 대기한다.
    Apply {
        suggestion: String,
        #[command(flatten)]
        pick: PickArgs,
        /// 새 그룹을 즉시 집행으로 적용
        #[arg(long)]
        enforce: bool,
        /// 적용한 VM의 차단을 모니터링할 일수(0이면 모니터링하지 않음)
        #[arg(long, default_value_t = 14, value_parser = clap::value_parser!(u16).range(0..=30))]
        monitor_days: u16,
        /// 기다리지 않고 Task만 표시한다
        #[arg(long)]
        no_wait: bool,
    },
    /// 기록 전용으로 적용한 그룹을 집행으로 전환한다
    Enforce { suggestion: String },
    /// 선언형 SecurityGroup 문서(YAML)와 NIC에 적용할 그룹(주석). 적용한 제안은 현재 그룹 그대로
    Manifest {
        suggestion: String,
        /// 새 그룹 문서의 모드(기본 audit)
        #[arg(long, value_parser = ["audit", "enforce"])]
        mode: Option<String>,
    },
}

/// 그룹·수정 선택(없으면 전체)
#[derive(Debug, Clone, Args)]
pub(crate) struct PickArgs {
    /// 이 그룹만(그룹 이름 — `suggestion get`의 GROUP에서 `sg-` 앞, 여러 개)
    #[arg(long = "group", value_name = "NAME")]
    pub groups: Vec<String>,
    /// 이 수정만(수정 키, 여러 개)
    #[arg(long = "fix", value_name = "KEY")]
    pub fixes: Vec<String>,
}

impl PickArgs {
    fn into_body(self, mut body: Value) -> Value {
        if !self.groups.is_empty() {
            body["groups"] = json!(self.groups);
        }
        if !self.fixes.is_empty() {
            body["fixes"] = json!(self.fixes);
        }
        body
    }
}

#[derive(Debug, Clone, Args)]
pub(crate) struct SuggestArgs {
    /// 제안 이름(없으면 서버가 `suggestion-<8자>`)
    #[arg(long)]
    pub name: Option<String>,
    #[command(flatten)]
    pub scope: ScopeArgs,
    /// 기간: 현재까지 `7d`·`36h`(기본: 7일, 관측이 늦게 시작했으면 그때부터)
    #[arg(long, value_parser = parse_since)]
    pub since: Option<u64>,
    /// 그룹 기준: `auto`(기본)·`label:<키>`·`folder`·`behavior`·`none`
    #[arg(long)]
    pub group_by: Option<String>,
    /// 아웃바운드 규칙도 포함(+ 마지막 out drop)
    #[arg(long)]
    pub egress: bool,
    /// 차단된(차단 예상) 흐름도 규칙으로 생성(신뢰도 낮음)
    #[arg(long)]
    pub include_denied: bool,
    /// 계산을 기다리지 않는다
    #[arg(long)]
    pub no_wait: bool,
}

/// `7d`·`36h` → 초
pub(crate) fn parse_since(s: &str) -> Result<u64, String> {
    let (n, unit) = s.split_at(s.char_indices().next_back().map_or(0, |(i, _)| i));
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
    /// 관측을 생성한다(범위는 하나, 기본 7일·최대 30일). 범위는 항상 다시 계산한다(폴더에 새로 추가된 VM도 포함).
    Create(CreateArgs),
    /// 볼 수 있는 관측
    List,
    /// 관측을 지금부터 `--days`일 뒤까지 연장(종료된 관측도 다시 활성화한다)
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
    /// 차단된(그리고 차단 예상) 연결만 기록한다.
    #[arg(long)]
    pub denied_only: bool,
    #[arg(long)]
    pub note: Option<String>,
}

/// 범위(항목 하나)
#[derive(Debug, Clone, Args)]
#[command(group(ArgGroup::new("scope").required(true).args(["vms", "folder", "network", "security_group", "labels"])))]
pub(crate) struct ScopeArgs {
    /// 이 VM들(이름 또는 id, 여러 개)
    #[arg(long = "vm")]
    pub vms: Vec<String>,
    /// 이 VM 폴더(경로 `/prod` 또는 id)와 그 하위 폴더
    #[arg(long)]
    pub folder: Option<String>,
    /// `--folder`의 하위 폴더는 제외
    #[arg(long, requires = "folder", conflicts_with_all = ["vms", "network", "security_group", "labels"])]
    pub no_recursive: bool,
    /// 이 네트워크에 연결된 NIC
    #[arg(long)]
    pub network: Option<String>,
    /// 이 보안 그룹을 적용한 NIC
    #[arg(long)]
    pub security_group: Option<String>,
    /// 레이블이 모두 일치하는 VM(`k=v`, 여러 개)
    #[arg(long = "label", value_parser = parse_label)]
    pub labels: Vec<(String, String)>,
}

fn parse_label(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((k, v)) if !k.is_empty() => Ok((k.to_string(), v.to_string())),
        _ => Err(format!("expected key=value, not {s:?}")),
    }
}

pub(crate) fn now() -> u64 {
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
pub(crate) async fn scope(client: &Client, a: &ScopeArgs) -> anyhow::Result<Value> {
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
pub(crate) fn scope_cell(s: &Value) -> String {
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

pub(crate) fn proto_cell(v: &Value) -> String {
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
        SuggestionCmd::Simulate {
            suggestion,
            pick,
            since,
        } => {
            let mut body = pick.into_body(json!({}));
            if let Some(secs) = since {
                let to = now();
                body["window"] = json!({ "from": to.saturating_sub(secs), "to": to });
            }
            let sim = client
                .post(
                    &format!("/flow-suggestions/{}/simulate", seg(&suggestion)),
                    &body,
                )
                .await?;
            if json_out {
                print_json(out, &sim)?;
            } else {
                write_simulation(out, &sim)?;
            }
        }
        SuggestionCmd::Apply {
            suggestion,
            pick,
            enforce,
            monitor_days,
            no_wait,
        } => {
            let body = pick.into_body(json!({
                "mode": if enforce { "enforce" } else { "audit" },
                "monitor_days": monitor_days,
            }));
            let path = format!("/flow-suggestions/{}", seg(&suggestion));
            let task = client.post(&format!("{path}/apply"), &body).await?;
            if no_wait {
                if json_out {
                    print_json(out, &task)?;
                } else {
                    writeln!(
                        out,
                        "flow suggestion {suggestion} applying (task {})",
                        cell(&task["id"])
                    )?;
                }
                return Ok(());
            }
            client.wait_task(&task).await?;
            let got = client.get(&path).await?;
            if json_out {
                print_json(out, &got)?;
            } else {
                write_applied(out, &got)?;
            }
        }
        SuggestionCmd::Enforce { suggestion } => {
            let got = client
                .post(
                    &format!("/flow-suggestions/{}/enforce", seg(&suggestion)),
                    &json!({}),
                )
                .await?;
            if json_out {
                print_json(out, &got)?;
            } else {
                write_applied(out, &got)?;
            }
        }
        SuggestionCmd::Manifest { suggestion, mode } => {
            let path = format!("/flow-suggestions/{}/manifest", seg(&suggestion));
            let q: Vec<(&str, String)> = mode.into_iter().map(|m| ("mode", m)).collect();
            let m = client
                .send(client.request(reqwest::Method::GET, &path).query(&q))
                .await?;
            if json_out {
                print_json(out, &m)?;
            } else {
                write!(out, "{}", manifest_text(&m)?)?;
            }
        }
    }
    Ok(())
}

/// 돌려 보기 요약: 셈한 흐름·모름, 그룹마다 막힐·풀릴 수와 막힐 흐름 표
pub(crate) fn write_simulation(out: &mut (dyn Write + Send), s: &Value) -> anyhow::Result<()> {
    let n = |k: &str| s[k].as_u64().unwrap_or(0);
    let partly = match n("partly_observed_nics") {
        0 => String::new(),
        k => format!(", {k} only in part"),
    };
    writeln!(
        out,
        "{} NICs ({} not observed{partly}), {} flows / {} connections judged, {} unknown",
        n("nics"),
        n("unobserved_nics"),
        n("flows"),
        n("connections"),
        n("unknown")
    )?;
    writeln!(
        out,
        "would block {} flows, newly allow {} flows",
        n("would_block"),
        n("newly_allowed")
    )?;
    let groups: Vec<Vec<String>> = s["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| {
            vec![
                cell(&g["group"]),
                format!(
                    "{} ({})",
                    g["would_block_flows"].as_u64().unwrap_or(0),
                    g["would_block_connections"].as_u64().unwrap_or(0)
                ),
                format!(
                    "{} ({})",
                    g["newly_allowed_flows"].as_u64().unwrap_or(0),
                    g["newly_allowed_connections"].as_u64().unwrap_or(0)
                ),
            ]
        })
        .collect();
    if !groups.is_empty() {
        table(
            out,
            &["GROUP", "BLOCKS (CONN)", "NEWLY ALLOWS (CONN)"],
            &groups,
        )?;
    }
    let blocked: Vec<Vec<String>> = s["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| {
            g["would_block"]
                .as_array()
                .into_iter()
                .flatten()
                .map(move |f| {
                    vec![
                        cell(&g["group"]),
                        cell(&f["dir"]),
                        cell(&f["peer"]),
                        format!("{}/{}", cell(&f["proto"]), cell(&f["port"])),
                        f["count"].as_u64().unwrap_or(0).to_string(),
                    ]
                })
        })
        .collect();
    if !blocked.is_empty() {
        table(
            out,
            &["GROUP", "DIR", "PEER", "PROTO/PORT", "CONNECTIONS"],
            &blocked,
        )?;
    }
    if !s["incomplete_nodes"].as_array().is_none_or(Vec::is_empty) {
        writeln!(
            out,
            "warning: nodes that did not answer: {}",
            s["incomplete_nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(cell)
                .collect::<Vec<_>>()
                .join(", ")
        )?;
    }
    Ok(())
}

/// 적용한 제안 요약: 상태·만든 그룹·고친 그룹·NIC 수·지켜보기
fn write_applied(out: &mut (dyn Write + Send), s: &Value) -> anyhow::Result<()> {
    let st = &s["status"];
    writeln!(
        out,
        "suggestion {}: {}",
        cell(&s["name"]),
        cell(&st["state"])
    )?;
    if let Some(e) = st["error"].as_str() {
        writeln!(out, "error: {e}")?;
    }
    let a = &st["applied"];
    if a.is_null() {
        return Ok(());
    }
    let names = |k: &str| {
        a[k].as_array()
            .into_iter()
            .flatten()
            .map(|g| cell(&g["name"]))
            .collect::<Vec<_>>()
            .join(",")
    };
    let enforced = a["enforced_at"]
        .as_i64()
        .map(|at| format!(", enforced {}", crate::cli::unix_time(at)))
        .unwrap_or_default();
    writeln!(
        out,
        "applied as {}, groups [{}], fixed [{}], {} NICs{enforced}",
        cell(&a["mode"]),
        names("groups"),
        names("fixed"),
        a["nics"].as_array().map_or(0, Vec::len)
    )?;
    if let Some(until) = a["monitor_until"].as_i64() {
        writeln!(
            out,
            "denied flows of the applied VMs are watched until {}",
            crate::cli::unix_time(until)
        )?;
    }
    for w in a["warnings"].as_array().into_iter().flatten() {
        writeln!(out, "warning: {}", cell(w))?;
    }
    Ok(())
}

/// 내보내기 글: SecurityGroup 문서(YAML) 뒤에 NIC에 걸 그룹을 주석으로
fn manifest_text(m: &Value) -> anyhow::Result<String> {
    let docs: Vec<Value> = m["documents"].as_array().cloned().unwrap_or_default();
    let mut text = crate::declarative::to_yaml(&docs)?;
    for n in m["nics"].as_array().into_iter().flatten() {
        let groups: Vec<String> = n["security_groups"]
            .as_array()
            .into_iter()
            .flatten()
            .map(cell)
            .collect();
        text.push_str(&format!(
            "# VM {} NIC {}: security_groups [{}]\n",
            cell(&n["vm_name"]),
            cell(&n["nic"]),
            groups.join(", ")
        ));
    }
    Ok(text)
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

    /// Q-1957: 한글 단위처럼 끝이 한 바이트가 아닌 글도 오류로 답한다.
    #[test]
    fn a_duration_with_another_unit_is_an_error() {
        assert_eq!(parse_since("7d"), Ok(7 * 86_400));
        assert_eq!(parse_since("36h"), Ok(36 * 3_600));
        for bad in ["1일", "일", "", "d", "0d", "7", "-1d"] {
            assert!(parse_since(bad).is_err(), "{bad:?}");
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

    /// 89-7: 고르기·적용 인자, 돌려 보기 요약, 내보내기 글
    #[test]
    fn apply_and_simulate() {
        let FlowCmd::Suggestion {
            cmd:
                SuggestionCmd::Apply {
                    suggestion,
                    pick,
                    enforce,
                    monitor_days,
                    no_wait,
                },
        } = parse(&[
            "suggestion",
            "apply",
            "shop",
            "--group",
            "web",
            "--group",
            "db",
            "--fix",
            "k1",
        ])
        .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(suggestion, "shop");
        assert!(!enforce && !no_wait && monitor_days == 14);
        assert_eq!(
            pick.into_body(json!({})),
            json!({ "groups": ["web", "db"], "fixes": ["k1"] })
        );
        for bad in [
            &["suggestion", "apply", "s", "--monitor-days", "31"][..],
            &["suggestion", "simulate", "s", "--since", "91d"],
            &["suggestion", "manifest", "s", "--mode", "log"],
            &["suggestion", "enforce"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse(&["suggestion", "simulate", "s", "--since", "3d"]).is_ok());
        assert!(parse(&["suggestion", "manifest", "s", "--mode", "enforce"]).is_ok());

        let sim = json!({
            "nics": 2, "unobserved_nics": 1, "partly_observed_nics": 1, "flows": 5, "connections": 900, "unknown": 0,
            "would_block": 1, "newly_allowed": 0, "incomplete_nodes": [],
            "groups": [{ "group": "sg-web", "would_block_flows": 1, "would_block_connections": 800,
                "newly_allowed_flows": 0, "newly_allowed_connections": 0,
                "would_block": [{ "dir": "in", "peer": "203.0.113.10/32", "proto": 6, "port": 443, "count": 800 }] }],
        });
        let mut buf = Vec::new();
        write_simulation(&mut buf, &sim).unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert!(
            text.starts_with(
                "2 NICs (1 not observed, 1 only in part), 5 flows / 900 connections judged"
            ),
            "{text}"
        );
        assert!(text.contains("would block 1 flows"), "{text}");
        assert!(
            text.contains("203.0.113.10/32") && text.contains("6/443"),
            "{text}"
        );

        let m = json!({
            "documents": [{ "apiVersion": "orbivisor.io/v1", "kind": "SecurityGroup",
                "metadata": { "name": "sg-web" }, "spec": { "mode": "audit", "rules": [] } }],
            "nics": [{ "vm": "x", "vm_name": "web-1", "nic": 0, "security_groups": ["sg-web"] }],
        });
        let text = manifest_text(&m).unwrap();
        assert!(text.starts_with("---\n"), "{text}");
        assert!(text.contains("kind: SecurityGroup"), "{text}");
        assert!(
            text.ends_with("# VM web-1 NIC 0: security_groups [sg-web]\n"),
            "{text}"
        );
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

    /// 적용 줄은 적용한 모드를 "applied as"로, 집행했으면 그 때를 함께 — 집행 뒤 "mode audit"로 읽히지 않게(계획 89-9 실험실)
    #[test]
    fn applied_line_says_how_it_was_applied() {
        let text = |applied: Value| {
            let mut out = Vec::new();
            write_applied(
                &mut out,
                &json!({ "name": "shop", "status": { "state": "enforced", "applied": applied } }),
            )
            .unwrap();
            String::from_utf8(out).unwrap()
        };
        let base =
            json!({ "mode": "audit", "groups": [{ "name": "sg-db" }], "fixed": [], "nics": [{}] });
        assert!(
            text(base.clone()).contains("applied as audit, groups [sg-db], fixed [], 1 NICs\n"),
            "{}",
            text(base.clone())
        );
        let mut enforced = base;
        enforced["enforced_at"] = json!(1_796_528_800);
        let t = text(enforced);
        assert!(
            t.contains("applied as audit, groups [sg-db], fixed [], 1 NICs, enforced 2026-12-06 03:46 UTC\n"),
            "{t}"
        );
    }
}
