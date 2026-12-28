//! `network encryption`(계획 182): 노드 간 암호화의 상태와 켜기·끄기.

use std::io::Write;

use anyhow::bail;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::ask::{Confirm, clean};
use crate::client::Client;
use crate::output::{json as print_json, table};

const PATH: &str = "/cluster/wire-encryption";

#[derive(Debug, Subcommand)]
pub enum WireCmd {
    /// 활성화 여부와 단계, 노드별 상태, 진행을 막는 노드와 사유
    Show,
    /// 노드 사이의 VM 네트워크 터널(Geneve·VXLAN)을 WireGuard로 암호화한다. 노드를 단계별로 전환하므로 VM 통신은 중단되지 않는다.
    Enable {
        /// 변경하지 않고 활성화할 수 있는지만 확인한다.
        #[arg(long)]
        dry_run: bool,
    },
    /// 암호화를 비활성화한다. 노드 간 VM 통신이 다시 평문으로 전송된다.
    Disable {
        /// 확인 없이 진행한다.
        #[arg(long)]
        yes: bool,
    },
}

/// 막는 까닭을 한 줄로
fn reason(v: &Value, name: &dyn Fn(&Value) -> String) -> String {
    let peers = || {
        let ids = v["peers"].as_array().into_iter().flatten();
        ids.map(name).collect::<Vec<_>>().join(", ")
    };
    match v["kind"].as_str().unwrap_or_default() {
        "offline" => "offline".into(),
        "not_reported" => "has not reported yet".into(),
        "unsupported" => match v["cause"].as_str().unwrap_or_default() {
            "fips" => "FIPS mode does not allow WireGuard".into(),
            "no_module" => "no WireGuard kernel module".into(),
            "no_tool" => "no wg command (install wireguard-tools)".into(),
            other => clean(other),
        },
        "behind" => v["error"]
            .as_str()
            .map_or_else(|| "working on it".into(), clean),
        "missing_peers" => format!("waiting for the key of {}", peers()),
        "unreachable" => format!("no WireGuard answer from {} (is UDP 51820 open?)", peers()),
        other => clean(other),
    }
}

fn print_view(out: &mut (dyn Write + Send), v: &Value) -> anyhow::Result<()> {
    let stage = v["stage"].as_str().unwrap_or_default();
    let state = match (v["enabled"] == true, stage) {
        (true, "enforced") => "on",
        (true, _) => "turning on",
        (false, "off") => "off (VM traffic between nodes is not encrypted)",
        (false, _) => "turning off",
    };
    writeln!(out, "Node-to-node encryption: {state}")?;
    if state.starts_with("turning") {
        writeln!(out, "Stage: {}", clean(stage))?;
    }
    let nodes = || v["nodes"].as_array().into_iter().flatten();
    let name = |id: &Value| {
        nodes()
            .find(|n| n["id"] == *id)
            .and_then(|n| n["name"].as_str())
            .or(id.as_str())
            .map_or_else(|| "-".into(), clean)
    };
    let blocked = || v["blocked"].as_array().into_iter().flatten();
    let rows: Vec<Vec<String>> = nodes()
        .map(|n| {
            let report = &n["report"];
            let why = blocked().find(|b| b["node"] == n["id"]);
            vec![
                name(&n["id"]),
                report["stage"].as_str().map_or("-".into(), clean),
                report["underlay_mtu"]
                    .as_u64()
                    .map_or("-".into(), |m| m.to_string()),
                why.map_or("-".into(), |b| reason(&b["reason"], &name)),
            ]
        })
        .collect();
    if !rows.is_empty() {
        table(out, &["NODE", "STAGE", "MTU", "PROBLEM"], &rows)?;
    }
    for w in v["warnings"].as_array().into_iter().flatten() {
        match w["kind"].as_str().unwrap_or_default() {
            "small_mtu" => {
                let ids = w["nodes"].as_array().into_iter().flatten();
                let list: Vec<String> = ids.map(name).collect();
                writeln!(
                    out,
                    "warning: the physical network MTU of {} is below {}; encrypted packets are fragmented and slower",
                    list.join(", "),
                    w["recommended"]
                )?;
            }
            "ca_key_not_locked" => writeln!(
                out,
                "warning: the cluster CA key is not locked, so a compromised node can pose as another one; run \
                 `orbivisorctl cluster ca rotate`"
            )?,
            _ => {}
        }
    }
    Ok(())
}

pub async fn run(
    client: &Client,
    cmd: WireCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
) -> anyhow::Result<()> {
    let view = match cmd {
        WireCmd::Show => client.get(PATH).await?,
        WireCmd::Enable { dry_run } => {
            let query = if dry_run { "?dry_run=true" } else { "" };
            client
                .post(&format!("{PATH}{query}"), &json!({ "enabled": true }))
                .await?
        }
        WireCmd::Disable { yes } => {
            if !yes
                && !confirm(
                    "VM traffic between nodes will be sent in plain text. Turn encryption off?",
                )?
            {
                bail!("nothing was changed");
            }
            client
                .post(PATH, &json!({ "enabled": false, "confirm": "disable" }))
                .await?
        }
    };
    if json_out {
        print_json(out, &view)?;
        return Ok(());
    }
    print_view(out, &view)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(v: Value) -> String {
        let mut out = Vec::new();
        print_view(&mut out, &v).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn the_view_names_the_node_that_holds_it_up() {
        let shown = text(json!({
            "enabled": true, "stage": "keys",
            "nodes": [
                { "id": "1", "name": "n1", "report": { "stage": "keys", "underlay_mtu": 1500 } },
                { "id": "2", "name": "n2" },
            ],
            "blocked": [
                { "node": "1", "reason": { "kind": "unreachable", "peers": ["2"] } },
                { "node": "2", "reason": { "kind": "not_reported" } },
            ],
            "warnings": [
                { "kind": "small_mtu", "nodes": ["1"], "recommended": 1580 },
                { "kind": "ca_key_not_locked" },
            ],
        }));
        for part in [
            "turning on",
            "Stage: keys",
            "no WireGuard answer from n2 (is UDP 51820 open?)",
            "has not reported yet",
            "MTU of n1 is below 1580",
            "CA key is not locked",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        let off = text(
            json!({ "enabled": false, "stage": "off", "nodes": [], "blocked": [], "warnings": [] }),
        );
        assert!(
            off.contains("off (VM traffic between nodes is not encrypted)"),
            "{off}"
        );
    }
}
