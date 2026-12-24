//! `orbivisorctl audit verify`(계획 127-1): 감사 로그 해시 사슬 확인. 서버에 물으면 모든 노드의 결과(`GET /audit/verify`),
//! `--path`면 서버 없이 복사해 둔 감사 로그 파일·디렉터리(SIEM 사본, 노드에서 가져온 `audit.log*`)를 바로 확인한다. 깨진
//! 노드가 있으면 끝 코드 1이다.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, bail};
use orbivisor_types::audit::{AuditNodeVerify, AuditVerifyResponse, AuditVerifyState};
use orbivisor_types::audit_chain::{ChainVerifier, Trust, log_files, verify_files_with};
use reqwest::Method;

use crate::client::Client;
use crate::declarative::Exit;
use crate::output::{json as print_json, table};

/// 서버에 물어 모든 노드의 사슬을 확인한다.
pub(crate) async fn verify(
    client: &Client,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let resp = client
        .send(client.request(Method::GET, "/audit/verify"))
        .await?;
    let parsed: AuditVerifyResponse =
        serde_json::from_value(resp.clone()).context("unexpected /audit/verify response")?;
    if json_out {
        print_json(out, &resp)?;
    } else {
        show(&parsed.nodes, out)?;
    }
    broken_exit(&parsed.nodes)
}

/// 서버 없이 파일(`audit.log*` 하나)이나 디렉터리(그 안의 `audit.log`, `audit.log.N`)를 확인한다.
pub(crate) fn verify_path(
    path: &Path,
    trust: Trust,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let files = if path.is_dir() {
        log_files(path).with_context(|| format!("cannot list {}", path.display()))?
    } else {
        vec![path.to_path_buf()]
    };
    if files.is_empty() {
        bail!("no audit.log files in {}", path.display());
    }
    let mut verifier = ChainVerifier::new(None).with_trust(trust);
    if !path.is_dir() {
        verifier = verifier.partial();
    }
    let report = verify_files_with(&files, verifier)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let nodes = [AuditNodeVerify::from_report(
        path.display().to_string(),
        report,
        None,
        None,
    )];
    if json_out {
        print_json(out, &serde_json::to_value(&nodes[0])?)?;
    } else {
        show(&nodes, out)?;
    }
    broken_exit(&nodes)
}

fn broken_exit(nodes: &[AuditNodeVerify]) -> anyhow::Result<()> {
    let broken: Vec<&str> = nodes
        .iter()
        .filter(|n| n.state == AuditVerifyState::Broken)
        .map(|n| n.node.as_str())
        .collect();
    if broken.is_empty() {
        return Ok(());
    }
    Err(Exit {
        code: 1,
        message: Some(format!(
            "the audit log hash chain is broken on: {}",
            broken.join(", ")
        )),
    }
    .into())
}

fn state(s: AuditVerifyState) -> &'static str {
    match s {
        AuditVerifyState::Ok => "ok",
        AuditVerifyState::Broken => "broken",
        AuditVerifyState::Unsupported => "unsupported",
        AuditVerifyState::Unreachable => "unreachable",
        AuditVerifyState::Disabled => "disabled",
    }
}

/// 노드마다 한 줄, 그 아래 문제
fn show(nodes: &[AuditNodeVerify], out: &mut (dyn Write + Send)) -> anyhow::Result<()> {
    let rows: Vec<Vec<String>> = nodes
        .iter()
        .map(|n| {
            let seq = match (n.first_seq, n.last_seq) {
                (Some(a), Some(b)) => format!("{a}-{b}"),
                _ => "-".into(),
            };
            let mut notes = Vec::new();
            if n.starts_after_rotation {
                notes.push("older entries rotated away".to_string());
            }
            if n.unchained > 0 {
                notes.push(format!("{} entries before the chain", n.unchained));
            }
            if let Some(e) = &n.error {
                notes.push(e.clone());
            }
            vec![
                n.node.clone(),
                state(n.state).into(),
                n.entries.to_string(),
                seq,
                n.anchor
                    .as_ref()
                    .map_or_else(|| "-".into(), |a| a.seq.to_string()),
                n.problem_count.to_string(),
                if notes.is_empty() {
                    "-".into()
                } else {
                    notes.join("; ")
                },
            ]
        })
        .collect();
    table(
        out,
        &[
            "NODE", "STATE", "ENTRIES", "SEQ", "ANCHOR", "PROBLEMS", "NOTE",
        ],
        &rows,
    )?;
    for n in nodes.iter().filter(|n| !n.keys.is_empty()) {
        writeln!(out)?;
        writeln!(out, "{} signing keys:", n.node)?;
        for k in &n.keys {
            let trusted = match k.trusted {
                Some(true) => "trusted",
                Some(false) => "not from this cluster's CA or node",
                None => "not checked against a CA (give --ca)",
            };
            writeln!(
                out,
                "  {} from entry {}: {trusted}",
                k.fingerprint, k.from_seq
            )?;
        }
    }
    for n in nodes.iter().filter(|n| !n.problems.is_empty()) {
        writeln!(out)?;
        writeln!(out, "{}:", n.node)?;
        for p in &n.problems {
            let place = match (&p.file, p.line) {
                (Some(f), Some(l)) => format!("{f}:{l}: "),
                _ => String::new(),
            };
            let kind = serde_json::to_value(p.kind)?;
            writeln!(
                out,
                "  {place}{}: {}",
                kind.as_str().unwrap_or("-"),
                p.message
            )?;
        }
        let more = n.problem_count.saturating_sub(n.problems.len() as u64);
        if more > 0 {
            writeln!(out, "  … and {more} more")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use orbivisor_types::audit::{AuditAuth, AuditEntry};
    use orbivisor_types::audit_chain::seal;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn sealed_lines(n: u64) -> Vec<String> {
        let mut prev = String::new();
        (1..=n)
            .map(|seq| {
                let mut e = AuditEntry {
                    id: Uuid::now_v7(),
                    time: seq,
                    node: "n1".into(),
                    user: Some("alice".into()),
                    user_id: None,
                    role: None,
                    auth: AuditAuth::Session,
                    ip: "10.0.0.1".into(),
                    method: "POST".into(),
                    path: "/vms".into(),
                    action: "POST /vms".into(),
                    target: None,
                    status: 201,
                    duration_ms: 1,
                    detail: None,
                    outcome: None,
                    task: None,
                    folders: Vec::new(),
                    seq: None,
                    prev: None,
                    hash: None,
                };
                let line = seal(&mut e, seq, prev.clone()).unwrap();
                prev = e.hash.unwrap();
                line
            })
            .collect()
    }

    /// 서버 없이 디렉터리·파일을 확인하고, 고친 줄이 있으면 문제를 보이고 끝 코드 1이다.
    #[test]
    fn a_copied_log_is_verified_without_a_server() {
        let tmp = tempfile::tempdir().unwrap();
        let lines = sealed_lines(4);
        let text = |l: &[String]| l.iter().map(|l| format!("{l}\n")).collect::<String>();
        std::fs::write(tmp.path().join("audit.log.1"), text(&lines[..2])).unwrap();
        std::fs::write(tmp.path().join("audit.log"), text(&lines[2..])).unwrap();
        let mut out = Vec::new();
        verify_path(tmp.path(), Trust::default(), false, &mut out).unwrap();
        let shown = String::from_utf8(out).unwrap();
        let dir = tmp.path().display().to_string();
        assert!(shown.starts_with("NODE"), "{shown}");
        assert!(shown.contains(&dir) && shown.contains(" ok "), "{shown}");
        assert!(shown.contains("1-4"), "{shown}");

        // 한 파일만 주면 그 파일만 본다(앞 파일이 없어 회전 뒤로 본다).
        let mut out = Vec::new();
        verify_path(
            &tmp.path().join("audit.log"),
            Trust::default(),
            true,
            &mut out,
        )
        .unwrap();
        // CA를 주면 서명 없는 로그는 문제다(계획 151).
        let signed = Trust {
            required: true,
            ..Trust::default()
        };
        let mut unsigned = Vec::new();
        verify_path(tmp.path(), signed, false, &mut unsigned).unwrap_err();
        let shown = String::from_utf8(unsigned).unwrap();
        assert!(
            shown.contains("unsigned: the log has no signatures"),
            "{shown}"
        );
        let shown: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(shown["state"], "ok");
        assert_eq!(shown["starts_after_rotation"], true);

        let edited = text(&lines[2..]).replacen("alice", "mallory", 1);
        std::fs::write(tmp.path().join("audit.log"), edited).unwrap();
        let mut out = Vec::new();
        let err = verify_path(tmp.path(), Trust::default(), false, &mut out).unwrap_err();
        let exit = err.downcast_ref::<Exit>().unwrap();
        assert_eq!(exit.code, 1);
        let shown = String::from_utf8(out).unwrap();
        assert!(
            shown.contains("audit.log:1: modified: entry 3 does not match its hash"),
            "{shown}"
        );
        let empty = tempfile::tempdir().unwrap();
        let err = verify_path(empty.path(), Trust::default(), false, &mut Vec::new()).unwrap_err();
        assert!(err.to_string().starts_with("no audit.log files"), "{err}");
    }

    /// 서버의 결과를 표로 보이고, 깨진 노드가 있으면 끝 코드 1이다.
    #[tokio::test]
    async fn the_server_result_is_a_table() {
        let (client, seen) = crate::fake_api::fake_api(|_, _| {
            (200, json!({ "nodes": [
                { "node": "node1", "state": "ok", "entries": 120, "first_seq": 1, "last_seq": 120,
                  "unchained": 3, "starts_after_rotation": false,
                  "anchor": { "seq": 118, "hash": "ab", "at": 1, "checked_at": 2 },
                  "problems": [], "problem_count": 0 },
                { "node": "node2", "state": "broken", "entries": 10, "first_seq": 41, "last_seq": 52,
                  "unchained": 0, "starts_after_rotation": true,
                  "problems": [{ "file": "audit.log", "line": 4, "seq": 45, "kind": "missing",
                                 "message": "2 entries missing between entry 44 and entry 47" }],
                  "problem_count": 1 },
                { "node": "node3", "state": "unsupported", "entries": 0, "unchained": 0,
                  "starts_after_rotation": false, "problems": [], "problem_count": 0 }
            ] }))
        })
        .await;
        let mut out = Vec::new();
        let err = verify(&client, false, &mut out).await.unwrap_err();
        assert_eq!(err.downcast_ref::<Exit>().unwrap().code, 1);
        assert_eq!(
            err.to_string(),
            "the audit log hash chain is broken on: node2"
        );
        let lines: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.line.clone())
            .collect();
        assert_eq!(lines, ["GET /api/v1/audit/verify HTTP/1.1"]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NODE   STATE        ENTRIES  SEQ    ANCHOR  PROBLEMS  NOTE\n\
             node1  ok           120      1-120  118     0         3 entries before the chain\n\
             node2  broken       10       41-52  -       1         older entries rotated away\n\
             node3  unsupported  0        -      -       0         -\n\
             \n\
             node2:\n  audit.log:4: missing: 2 entries missing between entry 44 and entry 47\n"
        );
    }
}
