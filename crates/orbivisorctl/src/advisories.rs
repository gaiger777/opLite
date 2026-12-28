//! 취약점 권고 파일(계획 143-5b): `advisories import <json> <sig>|list|findings`. 서명 파일은 `scripts/advisories-sign.sh`가 만든
//! 64바이트 그대로이거나 그 16진 글이다.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Context;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::client::Client;
use crate::output::{cell, json as print_json, table};

#[derive(Debug, Subcommand)]
pub(crate) enum AdvisoriesCmd {
    /// 서명된 권고 파일을 가져온다(이전 파일을 교체한다). 서명은 릴리스 키로 검증한다.
    Import {
        /// `advisories.json`
        json: PathBuf,
        /// `advisories.json.sig`(Ed25519 64바이트 또는 그 16진)
        signature: PathBuf,
    },
    /// 마지막으로 가져온 권고 파일(가져온 시각·항목 수)과 이 노드에 검증 키가 있는지 여부
    List,
    /// 노드마다 알려진 취약점에 해당하는 구성 요소
    Findings,
}

/// 서명 파일: 64바이트면 16진으로, 아니면 글(16진)을 그대로
pub(crate) fn signature_hex(bytes: &[u8]) -> anyhow::Result<String> {
    if bytes.len() == 64 {
        return Ok(hex::encode(bytes));
    }
    let text = std::str::from_utf8(bytes)
        .ok()
        .map(str::trim)
        .filter(|t| t.len() == 128 && t.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("the signature file must hold a 64-byte Ed25519 signature or its hex")?;
    Ok(text.to_ascii_lowercase())
}

fn summary_lines(s: &Value) -> Vec<String> {
    let mut lines = vec![match s["imported_at"].as_u64() {
        Some(at) => format!(
            "imported: {} ({} advisories)",
            orbivisor_types::subscription::date(at),
            cell(&s["count"])
        ),
        None => "imported: never".into(),
    }];
    if s["key"] != true {
        lines.push(
            "warning: this node has no advisory public key; set [security] advisory_public_key to import"
                .into(),
        );
    }
    lines
}

fn finding_rows(f: &Value) -> Vec<Vec<String>> {
    f["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            vec![
                cell(&i["node"]),
                cell(&i["component"]),
                cell(&i["current"]),
                i["fixed"].as_str().unwrap_or("-").to_string(),
                cell(&i["id"]),
                cell(&i["severity"]),
            ]
        })
        .collect()
}

pub(crate) async fn advisories(
    client: &Client,
    cmd: AdvisoriesCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        AdvisoriesCmd::Import { json, signature } => {
            let text = std::fs::read_to_string(&json)
                .with_context(|| format!("cannot read {}", json.display()))?;
            let sig = std::fs::read(&signature)
                .with_context(|| format!("cannot read {}", signature.display()))?;
            let s = client
                .post(
                    "/advisories",
                    &json!({ "json": text, "signature": signature_hex(&sig)? }),
                )
                .await?;
            print_summary(out, json_out, &s)?;
        }
        AdvisoriesCmd::List => {
            let s = client.get("/advisories").await?;
            print_summary(out, json_out, &s)?;
        }
        AdvisoriesCmd::Findings => {
            let f = client.get("/advisories/findings").await?;
            if json_out {
                print_json(out, &f)?;
            } else if f["imported_at"].is_null() {
                writeln!(out, "no advisory file imported")?;
            } else {
                table(
                    out,
                    &["NODE", "COMPONENT", "VERSION", "FIXED", "ID", "SEVERITY"],
                    &finding_rows(&f),
                )?;
            }
        }
    }
    Ok(())
}

fn print_summary(out: &mut (dyn Write + Send), json_out: bool, s: &Value) -> anyhow::Result<()> {
    if json_out {
        print_json(out, s)?;
    } else {
        for line in summary_lines(s) {
            writeln!(out, "{line}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_raw_or_hex_signatures() {
        let raw = [0xabu8; 64];
        assert_eq!(signature_hex(&raw).unwrap(), "ab".repeat(64));
        assert_eq!(
            signature_hex(format!("{}\n", "AB".repeat(64)).as_bytes()).unwrap(),
            "ab".repeat(64)
        );
        assert!(signature_hex(b"short").is_err());
    }

    #[test]
    fn summary_and_rows() {
        assert_eq!(
            summary_lines(&json!({ "key": true, "count": 0 })),
            ["imported: never"]
        );
        let lines = summary_lines(&json!({ "key": false, "imported_at": 0, "count": 3 }));
        assert!(lines[0].ends_with("(3 advisories)"));
        assert!(lines[1].contains("advisory_public_key"));
        let rows = finding_rows(&json!({ "items": [
            { "node": "n1", "component": "qemu", "current": "9.2.0", "fixed": "9.2.3", "id": "CVE-1", "severity": "high" },
            { "node": "n1", "component": "kernel", "current": "6.1", "id": "CVE-2", "severity": "low" }
        ] }));
        assert_eq!(rows[0], ["n1", "qemu", "9.2.0", "9.2.3", "CVE-1", "high"]);
        assert_eq!(rows[1][3], "-");
    }
}
