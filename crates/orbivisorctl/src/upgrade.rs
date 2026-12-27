//! 클러스터 업그레이드와 이동 입장 제어(계획 118): `cluster upgrade check|preview|start|status|list|pause|resume|abort|retry|
//! skip`, `migrations list|settings`.
//!
//! 응답은 `Value`로 읽는다(새 서버가 더한 칸은 지나친다). `start --wait`는 업그레이드가 끝나거나 멈출 때까지 다시 읽으며 노드의
//! 단계가 바뀔 때마다 stderr에 한 줄(`node2: restart`)을 쓴다.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Map, Value, json};

use crate::cli::print_list;
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

/// 업그레이드를 기다리며 다시 읽는 간격
const POLL_EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Packages {
    /// `apt-get dist-upgrade`
    Apt,
    /// 꾸러미는 이미 올렸다(다시 켜기·건강 확인만)
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Restart {
    /// 커널 꾸러미가 있으면 재부팅, 없으면 orbivisord만
    Auto,
    /// orbivisord만 다시 켠다(VM은 그대로 돈다).
    Daemon,
    /// 호스트를 재부팅한다.
    Reboot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum VmChoice {
    Live,
    Cold,
    Stay,
    Skip,
}

impl VmChoice {
    fn api(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Cold => "cold",
            Self::Stay => "stay",
            Self::Skip => "skip",
        }
    }
}

/// 업그레이드에서 고르는 것(`preview`·`start`)
#[derive(Debug, Clone, Args)]
pub(crate) struct UpgradeArgs {
    /// 꾸러미 단계
    #[arg(long, value_enum, default_value = "apt")]
    packages: Packages,
    /// 저장소 대신 올려 둔 업데이트 묶음(판 또는 id — `cluster upgrade upload`)의 패키지를 깐다.
    #[arg(long, value_name = "VERSION", conflicts_with = "packages")]
    bundle: Option<String>,
    /// 다시 켜기
    #[arg(long, value_enum, default_value = "auto")]
    restart: Restart,
    /// 노드를 올린 뒤 옮겼던 VM을 되돌린다.
    #[arg(long)]
    move_back: bool,
    /// VM별 처리 `VM=live|cold|stay|skip`(여러 번 — VM은 이름이나 id)
    #[arg(long = "vm", value_name = "VM=ACTION", value_parser = parse_vm_choice)]
    vms: Vec<(String, VmChoice)>,
    /// 투표 노드가 셋보다 적어 한 노드를 다시 켜는 동안 과반수가 없어도 한다.
    #[arg(long)]
    allow_no_quorum_margin: bool,
    /// 묶음의 판으로 내려간다(계획 179). 먼저 `check-rollback`으로 그 판이 지금 상태를 읽을 수 있는지 본다.
    #[arg(long, requires = "bundle")]
    rollback: bool,
    /// 앞 판이 다시 쓸 때 잃는 칸(`rollback_lossy`)을 알고도 내려간다.
    #[arg(long, requires = "rollback")]
    accept_loss: bool,
}

fn parse_vm_choice(s: &str) -> Result<(String, VmChoice), String> {
    let (vm, action) = s
        .split_once('=')
        .ok_or_else(|| format!("expected VM=ACTION, got {s:?}"))?;
    let action = VmChoice::from_str(action, true)
        .map_err(|_| format!("unknown action {action:?} (live, cold, stay, skip)"))?;
    Ok((vm.to_string(), action))
}

impl UpgradeArgs {
    /// 본문. VM 이름은 id로 바꾼다.
    async fn body(&self, client: &Client) -> anyhow::Result<Value> {
        let mut body = json!({
            "packages": match self.packages { Packages::Apt => "apt", Packages::Skip => "skip" },
            "restart": match self.restart {
                Restart::Auto => "auto",
                Restart::Daemon => "daemon",
                Restart::Reboot => "reboot",
            },
        });
        if let Some(bundle) = &self.bundle {
            body["packages"] = json!("file");
            body["bundle"] = json!(bundle);
        }
        if self.move_back {
            body["move_back"] = json!(true);
        }
        if self.allow_no_quorum_margin {
            body["allow_no_quorum_margin"] = json!(true);
        }
        if self.rollback {
            body["rollback"] = json!(true);
        }
        if self.accept_loss {
            body["accept_loss"] = json!(true);
        }
        if !self.vms.is_empty() {
            let mut map = Map::new();
            for (vm, action) in &self.vms {
                let v = client.get(&format!("/vms/{}", seg(vm))).await?;
                map.insert(cell(&v["id"]), json!(action.api()));
            }
            body["vm_actions"] = Value::Object(map);
        }
        Ok(body)
    }
}

#[derive(Subcommand)]
pub(crate) enum UpgradeCmd {
    /// 사전 점검과 계획(기본 선택): 과반수 여유, 비울 자리와 HA 예비, 옮길 수 없는 VM, 도는 일, 판 건너뛰기, 데이터 형식
    Check,
    /// 고른 것으로 사전 점검과 계획을 보인다(노드 차례, 노드마다 VM이 갈 곳과 예상 시간).
    Preview(UpgradeArgs),
    /// 업그레이드를 시작한다(리더가 노드를 하나씩: 유지보수 → 비우기 → 꾸러미 → 다시 켜기 → 건강 → 유지보수 풀기).
    Start {
        #[command(flatten)]
        args: UpgradeArgs,
        /// 끝나거나 멈출 때까지 기다린다(노드 단계마다 stderr에 한 줄). 끝나지 않고 멈추면 끝 코드 1.
        #[arg(long)]
        wait: bool,
    },
    /// 서명된 업데이트 묶음 파일(`.orbu`)을 올린다. 노드마다 맞는 패키지를 가져가 확인하고 설치를 시험한다.
    Upload { file: PathBuf },
    /// 올린 묶음과 노드마다의 준비
    Bundles,
    /// 준비하지 못했거나 꺼져 있던 노드에 준비를 다시 시킨다.
    PrepareBundle { bundle: String },
    /// 묶음의 판으로 내려갈 수 있는지 노드마다 확인한다(계획 179): 그 판이 읽지 못하거나 칸을 잃을 기록을 보인다.
    CheckRollback {
        bundle: String,
        /// 확인이 끝날 때까지 기다렸다가 결과를 보인다. 내려갈 수 없으면 끝 코드 1.
        #[arg(long)]
        wait: bool,
    },
    /// 묶음을 지운다.
    DeleteBundle { bundle: String },
    /// 업그레이드 하나(없으면 가장 최근): 머리 줄과 노드마다 상태·단계·판·까닭
    Status { upgrade: Option<String> },
    /// 업그레이드와 롤백의 기록(새것부터)
    #[command(visible_alias = "history")]
    List,
    /// 하던 단계는 끝까지 가고 다음 단계를 시작하지 않는다.
    Pause { upgrade: Option<String> },
    /// 일시정지한 업그레이드를 이어 간다.
    Resume { upgrade: Option<String> },
    /// 지금 노드를 유지보수에서 풀고 끝낸다.
    Abort { upgrade: Option<String> },
    /// 멈춘(실패한) 단계를 다시 한다.
    Retry { upgrade: Option<String> },
    /// 멈춘 노드를 건너뛴다(유지보수를 풀고 다음 노드로).
    Skip { upgrade: Option<String> },
}

#[derive(Subcommand)]
pub(crate) enum MigrationsCmd {
    /// 도는·기다리는 라이브 마이그레이션(줄 차례, 몫, 더러워지는 속도, 보내는 속도, 남은 시간)과 노드마다의 이동망
    List,
    /// 입장 제어 설정을 보이거나 바꾼다(준 것만 — `--reset`은 모두 기본으로).
    Settings {
        /// 이동망(클러스터 링크 가운데 이 CIDR 안의 것으로 보낸다)
        #[arg(long, value_name = "CIDR")]
        network: Option<String>,
        /// 이동망 링크 속도(Mbps — 없으면 인터페이스 속도, 모르면 1000)
        #[arg(long, value_name = "MBPS")]
        link_mbps: Option<u32>,
        /// 노드당 함께 보내는 수(기본 2)
        #[arg(long, value_name = "N")]
        send: Option<u8>,
        /// 노드당 함께 받는 수(기본 2)
        #[arg(long, value_name = "N")]
        receive: Option<u8>,
        /// 클러스터 전체에서 함께 도는 수(기본: 노드 수 × 보내기)
        #[arg(long, value_name = "N")]
        cluster: Option<u16>,
        /// 이동망 대역폭 가운데 이동이 쓰는 비율(%, 기본 80)
        #[arg(long, value_name = "PCT")]
        bandwidth_pct: Option<u8>,
        /// 모두 기본으로 되돌린다.
        #[arg(long, conflicts_with_all = ["network", "link_mbps", "send", "receive", "cluster", "bandwidth_pct"])]
        reset: bool,
    },
}

/// 이름이 없으면 가장 최근 업그레이드
async fn resolve(client: &Client, upgrade: Option<String>) -> anyhow::Result<String> {
    if let Some(u) = upgrade {
        return Ok(u);
    }
    let list = client.get("/cluster-upgrades").await?;
    list["items"]
        .as_array()
        .and_then(|a| a.first())
        .map(|u| cell(&u["name"]))
        .ok_or_else(|| anyhow::anyhow!("there is no cluster upgrade"))
}

pub(crate) async fn upgrade(
    client: &Client,
    cmd: UpgradeCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |u: &str| format!("/cluster-upgrades/{}", seg(u));
    match cmd {
        UpgradeCmd::Check => {
            let plan = client.get("/cluster-upgrades/check").await?;
            show_plan(out, json_out, &plan)?;
        }
        UpgradeCmd::Preview(args) => {
            let plan = client
                .post("/cluster-upgrades/preview", &args.body(client).await?)
                .await?;
            show_plan(out, json_out, &plan)?;
        }
        UpgradeCmd::Start { args, wait } => {
            let u = client
                .post("/cluster-upgrades", &args.body(client).await?)
                .await?;
            let name = cell(&u["name"]);
            if !wait {
                writeln!(
                    out,
                    "cluster upgrade {name} started; follow it with `orbivisorctl cluster upgrade status {name}`"
                )?;
                return Ok(());
            }
            writeln!(err, "cluster upgrade {name} started")?;
            let done = follow(client, &name, err).await?;
            print_upgrade(out, &done)?;
            if done["status"]["state"] != "succeeded" {
                anyhow::bail!(
                    "cluster upgrade {name} is {}",
                    cell(&done["status"]["state"])
                );
            }
        }
        UpgradeCmd::Upload { file } => {
            let b = client.upload("/update-bundles", &[], &file).await?;
            if json_out {
                print_json(out, &b)?;
            } else {
                let version = cell(&b["version"]);
                writeln!(
                    out,
                    "update bundle {version} uploaded; nodes are preparing it (`orbivisorctl cluster upgrade bundles`), then run `orbivisorctl cluster upgrade start --bundle {version}`"
                )?;
            }
        }
        UpgradeCmd::Bundles => {
            let list = client.get("/update-bundles").await?;
            if json_out {
                print_json(out, &list)?;
                return Ok(());
            }
            if list["key"] != true {
                writeln!(
                    err,
                    "warning: this node has no release public key; set [security] advisory_public_key to upload"
                )?;
            }
            let rows = list["items"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|b| {
                    b["nodes"].as_array().into_iter().flatten().map(|n| {
                        vec![
                            cell(&b["version"]),
                            cell(&n["name"]),
                            cell(&n["state"]),
                            rollback_cell(n),
                            n["error"].as_str().unwrap_or("-").to_string(),
                        ]
                    })
                });
            table(
                out,
                &["VERSION", "NODE", "STATE", "ROLLBACK", "ERROR"],
                &rows.collect::<Vec<_>>(),
            )?;
        }
        UpgradeCmd::PrepareBundle { bundle } => {
            let path = format!("/update-bundles/{}/actions/prepare", seg(&bundle));
            let b = client.post(&path, &json!({})).await?;
            writeln!(out, "update bundle {}: preparing", cell(&b["version"]))?;
        }
        UpgradeCmd::CheckRollback { bundle, wait } => {
            let path = format!("/update-bundles/{}/actions/check-rollback", seg(&bundle));
            let mut b = client.post(&path, &json!({})).await?;
            let version = cell(&b["version"]);
            if !wait {
                writeln!(
                    out,
                    "update bundle {version}: checking whether the nodes can go back to it (`orbivisorctl cluster upgrade bundles`)"
                )?;
                return Ok(());
            }
            while nodes_of(&b).any(|n| n["checking"] == true) {
                tokio::time::sleep(POLL_EVERY).await;
                let list = client.get("/update-bundles").await?;
                let found = list["items"].as_array().into_iter().flatten();
                b = found
                    .into_iter()
                    .find(|x| x["id"] == b["id"])
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("the update bundle was deleted"))?;
            }
            if json_out {
                print_json(out, &b)?;
            } else {
                show_rollback(out, &b)?;
            }
            let blocked = nodes_of(&b)
                .filter(|n| n["rollback"].is_object())
                .any(|n| n["rollback"]["error"].is_string() || count(n, "unreadable") > 0);
            if blocked {
                anyhow::bail!("the cluster cannot go back to {version}");
            }
        }
        UpgradeCmd::DeleteBundle { bundle } => {
            client
                .delete(&format!("/update-bundles/{}", seg(&bundle)))
                .await?;
            writeln!(out, "update bundle {bundle} deleted")?;
        }
        UpgradeCmd::Status { upgrade } => {
            let name = resolve(client, upgrade).await?;
            let u = client.get(&path(&name)).await?;
            if json_out {
                print_json(out, &u)?;
            } else {
                print_upgrade(out, &u)?;
            }
        }
        UpgradeCmd::List => {
            let list = client.get("/cluster-upgrades").await?;
            print_list(
                out,
                json_out,
                &list,
                &[
                    "NAME", "KIND", "VERSIONS", "STATE", "NODES", "MOVED", "STARTED", "BY",
                ],
                |u| {
                    let nodes = u["status"]["nodes"].as_array().cloned().unwrap_or_default();
                    let done = nodes.iter().filter(|n| n["state"] == "done").count();
                    let moved: usize = nodes
                        .iter()
                        .map(|n| n["moved"].as_array().map_or(0, Vec::len))
                        .sum();
                    vec![
                        cell(&u["name"]),
                        if u["spec"]["rollback"].is_object() {
                            "rollback"
                        } else {
                            "upgrade"
                        }
                        .into(),
                        format!(
                            "{} -> {}",
                            cell(&u["spec"]["from_version"]),
                            cell(&u["spec"]["to_version"])
                        ),
                        cell(&u["status"]["state"]),
                        format!("{done}/{}", nodes.len()),
                        moved.to_string(),
                        u["status"]["started_at"]
                            .as_i64()
                            .map_or("-".into(), |t| crate::cli::unix_time(t / 1000)),
                        cell(&u["status"]["created_by"]),
                    ]
                },
            )?;
        }
        UpgradeCmd::Pause { upgrade } => control(client, "pause", upgrade, out).await?,
        UpgradeCmd::Resume { upgrade } => control(client, "resume", upgrade, out).await?,
        UpgradeCmd::Abort { upgrade } => control(client, "abort", upgrade, out).await?,
        UpgradeCmd::Retry { upgrade } => control(client, "retry", upgrade, out).await?,
        UpgradeCmd::Skip { upgrade } => control(client, "skip", upgrade, out).await?,
    }
    Ok(())
}

fn nodes_of(bundle: &Value) -> impl Iterator<Item = &Value> {
    bundle["nodes"].as_array().into_iter().flatten()
}

/// 확인에서 나온 `level`인 문제 수
fn count(node: &Value, level: &str) -> usize {
    let problems = node["rollback"]["report"]["problems"].as_array();
    let found = problems.into_iter().flatten();
    found.filter(|p| p["level"] == level).count()
}

/// 이 묶음의 판으로 내려갈 수 있는지 한 칸으로
fn rollback_cell(node: &Value) -> String {
    let seen = &node["rollback"];
    if node["checking"] == true {
        return "checking".into();
    }
    if !seen.is_object() {
        return "-".into();
    }
    if seen["error"].is_string() {
        return "check failed".into();
    }
    match (count(node, "unreadable"), count(node, "lossy")) {
        (0, 0) => "ok".into(),
        (0, lossy) => format!("{lossy} lossy"),
        (unreadable, _) => format!("{unreadable} unreadable"),
    }
}

/// 노드마다의 확인과, 앞 판이 읽지 못하거나 칸을 잃을 기록
fn show_rollback(out: &mut (dyn Write + Send), bundle: &Value) -> anyhow::Result<()> {
    let mut rows = Vec::new();
    for n in nodes_of(bundle).filter(|n| n["rollback"].is_object()) {
        let seen = &n["rollback"];
        writeln!(out, "{}: {}", cell(&n["name"]), rollback_cell(n))?;
        if let Some(e) = seen["error"].as_str() {
            writeln!(out, "  {e}")?;
        }
        for p in seen["report"]["problems"].as_array().into_iter().flatten() {
            let paths = p["paths"].as_array().into_iter().flatten();
            let paths: Vec<String> = paths.map(cell).collect();
            rows.push(vec![
                cell(&n["name"]),
                cell(&p["level"]),
                cell(&p["what"]),
                cell(&p["name"]),
                if paths.is_empty() {
                    cell(&p["reason"])
                } else {
                    paths.join(", ")
                },
            ]);
        }
        if let Some(more) = seen["report"]["more"].as_u64().filter(|m| *m > 0) {
            writeln!(out, "  and {more} more")?;
        }
    }
    if !rows.is_empty() {
        writeln!(out)?;
        table(out, &["NODE", "PROBLEM", "KIND", "NAME", "DETAIL"], &rows)?;
    }
    Ok(())
}

/// `pause`·`resume`·`abort`·`retry`·`skip`
async fn control(
    client: &Client,
    action: &str,
    upgrade: Option<String>,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let name = resolve(client, upgrade).await?;
    let u = client
        .post(
            &format!("/cluster-upgrades/{}/actions/{action}", seg(&name)),
            &json!({}),
        )
        .await?;
    writeln!(
        out,
        "cluster upgrade {}: {action} requested (state {})",
        cell(&u["name"]),
        cell(&u["status"]["state"])
    )?;
    Ok(())
}

/// 끝나거나(`succeeded`·`aborted`) 사람을 기다릴(`blocked`·`paused`) 때까지 다시 읽는다.
async fn follow(
    client: &Client,
    name: &str,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<Value> {
    let path = format!("/cluster-upgrades/{}", seg(name));
    let mut seen: Vec<String> = Vec::new();
    loop {
        match client.get(&path).await {
            Ok(u) => {
                for n in u["status"]["nodes"].as_array().into_iter().flatten() {
                    let line = match n["state"].as_str() {
                        Some("running") => format!("{}: {}", cell(&n["name"]), cell(&n["step"])),
                        Some("failed") => {
                            format!("{}: failed: {}", cell(&n["name"]), cell(&n["error"]))
                        }
                        Some(s) => format!("{}: {s}", cell(&n["name"])),
                        None => continue,
                    };
                    if !seen.contains(&line) {
                        writeln!(err, "{line}")?;
                        seen.push(line);
                    }
                }
                if matches!(
                    u["status"]["state"].as_str(),
                    Some("succeeded" | "aborted" | "blocked" | "paused")
                ) {
                    return Ok(u);
                }
            }
            // 리더가 다시 켜지는 동안은 답하지 못할 수 있다.
            Err(e) => writeln!(err, "error: {e:#} (retrying)")?,
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
}

fn mins(secs: &Value) -> String {
    secs.as_u64()
        .map_or("-".into(), |s| format!("{}m", s.div_ceil(60)))
}

fn show_plan(out: &mut (dyn Write + Send), json_out: bool, plan: &Value) -> anyhow::Result<()> {
    if json_out {
        print_json(out, plan)?;
        return Ok(());
    }
    writeln!(
        out,
        "{} -> {}  ETA {}  send {}/node  {}",
        cell(&plan["from_version"]),
        cell(&plan["to_version"]),
        mins(&plan["eta_secs"]),
        cell(&plan["limits"]["send"]),
        if plan["can_start"] == true {
            "can start"
        } else {
            "BLOCKED"
        }
    )?;
    for c in plan["checks"].as_array().into_iter().flatten() {
        let mut line = format!(
            "  [{}] {}: {}",
            cell(&c["level"]),
            cell(&c["code"]),
            cell(&c["message"])
        );
        for k in ["nodes", "vms"] {
            if let Some(list) = c[k].as_array().filter(|l| !l.is_empty()) {
                let names: Vec<String> = list.iter().map(cell).collect();
                line.push_str(&format!(" ({})", names.join(", ")));
            }
        }
        writeln!(out, "{line}")?;
    }
    let mut rows = Vec::new();
    for (i, n) in plan["nodes"].as_array().into_iter().flatten().enumerate() {
        rows.push(vec![
            (i + 1).to_string(),
            cell(&n["name"]),
            cell(&n["role"]),
            cell(&n["version"]),
            cell(&n["candidate"]),
            if n["reboot"] == true {
                "reboot"
            } else {
                "daemon"
            }
            .into(),
            n["vms"].as_array().map_or(0, Vec::len).to_string(),
            mins(&n["eta_secs"]),
            cell(&n["skip"]),
        ]);
    }
    table(
        out,
        &[
            "#",
            "NODE",
            "ROLE",
            "VERSION",
            "CANDIDATE",
            "RESTART",
            "VMS",
            "ETA",
            "SKIP",
        ],
        &rows,
    )?;
    let mut vms = Vec::new();
    for n in plan["nodes"].as_array().into_iter().flatten() {
        for v in n["vms"].as_array().into_iter().flatten() {
            vms.push(vec![
                cell(&n["name"]),
                cell(&v["name"]),
                cell(&v["action"]),
                cell(&v["to_name"]),
                format!("{}MiB", cell(&v["memory_mib"])),
                v["eta_secs"]
                    .as_u64()
                    .map_or("-".into(), |s| format!("{s}s")),
                cell(&v["reason"]),
            ]);
        }
    }
    if !vms.is_empty() {
        writeln!(out)?;
        table(
            out,
            &["NODE", "VM", "ACTION", "TO", "MEMORY", "ETA", "REASON"],
            &vms,
        )?;
    }
    Ok(())
}

fn print_upgrade(out: &mut (dyn Write + Send), u: &Value) -> anyhow::Result<()> {
    let s = &u["status"];
    writeln!(
        out,
        "{}  {}  packages {}  restart {}{}",
        cell(&u["name"]),
        cell(&s["state"]),
        cell(&u["spec"]["packages"]),
        cell(&u["spec"]["restart"]),
        if u["spec"]["move_back"] == true {
            "  move back"
        } else {
            ""
        }
    )?;
    if let Some(sum) = s["summary"].as_str() {
        writeln!(out, "{sum}")?;
    }
    let rows: Vec<Vec<String>> = s["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| {
            vec![
                cell(&n["name"]),
                cell(&n["state"]),
                cell(&n["step"]),
                cell(&n["version_before"]),
                cell(&n["version_after"]),
                n["moved"].as_array().map_or(0, Vec::len).to_string(),
                n["error"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| n["warnings"].as_array().and_then(|w| w.last()).map(cell))
                    .unwrap_or_else(|| "-".into()),
            ]
        })
        .collect();
    table(
        out,
        &["NODE", "STATE", "STEP", "BEFORE", "AFTER", "MOVED", "NOTE"],
        &rows,
    )?;
    Ok(())
}

pub(crate) async fn migrations(
    client: &Client,
    cmd: MigrationsCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        MigrationsCmd::List => {
            let view = client.get("/migrations").await?;
            if json_out {
                print_json(out, &view)?;
                return Ok(());
            }
            let rate = |v: &Value| {
                v.as_u64()
                    .map_or("-".into(), |b| format!("{}MB/s", b / 1_000_000))
            };
            let rows: Vec<Vec<String>> = view["migrations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| {
                    vec![
                        cell(&m["vm_name"]),
                        match m["waiting"].as_str() {
                            Some(w) => format!("waiting #{} ({w})", cell(&m["position"])),
                            None => "running".into(),
                        },
                        rate(&m["dirty_bps"]),
                        rate(&m["slots"]["share_bps"]),
                        rate(&m["rate_bps"]),
                        m["eta_secs"]
                            .as_u64()
                            .map_or("-".into(), |s| format!("{s}s")),
                    ]
                })
                .collect();
            table(
                out,
                &["VM", "STATE", "DIRTY", "SHARE", "RATE", "ETA"],
                &rows,
            )?;
            writeln!(out)?;
            let links: Vec<Vec<String>> = view["links"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|l| {
                    vec![
                        cell(&l["name"]),
                        format!(
                            "{}Mb/s{}",
                            cell(&l["link_mbps"]),
                            if l["assumed"] == true {
                                " (assumed)"
                            } else {
                                ""
                            }
                        ),
                        cell(&l["host"]),
                        rate(&l["slot_bps"]),
                        format!("{}/{}", cell(&l["sending"]), cell(&view["limits"]["send"])),
                        format!(
                            "{}/{}",
                            cell(&l["receiving"]),
                            cell(&view["limits"]["receive"])
                        ),
                    ]
                })
                .collect();
            table(
                out,
                &["NODE", "LINK", "HOST", "SLOT", "SEND", "RECEIVE"],
                &links,
            )?;
        }
        MigrationsCmd::Settings {
            network,
            link_mbps,
            send,
            receive,
            cluster,
            bandwidth_pct,
            reset,
        } => {
            let changed = network.is_some()
                || link_mbps.is_some()
                || send.is_some()
                || receive.is_some()
                || cluster.is_some()
                || bandwidth_pct.is_some();
            if changed || reset {
                let mut m = if reset {
                    json!({})
                } else {
                    let settings = client.get("/settings").await?;
                    let current = &settings["spec"]["migration"];
                    if current.is_object() {
                        current.clone()
                    } else {
                        json!({})
                    }
                };
                for (k, v) in [
                    ("network", network.map(|v| json!(v))),
                    ("link_mbps", link_mbps.map(|v| json!(v))),
                    ("send", send.map(|v| json!(v))),
                    ("receive", receive.map(|v| json!(v))),
                    ("cluster", cluster.map(|v| json!(v))),
                    ("bandwidth_pct", bandwidth_pct.map(|v| json!(v))),
                ] {
                    if let Some(v) = v {
                        m[k] = v;
                    }
                }
                client
                    .patch("/settings", &json!({ "migration": m }))
                    .await?;
            }
            let view = client.get("/migrations").await?;
            if json_out {
                print_json(
                    out,
                    &json!({"settings": view["settings"], "limits": view["limits"]}),
                )?;
                return Ok(());
            }
            let s = &view["settings"];
            let l = &view["limits"];
            writeln!(out, "network        {}", cell(&s["network"]))?;
            writeln!(out, "link_mbps      {}", cell(&s["link_mbps"]))?;
            writeln!(out, "send           {}", cell(&l["send"]))?;
            writeln!(out, "receive        {}", cell(&l["receive"]))?;
            writeln!(out, "cluster        {}", cell(&l["cluster"]))?;
            writeln!(out, "bandwidth_pct  {}", cell(&l["pct"]))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::fake_api;

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: UpgradeCmd,
    }

    fn answer(method: &str, path: &str) -> (u16, Value) {
        let bundle = |version: &str, problems: Value| {
            json!({ "id": version, "version": version, "nodes": [
                { "name": "n1", "state": "ready", "rollback": {
                    "at": 1, "from": "0.1.25", "report": { "problems": problems, "more": 0 } } },
                { "name": "n2", "state": "ready" },
            ] })
        };
        let bad = json!([
            { "level": "unreadable", "what": "vm", "name": "web", "reason": "unknown field" },
            { "level": "lossy", "what": "network", "name": "lan", "paths": ["spec.zone"] },
        ]);
        let upgrade = json!({
            "name": "up-2",
            "spec": { "rollback": { "features": [] }, "from_version": "0.1.25", "to_version": "0.1.24" },
            "status": { "state": "succeeded", "nodes": [], "created_by": "admin" },
        });
        match (method, path.trim_start_matches("/api/v1")) {
            ("POST", "/update-bundles/0.1.24/actions/check-rollback") => {
                (202, bundle("0.1.24", json!([])))
            }
            ("POST", "/update-bundles/0.1.23/actions/check-rollback") => {
                (202, bundle("0.1.23", bad))
            }
            ("GET", "/update-bundles") => (
                200,
                json!({ "key": true, "items": [bundle("0.1.23", bad)] }),
            ),
            ("GET", "/cluster-upgrades") => (200, json!({ "items": [upgrade] })),
            _ => (200, upgrade),
        }
    }

    async fn ran(args: &[&str]) -> (Result<(), String>, String, Vec<Value>) {
        let (client, seen) = fake_api(answer).await;
        let cmd = T::try_parse_from([&["upgrade"], args].concat())
            .unwrap()
            .cmd;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let result = upgrade(&client, cmd, false, &mut out, &mut err).await;
        let seen = seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.body.clone())
            .collect();
        let result = result.map_err(|e| e.to_string());
        (result, String::from_utf8(out).unwrap(), seen)
    }

    #[tokio::test]
    async fn rollback_is_asked_for_by_name() {
        let args = ["start", "--bundle", "0.1.24", "--rollback", "--accept-loss"];
        let (result, _, sent) = ran(&args).await;
        assert_eq!(result, Ok(()));
        assert_eq!(
            sent[0],
            json!({
                "packages": "file", "bundle": "0.1.24", "restart": "auto",
                "rollback": true, "accept_loss": true,
            })
        );
        for bad in [
            &["start", "--rollback"][..],
            &["start", "--bundle", "0.1.24", "--accept-loss"],
        ] {
            assert!(T::try_parse_from([&["upgrade"], bad].concat()).is_err());
        }
    }

    #[tokio::test]
    async fn the_rollback_check_names_the_records() {
        let (result, out, _) = ran(&["check-rollback", "0.1.24", "--wait"]).await;
        assert_eq!((result, out.as_str()), (Ok(()), "n1: ok\n"));
        let (result, out, _) = ran(&["check-rollback", "0.1.23", "--wait"]).await;
        assert!(result.unwrap_err().contains("cannot go back to 0.1.23"));
        assert!(out.starts_with("n1: 1 unreadable\n"), "{out}");
        for text in ["web", "unknown field", "lan", "spec.zone"] {
            assert!(out.contains(text), "{text}: {out}");
        }
        let (_, out, _) = ran(&["bundles"]).await;
        assert!(out.contains("1 unreadable"), "{out}");
    }

    #[tokio::test]
    async fn history_tells_rollbacks_apart() {
        let (_, out, _) = ran(&["history"]).await;
        for text in ["rollback", "0.1.25 -> 0.1.24", "admin"] {
            assert!(out.contains(text), "{text}: {out}");
        }
    }

    #[test]
    fn vm_choices_parse() {
        assert_eq!(
            parse_vm_choice("web=cold").unwrap(),
            ("web".to_string(), VmChoice::Cold)
        );
        assert!(parse_vm_choice("web").is_err());
        assert!(parse_vm_choice("web=fly").is_err());
    }
}
