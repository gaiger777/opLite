//! 호스트 신뢰(계획 105 §5): `node trust <node>`(판정·까닭·PCR 표 — `GET /nodes/{key}/trust`), `node trust approve <node>`
//! (이름 확인, `--yes`), `node trust revoke <node>`, `settings host-trust --mode off|audit|enforce [--pcrs 0,1,..] [--force]`
//! (`PATCH /settings`의 `host_trust`), `node list`의 `TRUST` 열(`GET /node-trust` — 모드가 off면 열이 없다).

use std::collections::BTreeMap;
use std::io::{BufRead, Write};

use anyhow::bail;
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::metrics::ms_time;
use crate::output::{cell, json as print_json, table};

/// `node trust`: 노드 하나의 호스트 신뢰, 또는 `approve`·`revoke`
#[derive(Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub(crate) struct NodeTrustArgs {
    #[command(subcommand)]
    pub(crate) cmd: Option<TrustCmd>,
    /// 노드 이름이나 id
    #[arg(required = true)]
    pub(crate) node: Option<String>,
}

#[derive(Subcommand)]
pub(crate) enum TrustCmd {
    /// 노드의 지금 TPM 상태(AK와 PCR 값)를 승인한다(admin). 노드가 최신 challenge에 맞는 quote로 답했어야 한다. 노드 이름을
    /// 다시 쳐서 확인한다(`--yes`면 묻지 않음).
    Approve {
        node: String,
        #[arg(long)]
        yes: bool,
        /// 제조사를 확인하지 못한 TPM(소프트웨어 TPM일 수 있음)임을 알고 승인한다.
        #[arg(long)]
        accept_unverified_tpm: bool,
    },
    /// 노드의 승인을 거둔다(admin) — 판정은 unapproved가 된다.
    Revoke { node: String },
}

/// 호스트 신뢰 모드(`settings host-trust --mode`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum HostTrustModeArg {
    /// 검증하지 않는다.
    Off,
    /// 검증해 경보·점검만 한다.
    Audit,
    /// audit에 더해 신뢰되지 않은 노드는 VM을 새로 받지 않는다.
    Enforce,
}

impl HostTrustModeArg {
    fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Audit => "audit",
            Self::Enforce => "enforce",
        }
    }
}

const PCR_HEADERS: &[&str] = &["PCR", "APPROVED", "CURRENT", "CHANGED"];

pub(crate) async fn node_trust(
    client: &Client,
    args: NodeTrustArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match (args.cmd, args.node) {
        (
            Some(TrustCmd::Approve {
                node,
                yes,
                accept_unverified_tpm,
            }),
            _,
        ) => {
            if !yes {
                use std::io::IsTerminal;
                let stdin = std::io::stdin();
                if !stdin.is_terminal() {
                    bail!(
                        "approving node {node} trusts its current firmware and boot state; pass --yes to confirm it"
                    );
                }
                ask_name(&node, &mut stdin.lock(), err)?;
            }
            let view = client
                .post(
                    &format!("/nodes/{}/trust/approve", seg(&node)),
                    &json!({ "confirm": node, "accept_unverified_tpm": accept_unverified_tpm }),
                )
                .await?;
            write_view(out, &view, json_out)?;
        }
        (Some(TrustCmd::Revoke { node }), _) => {
            client
                .delete(&format!("/nodes/{}/trust/approve", seg(&node)))
                .await?;
            writeln!(out, "node {node}: trust approval revoked")?;
        }
        (None, Some(node)) => {
            let view = client.get(&format!("/nodes/{}/trust", seg(&node))).await?;
            write_view(out, &view, json_out)?;
        }
        (None, None) => bail!("give a node"),
    }
    Ok(())
}

/// 노드 이름을 다시 치게 한다(같지 않으면 그만둔다).
fn ask_name(
    node: &str,
    input: &mut dyn BufRead,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    write!(
        err,
        "Approving trusts node {node}'s current TPM key and PCR values (firmware, boot loader, Secure Boot policy).\n\
         Type the node name to approve it: "
    )?;
    err.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    if answer.trim() != node {
        bail!("cancelled");
    }
    Ok(())
}

/// 판정 줄과 PCR 표(`-o json`이면 답 그대로)
fn write_view(out: &mut (dyn Write + Send), view: &Value, json_out: bool) -> anyhow::Result<()> {
    if json_out {
        print_json(out, view)?;
        return Ok(());
    }
    let time = |v: &Value| v.as_i64().map_or_else(|| "-".into(), ms_time);
    writeln!(out, "node:        {}", cell(&view["node"]))?;
    writeln!(out, "mode:        {}", cell(&view["mode"]))?;
    writeln!(out, "verdict:     {}", cell(&view["verdict"]))?;
    if !view["reason"].is_null() {
        writeln!(out, "reason:      {}", cell(&view["reason"]))?;
    }
    writeln!(out, "checked:     {}", time(&view["checked_at"]))?;
    writeln!(out, "last quote:  {}", time(&view["last_quote_at"]))?;
    writeln!(out, "tpm key:     {}", cell(&view["ak_fingerprint"]))?;
    // 옛 서버는 알리지 않는다(계획 168).
    if let Some(proven) = view["key_proven"].as_bool() {
        let proven = if proven { "yes" } else { "no" };
        writeln!(out, "key in tpm:  {proven}")?;
        match view["tpm_unverified_reason"].as_str() {
            Some(why) => writeln!(out, "tpm maker:   not verified ({why})")?,
            None => writeln!(out, "tpm maker:   verified")?,
        }
    }
    let approved = &view["approved"];
    if approved.is_null() {
        writeln!(out, "approved:    no")?;
    } else {
        writeln!(
            out,
            "approved:    {} by {} (key {})",
            time(&approved["approved_at"]),
            cell(&approved["approved_by"]),
            cell(&approved["ak_fingerprint"])
        )?;
    }
    let rows: Vec<Vec<String>> = view["pcrs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            vec![
                cell(&p["index"]),
                cell(&p["approved"]),
                cell(&p["current"]),
                if p["changed"] == true { "yes" } else { "-" }.into(),
            ]
        })
        .collect();
    if !rows.is_empty() {
        writeln!(out)?;
        table(out, PCR_HEADERS, &rows)?;
    }
    Ok(())
}

/// `settings host-trust`의 `PATCH /settings` 본문. `pcrs`가 비면 지금 값을 둔다.
pub(crate) fn host_trust_body(
    mode: HostTrustModeArg,
    pcrs: &[u8],
    tpm_ca: Option<&str>,
    require_tpm_cert: Option<bool>,
    force: bool,
) -> Value {
    let mut h = json!({ "mode": mode.name() });
    if !pcrs.is_empty() {
        h["pcrs"] = json!(pcrs);
    }
    if let Some(pem) = tpm_ca {
        h["tpm_ca_pem"] = json!(pem);
    }
    if let Some(on) = require_tpm_cert {
        h["require_tpm_cert"] = json!(on);
    }
    if force {
        h["force"] = json!(true);
    }
    json!({ "host_trust": h })
}

/// `settings host-trust`: 바꾸고 무엇이 되는지 알린다.
pub(crate) async fn set_host_trust(
    client: &Client,
    mode: HostTrustModeArg,
    pcrs: &[u8],
    tpm_ca: Option<&str>,
    require_tpm_cert: Option<bool>,
    force: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let settings = client
        .patch(
            "/settings",
            &host_trust_body(mode, pcrs, tpm_ca, require_tpm_cert, force),
        )
        .await?;
    let selected = settings["spec"]["host_trust"]["pcrs"]
        .as_array()
        .map(|p| p.iter().map(cell).collect::<Vec<_>>().join(","))
        .unwrap_or_else(|| "0,1,2,3,4,5,6,7".into());
    writeln!(out, "host trust mode {} (PCRs {selected})", mode.name())?;
    match mode {
        HostTrustModeArg::Off => {}
        HostTrustModeArg::Audit => writeln!(
            out,
            "nodes are checked every 10 minutes; approve each node with `node trust approve <node>`"
        )?,
        HostTrustModeArg::Enforce => writeln!(
            out,
            "nodes that are not trusted take no new VMs (running VMs keep running)"
        )?,
    }
    Ok(())
}

/// `node list`의 `TRUST` 열에 쓸 판정(노드 id → 판정). 모드가 off거나 읽지 못하면(옛 서버, 권한) None — 열을 숨긴다.
pub(crate) async fn trust_column(client: &Client) -> Option<BTreeMap<String, String>> {
    let list = client.get("/node-trust").await.ok()?;
    trust_map(&list)
}

fn trust_map(list: &Value) -> Option<BTreeMap<String, String>> {
    if matches!(list["mode"].as_str(), None | Some("off")) {
        return None;
    }
    Some(
        list["items"]
            .as_array()?
            .iter()
            .filter_map(|i| Some((i["id"].as_str()?.to_string(), cell(&i["verdict"]))))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_trust_bodies() {
        assert_eq!(
            host_trust_body(HostTrustModeArg::Audit, &[], None, None, false),
            json!({ "host_trust": { "mode": "audit" } })
        );
        assert_eq!(
            host_trust_body(HostTrustModeArg::Enforce, &[0, 7, 8], None, None, true),
            json!({ "host_trust": { "mode": "enforce", "pcrs": [0, 7, 8], "force": true } })
        );
        assert_eq!(
            host_trust_body(HostTrustModeArg::Audit, &[], Some("PEM"), Some(true), false),
            json!({ "host_trust": { "mode": "audit", "tpm_ca_pem": "PEM", "require_tpm_cert": true } })
        );
    }

    #[test]
    fn the_name_must_be_typed_again() {
        let mut err = Vec::new();
        assert!(ask_name("svc02", &mut &b"svc02\n"[..], &mut err).is_ok());
        assert!(
            String::from_utf8(err)
                .unwrap()
                .contains("Type the node name")
        );
        assert!(ask_name("svc02", &mut &b"yes\n"[..], &mut Vec::new()).is_err());
    }

    #[test]
    fn the_view_shows_the_verdict_and_pcr_table() {
        let view = json!({
            "node": "svc02", "id": "id-2", "mode": "audit", "verdict": "untrusted",
            "reason": "PCR 4 changed since approval", "checked_at": 1_765_000_000_000i64,
            "changed_pcrs": [4], "ak_fingerprint": "abcd",
            "approved": { "ak_fingerprint": "abcd", "approved_at": 1_765_000_000_000i64, "approved_by": "admin" },
            "pcrs": [
                { "index": 0, "approved": "aa", "current": "aa", "changed": false },
                { "index": 4, "approved": "bb", "current": "cc", "changed": true }
            ]
        });
        let mut out = Vec::new();
        write_view(&mut out, &view, false).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("verdict:     untrusted"), "{text}");
        assert!(
            text.contains("reason:      PCR 4 changed since approval"),
            "{text}"
        );
        assert!(
            text.contains("approved:    2025-12-06T05:46:40Z by admin (key abcd)"),
            "{text}"
        );
        assert!(text.contains("PCR"), "{text}");
        let row4 = text.lines().find(|l| l.starts_with("4 ")).unwrap();
        assert!(
            row4.contains("bb") && row4.contains("cc") && row4.ends_with("yes"),
            "{text}"
        );
    }

    #[test]
    fn the_trust_column_is_hidden_when_off() {
        assert_eq!(trust_map(&json!({ "mode": "off", "items": [] })), None);
        assert_eq!(trust_map(&json!({ "items": [] })), None);
        let map = trust_map(&json!({ "mode": "audit", "items": [
            { "id": "id-1", "verdict": "trusted" }, { "id": "id-2", "verdict": "unapproved" } ] }))
        .unwrap();
        assert_eq!(map["id-1"], "trusted");
        assert_eq!(map["id-2"], "unapproved");
    }
}
