//! `network mirror`(계획 183): VM NIC의 패킷을 센서 VM이나 외부 수집기로 복사한다.

use std::io::Write;
use std::net::Ipv4Addr;

use anyhow::{Context, bail};
use clap::{ArgGroup, Args, Subcommand};
use serde_json::{Value, json};

use crate::cli::items;
use crate::client::{Client, seg};
use crate::flow::{ScopeArgs, now, scope, scope_cell};
use crate::output::{cell, json as print_json, table};

const PATH: &str = "/port-mirrors";

#[derive(Debug, Subcommand)]
pub(crate) enum MirrorCmd {
    /// 포트 미러링 목록
    List,
    /// 포트 미러링 하나: 노드별 상태와 제외된 NIC
    Show {
        mirror: String,
    },
    /// VM NIC의 패킷을 다른 VM의 NIC나 외부 수집기로 복사한다. 원본 통신에는 영향을 주지 않는다.
    Create(Box<CreateArgs>),
    /// 방향·한도·종료 시각을 수정한다.
    Update(UpdateArgs),
    Delete {
        mirror: String,
    },
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("destination").required(true).args(["to_vm", "collector"])))]
pub(crate) struct CreateArgs {
    pub name: String,
    #[command(flatten)]
    pub source: ScopeArgs,
    /// `--vm` 하나의 이 NIC만(순번, 0부터)
    #[arg(long)]
    pub nic: Option<usize>,
    /// 복사본을 받을 VM(이름 또는 id)
    #[arg(long)]
    pub to_vm: Option<String>,
    /// 복사본을 받을 NIC(순번, 0부터)
    #[arg(long, default_value_t = 0, requires = "to_vm")]
    pub to_nic: usize,
    /// 복사본을 받을 외부 수집기의 IPv4 주소. 암호화하지 않고 전송한다.
    #[arg(long, requires = "session")]
    pub collector: Option<Ipv4Addr>,
    /// 수집기로 보내는 방식
    #[arg(long, value_parser = ["erspan", "erspan3", "gre"], default_value = "erspan")]
    pub protocol: String,
    /// ERSPAN 세션 번호(1~1023) 또는 GRE 키
    #[arg(long = "session-id")]
    pub session: Option<u32>,
    /// VM 기준 방향
    #[arg(long, value_parser = ["both", "out", "in"], default_value = "both")]
    pub direction: String,
    /// 노드별 전송 한도(Mbit/s). 초과한 복사본은 버린다.
    #[arg(long, default_value_t = 1000)]
    pub limit: u32,
    /// 이 시간이 지나면 종료한다. 지정하지 않으면 삭제할 때까지 유지한다.
    #[arg(long)]
    pub hours: Option<u64>,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args(["direction", "limit", "hours", "no_end"])))]
pub(crate) struct UpdateArgs {
    pub mirror: String,
    #[arg(long, value_parser = ["both", "out", "in"])]
    pub direction: Option<String>,
    /// 노드별 전송 한도(Mbit/s)
    #[arg(long)]
    pub limit: Option<u32>,
    /// 지금부터 이 시간이 지나면 종료한다.
    #[arg(long, conflicts_with = "no_end")]
    pub hours: Option<u64>,
    /// 종료 시각을 없앤다.
    #[arg(long)]
    pub no_end: bool,
}

/// VM의 (id, `nic`번째 NIC의 MAC)
async fn nic_of(client: &Client, vm: &str, nic: usize) -> anyhow::Result<(String, String)> {
    let got = client.get(&format!("/vms/{}", seg(vm))).await?;
    let mac = got["spec"]["nics"][nic]["mac"]
        .as_str()
        .with_context(|| format!("VM {vm} has no NIC {nic}"))?;
    Ok((cell(&got["id"]), mac.to_owned()))
}

async fn create_body(client: &Client, a: &CreateArgs) -> anyhow::Result<Value> {
    let mut spec = json!({
        "source": scope(client, &a.source).await?,
        "direction": a.direction,
        "limit_mbps": a.limit,
    });
    if let Some(nic) = a.nic {
        let [vm] = a.source.vms.as_slice() else {
            bail!("--nic needs exactly one --vm");
        };
        spec["source_mac"] = json!(nic_of(client, vm, nic).await?.1);
    }
    spec["destination"] = if let Some(vm) = &a.to_vm {
        let (id, mac) = nic_of(client, vm, a.to_nic).await?;
        json!({ "kind": "vm", "vm": id, "mac": mac })
    } else {
        json!({ "kind": "collector", "address": a.collector, "protocol": a.protocol, "id": a.session })
    };
    if let Some(hours) = a.hours {
        spec["until"] = json!(now() + hours * 3600);
    }
    Ok(json!({ "name": a.name, "spec": spec }))
}

fn destination(d: &Value) -> String {
    match d["kind"].as_str() {
        Some("vm") => format!("vm {} {}", cell(&d["vm"]), cell(&d["mac"])),
        _ => format!(
            "{} {} id {}",
            cell(&d["protocol"]),
            cell(&d["address"]),
            cell(&d["id"])
        ),
    }
}

/// 복사하지 못하는 까닭
fn problem(e: &Value) -> String {
    match e["kind"].as_str().unwrap_or_default() {
        "destination_missing" => "the destination VM or its NIC is gone".into(),
        "destination_stopped" => "the destination VM is not running".into(),
        "no_tunnel_address" => "a node has no IPv4 tunnel address".into(),
        _ => cell(&e["message"]),
    }
}

fn state(m: &Value) -> &'static str {
    let mut nodes = m["nodes"].as_array().into_iter().flatten();
    if m["expired"] == json!(true) {
        "expired"
    } else if nodes.any(|n| !n["error"].is_null()) {
        "failed"
    } else {
        "active"
    }
}

fn row(m: &Value) -> Vec<String> {
    let spec = &m["spec"];
    let mut source = scope_cell(&spec["source"]);
    if let Some(mac) = spec["source_mac"].as_str() {
        source = format!("{source} {mac}");
    }
    vec![
        cell(&m["name"]),
        source,
        cell(&spec["direction"]),
        destination(&spec["destination"]),
        cell(&m["nics"]),
        cell(&spec["limit_mbps"]),
        spec["until"]
            .as_i64()
            .map_or_else(|| "-".into(), crate::cli::unix_time),
        state(m).into(),
    ]
}

const HEADERS: &[&str] = &[
    "NAME",
    "SOURCE",
    "DIRECTION",
    "DESTINATION",
    "NICS",
    "MBIT/S",
    "UNTIL",
    "STATE",
];

fn print_one(out: &mut (dyn Write + Send), m: &Value) -> anyhow::Result<()> {
    table(out, HEADERS, &[row(m)])?;
    let list = |key: &str| m[key].as_array().cloned().unwrap_or_default();
    let nodes: Vec<Vec<String>> = list("nodes")
        .iter()
        .map(|n| {
            let error = Some(&n["error"]).filter(|e| !e.is_null());
            vec![
                cell(&n["node"]),
                cell(&n["nics"]),
                error.map_or_else(|| "-".into(), problem),
            ]
        })
        .collect();
    if !nodes.is_empty() {
        writeln!(out)?;
        table(out, &["NODE", "NICS", "PROBLEM"], &nodes)?;
    }
    let skipped: Vec<Vec<String>> = list("skipped")
        .iter()
        .map(|s| {
            let why = match s["reason"].as_str().unwrap_or_default() {
                "destination" => "receives mirrored traffic",
                "collector" => "has the collector's address",
                "managed" => "managed by Orbivisor",
                "nic_limit" => "too many mirrors on this NIC",
                "mirror_limit" => "too many NICs in this mirror",
                _ => "-",
            };
            vec![cell(&s["vm"]), cell(&s["nic"]), why.into()]
        })
        .collect();
    if !skipped.is_empty() {
        writeln!(out)?;
        table(out, &["NOT MIRRORED", "NIC", "REASON"], &skipped)?;
    }
    Ok(())
}

pub(crate) async fn run(
    client: &Client,
    cmd: MirrorCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |m: &str| format!("{PATH}/{}", seg(m));
    let shown = match cmd {
        MirrorCmd::List => {
            let list = items(&client.get(PATH).await?);
            if json_out {
                print_json(out, &Value::Array(list))?;
            } else {
                table(out, HEADERS, &list.iter().map(row).collect::<Vec<_>>())?;
            }
            return Ok(());
        }
        MirrorCmd::Delete { mirror } => {
            client.delete(&path(&mirror)).await?;
            writeln!(out, "port mirror {mirror} deleted")?;
            return Ok(());
        }
        MirrorCmd::Show { mirror } => client.get(&path(&mirror)).await?,
        MirrorCmd::Create(a) => client.post(PATH, &create_body(client, &a).await?).await?,
        MirrorCmd::Update(a) => {
            let got = client.get(&path(&a.mirror)).await?;
            let mut spec = got["spec"].clone();
            if let Some(d) = &a.direction {
                spec["direction"] = json!(d);
            }
            if let Some(limit) = a.limit {
                spec["limit_mbps"] = json!(limit);
            }
            if let Some(hours) = a.hours {
                spec["until"] = json!(now() + hours * 3600);
            } else if a.no_end {
                spec["until"] = Value::Null;
            }
            let body = json!({ "labels": got["labels"], "spec": spec });
            client.put(&path(&a.mirror), &body).await?
        }
    };
    if json_out {
        print_json(out, &shown)?;
        return Ok(());
    }
    print_one(out, &shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mirror_shows_what_is_wrong_and_what_is_left_out() {
        let mut out = Vec::new();
        print_one(
            &mut out,
            &json!({
                "name": "ids", "nics": 3, "expired": false,
                "spec": {
                    "source": { "network": "net1" }, "direction": "both", "limit_mbps": 1000,
                    "destination": { "kind": "collector", "address": "192.0.2.9", "protocol": "gre", "id": 9 },
                },
                "nodes": [
                    { "node": "n1", "nics": 2 },
                    { "node": "n2", "nics": 0, "error": { "kind": "failed", "message": "no device" } },
                ],
                "skipped": [{ "vm": "v9", "nic": 1, "reason": "destination" }],
            }),
        )
        .unwrap();
        let shown = String::from_utf8(out).unwrap();
        for part in [
            "network net1",
            "gre 192.0.2.9 id 9",
            "failed",
            "no device",
            "receives mirrored traffic",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        for (kind, says) in [
            ("destination_missing", "gone"),
            ("destination_stopped", "not running"),
            ("no_tunnel_address", "tunnel address"),
        ] {
            assert!(problem(&json!({ "kind": kind })).contains(says));
        }
    }
}
