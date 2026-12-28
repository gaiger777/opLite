//! `cluster secrets`(계획 172): 저장된 비밀 잠그기의 상태·켜기·키 교체와, 노드가 읽을 수 있는 비밀의 이름. 키와 비밀 값은 서버가 주지
//! 않는다.

use std::io::Write;

use anyhow::bail;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::ask::{Confirm, clean};
use crate::client::Client;
use crate::output::{json as print_json, table};

/// 켜거나 바꾼 뒤에도 남는 것
const OLD_COPIES: &str = "Older copies still hold the old values: state backups made before this, \
`cluster.redb.before-*` files on the nodes, and disks that left the cluster. Only changing the passwords and tokens \
themselves makes those copies useless (`orbivisorctl cluster secrets exposure` lists them).";

#[derive(Debug, Subcommand)]
pub enum SecretsCmd {
    /// 활성화 여부, 남은 작업, 키가 없거나 키 파일을 TPM으로 봉인하지 않은 노드
    Status,
    /// 저장된 비밀 봉인을 활성화한다. 모든 노드가 키를 공유한 뒤에 자동으로 봉인한다. 활성화한 뒤에는 이 기능이 없는 이전 버전으로
    /// 롤백할 수 없다.
    Seal {
        /// 확인 없이 진행한다.
        #[arg(long)]
        yes: bool,
    },
    /// 봉인 키를 새 키로 교체한다. 노드를 제거한 뒤에 사용한다.
    Rotate {
        /// 확인 없이 진행한다.
        #[arg(long)]
        yes: bool,
    },
    /// 저장된 비밀의 이름(값 없음). 위트니스가 아닌 노드는 모두 이 비밀을 읽을 수 있다: 노드가 침해되었거나 제거되었으면 이 비밀번호와
    /// 토큰을 변경한다.
    Exposure,
}

fn names(v: &Value) -> String {
    let list: Vec<String> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str().map(clean))
        .collect();
    list.join(", ")
}

fn print_status(out: &mut (dyn Write + Send), v: &Value) -> anyhow::Result<()> {
    let state = match (v["current"].as_str(), v["next"].as_str()) {
        (None, None) => {
            "off (every node, the witness included, keeps passwords and keys as plain text)"
        }
        (None, Some(_)) => "turning on: the nodes are getting the key",
        (Some(_), None) => "on",
        (Some(_), Some(_)) => "on; the nodes are getting a new key",
    };
    writeln!(out, "Sealing of stored secrets: {state}")?;
    if v["next_lost"] == true {
        let again = if v["current"].is_null() {
            "seal"
        } else {
            "rotate"
        };
        writeln!(
            out,
            "No online node has the new key. If the node that made it is lost, run `orbivisorctl cluster secrets {again}` \
             again to make another one"
        )?;
    }
    if let Some(id) = v["current"].as_str() {
        writeln!(out, "Key: {}", clean(id))?;
    }
    for (key, label) in [
        ("plain_records", "Records still in plain text"),
        ("old_key_records", "Records still sealed with an old key"),
    ] {
        if v[key].as_u64().unwrap_or(0) > 0 {
            writeln!(out, "{label}: {}", v[key])?;
        }
    }
    for (key, label) in [
        ("nodes_without_key", "Nodes without the key yet"),
        (
            "nodes_without_tpm",
            "Nodes that keep the key in a plain file (no TPM, or no other copy of the key yet)",
        ),
        ("retired", "Old keys not deleted yet (kept for an hour)"),
    ] {
        let list = names(&v[key]);
        if !list.is_empty() {
            writeln!(out, "{label}: {list}")?;
        }
    }
    Ok(())
}

pub async fn run(
    client: &Client,
    cmd: SecretsCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
) -> anyhow::Result<()> {
    let (action, yes, question) = match cmd {
        SecretsCmd::Status => {
            let view = client.get("/cluster/secrets").await?;
            if json_out {
                print_json(out, &view)?;
            } else {
                print_status(out, &view)?;
            }
            return Ok(());
        }
        SecretsCmd::Exposure => {
            let list = client.get("/cluster/secrets/exposure").await?;
            if json_out {
                print_json(out, &list)?;
                return Ok(());
            }
            let rows: Vec<Vec<String>> = list
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| {
                    ["kind", "name", "field"]
                        .map(|k| clean(s[k].as_str().unwrap_or("-")))
                        .to_vec()
                })
                .collect();
            table(out, &["KIND", "NAME", "FIELD"], &rows)?;
            return Ok(());
        }
        SecretsCmd::Seal { yes } => {
            // 노드를 모두 잃으면 키도 없다: 상태 백업에만 키의 사본이 있다.
            let backup = client.get("/cluster/state-backup").await?;
            let warning = if backup["status"]["last_ok"].is_null() {
                "WARNING: there is no state backup. If every node is lost, the sealed passwords and keys are lost too; \
                 a state backup made after this keeps the key.\n"
            } else {
                ""
            };
            let question = format!(
                "{warning}After this the cluster cannot go back to an Orbivisor version without this feature. \
                 Seal the stored secrets?"
            );
            ("seal", yes, question)
        }
        SecretsCmd::Rotate { yes } => (
            "rotate",
            yes,
            "Replace the key of the stored secrets? The old key file is deleted on every node after an hour."
                .to_string(),
        ),
    };
    if !yes && !confirm(&question)? {
        bail!("nothing was changed");
    }
    let view = client
        .post(&format!("/cluster/secrets/{action}"), &json!({}))
        .await?;
    if json_out {
        print_json(out, &view)?;
        return Ok(());
    }
    print_status(out, &view)?;
    writeln!(out, "\n{OLD_COPIES}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(v: Value) -> String {
        let mut out = Vec::new();
        print_status(&mut out, &v).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn status_names_what_is_left() {
        let off = json!({ "sealed": false, "plain_records": 3, "old_key_records": 0, "retired": [],
            "nodes_without_key": [], "nodes_without_tpm": [] });
        let text = status(off);
        assert!(text.contains("off (every node"), "{text}");
        assert!(text.contains("plain text: 3"), "{text}");
        let busy = json!({ "sealed": true, "current": "kek-a", "next": "kek-b", "plain_records": 0,
            "old_key_records": 2, "retired": ["kek-z"], "nodes_without_key": ["n2\u{1b}[2J"], "nodes_without_tpm": ["n1"] });
        let text = status(busy);
        for want in [
            "getting a new key",
            "Key: kek-a",
            "an old key: 2",
            "without the key yet: n2\n",
            "plain file",
            "kek-z",
        ] {
            assert!(text.contains(want), "{want}: {text}");
        }
    }
}
