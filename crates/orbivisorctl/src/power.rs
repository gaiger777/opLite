//! 노드 전원 관리(계획 93-5): `node power-settings get|set|delete`(깨우기 방법·DPM 넣기/빼기·대기 전력), `node standby`(판정·
//! `--dry-run` 미리 보기), `node wake`(`--all`), `node power-test`. 93-1의 `node power`(전력 값)와 겹치지 않게 설정은 `power-settings`다.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Context;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json};

/// `node power-settings`
#[derive(Subcommand)]
pub(crate) enum PowerSettingsCmd {
    /// 설정과 단계를 표시한다.
    Get { node: String },
    /// 설정 전체를 교체한다(admin). 파일은 `{"wake": [...], "dpm": "auto|exclude", "standby_w": W}` JSON(`-`면 표준 입력,
    /// `get --json`의 출력도 가능 — 그 `spec`을 사용하고 `revision`으로 `If-Match`).
    Set {
        node: String,
        #[arg(short = 'f', long = "file", value_name = "FILE")]
        file: PathBuf,
    },
    /// 설정을 삭제한다(admin, 대기·깨우는 중이 아닐 때).
    Delete { node: String },
}

fn read_file(path: &PathBuf) -> anyhow::Result<Value> {
    let text = if path.as_os_str() == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut s)
            .context("cannot read standard input")?;
        s
    } else {
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?
    };
    serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))
}

/// 깨우기 방법 한 줄(`wol 52:54:00:00:00:02 (eno1)`·`bmc`·`command`)
fn method_text(m: &Value) -> String {
    match m["kind"].as_str() {
        Some("wol") => match m["iface"].as_str() {
            Some(iface) => format!("wol {} ({iface})", cell(&m["mac"])),
            None => format!("wol {}", cell(&m["mac"])),
        },
        _ => cell(&m["kind"]),
    }
}

pub(crate) async fn power_settings(
    client: &Client,
    cmd: PowerSettingsCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        PowerSettingsCmd::Get { node } => {
            let view = client
                .get(&format!("/nodes/{}/power-settings", seg(&node)))
                .await?;
            if json_out {
                print_json(out, &view)?;
                return Ok(());
            }
            let spec = &view["spec"];
            let status = &view["status"];
            writeln!(out, "node {node}: {}", cell(&status["phase"]))?;
            let wake: Vec<String> = spec["wake"]
                .as_array()
                .map(|a| a.iter().map(method_text).collect())
                .unwrap_or_default();
            writeln!(out, "wake: {}", wake.join(", "))?;
            writeln!(out, "dpm: {}", spec["dpm"].as_str().unwrap_or("auto"))?;
            if let Some(w) = spec["standby_w"].as_f64() {
                writeln!(out, "standby: {w} W")?;
            }
            match status.get("wake_verified") {
                Some(v) => writeln!(
                    out,
                    "wake verified: {} in {} s",
                    cell(&v["method"]),
                    cell(&v["secs"])
                )?,
                None => writeln!(out, "wake verified: no (run node power-test)")?,
            }
            if let Some(e) = status["last_error"].as_str() {
                writeln!(out, "last error: {e}")?;
            }
        }
        PowerSettingsCmd::Set { node, file } => {
            let file = read_file(&file)?;
            let spec = file.get("spec").cloned().unwrap_or_else(|| file.clone());
            let mut r = client
                .request(
                    reqwest::Method::PUT,
                    &format!("/nodes/{}/power-settings", seg(&node)),
                )
                .json(&spec);
            if let Some(revision) = file.get("revision").filter(|r| !r.is_null()) {
                r = r.header(reqwest::header::IF_MATCH, cell(revision));
            }
            let view = client.send(r).await?;
            let n = view["spec"]["wake"].as_array().map_or(0, Vec::len);
            writeln!(out, "node {node}: power settings set ({n} wake methods)")?;
        }
        PowerSettingsCmd::Delete { node } => {
            client
                .delete(&format!("/nodes/{}/power-settings", seg(&node)))
                .await?;
            writeln!(out, "node {node}: power settings removed")?;
        }
    }
    Ok(())
}

/// `node standby`: 대기에 넣거나(`--dry-run`이면 판정과 미리 보기만)
pub(crate) async fn standby(
    client: &Client,
    node: &str,
    dry_run: bool,
    ignore_limits: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = format!(
        "/nodes/{}/standby?dry_run={dry_run}&ignore_limits={ignore_limits}",
        seg(node)
    );
    let body = client.post(&path, &json!({})).await?;
    if json_out {
        print_json(out, &body)?;
    } else if dry_run {
        let plan = &body["plan"];
        writeln!(
            out,
            "node {node}: can go to standby ({} VM moves)",
            cell(&plan["moves"])
        )?;
        for note in plan["reasons"].as_array().into_iter().flatten() {
            writeln!(out, "note: {}", note.as_str().unwrap_or_default())?;
        }
    } else {
        writeln!(
            out,
            "node {node}: evacuating before standby (task {})",
            cell(&body["id"])
        )?;
    }
    Ok(())
}

/// `node wake`·`node power-test`
pub(crate) async fn wake(
    client: &Client,
    node: &str,
    test_after: Option<Option<u32>>,
    ignore_limits: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = match test_after {
        None => format!("/nodes/{}/wake", seg(node)),
        Some(after) => {
            let mut p = format!(
                "/nodes/{}/power-test?ignore_limits={ignore_limits}",
                seg(node)
            );
            if let Some(secs) = after {
                p.push_str(&format!("&wake_after_secs={secs}"));
            }
            p
        }
    };
    let task = client.post(&path, &json!({})).await?;
    if json_out {
        print_json(out, &task)?;
    } else if test_after.is_some() {
        writeln!(
            out,
            "node {node}: power test started — standby, then wake (task {})",
            cell(&task["id"])
        )?;
    } else if task["status"]["state"] == "failed" {
        writeln!(
            out,
            "node {node}: wake attempt failed: {}; trying the next method",
            cell(&task["status"]["error"])
        )?;
    } else {
        writeln!(out, "node {node}: waking (task {})", cell(&task["id"]))?;
    }
    Ok(())
}

/// `node wake --all`: 대기(`standby`)·깨우기 실패(`wake_failed`) 노드(`GET /dpm`, 이름 순)를 모두 깨운다
pub(crate) async fn wake_all(
    client: &Client,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let status = client.get("/dpm").await?;
    let names: Vec<&str> = status["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| matches!(n["phase"].as_str(), Some("standby" | "wake_failed")))
        .filter_map(|n| n["name"].as_str())
        .collect();
    if json_out {
        let mut tasks = Vec::new();
        for name in names {
            let path = format!("/nodes/{}/wake", seg(name));
            tasks.push(
                client
                    .post(&path, &json!({}))
                    .await
                    .with_context(|| format!("node {name}"))?,
            );
        }
        print_json(out, &Value::Array(tasks))?;
        return Ok(());
    }
    if names.is_empty() {
        writeln!(out, "no node is in standby")?;
    }
    for name in names {
        wake(client, name, None, false, false, out)
            .await
            .with_context(|| format!("node {name}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::fake_api;

    #[tokio::test]
    async fn settings_show_the_methods_and_set_sends_the_spec() {
        let view = json!({ "node": "svc02", "revision": 4,
            "spec": { "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:02", "iface": "eno1" }, { "kind": "bmc" }], "standby_w": 6.5 },
            "status": { "phase": "standby", "wake_verified": { "method": "wol", "at": 1, "secs": 95 } } });
        let reply = view.clone();
        let (client, seen) = fake_api(move |_, _| (200, reply.clone())).await;
        let mut out = Vec::new();
        power_settings(
            &client,
            PowerSettingsCmd::Get {
                node: "svc02".into(),
            },
            false,
            &mut out,
        )
        .await
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "node svc02: standby\nwake: wol 52:54:00:00:00:02 (eno1), bmc\ndpm: auto\nstandby: 6.5 W\nwake verified: wol in 95 s\n"
        );
        // `get --json`의 출력을 그대로 다시 두면 spec과 revision
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.json");
        std::fs::write(&file, view.to_string()).unwrap();
        let mut out = Vec::new();
        power_settings(
            &client,
            PowerSettingsCmd::Set {
                node: "svc02".into(),
                file,
            },
            false,
            &mut out,
        )
        .await
        .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen[1].line,
            "PUT /api/v1/nodes/svc02/power-settings HTTP/1.1"
        );
        assert_eq!(seen[1].body, view["spec"]);
        assert_eq!(seen[1].if_match.as_deref(), Some("4"));
    }

    /// `node wake --all`: `GET /dpm`의 대기·깨우기 실패 노드마다 깨우기(다른 단계는 건드리지 않음)
    #[tokio::test]
    async fn wake_all_wakes_every_standby_node() {
        let (client, seen) = fake_api(|method, _| {
            if method == "GET" {
                (
                    200,
                    json!({ "settings": {}, "standby": 2, "saved_wh": 0, "nodes": [
                    { "node": "n2", "name": "svc02", "phase": "standby" },
                    { "node": "n3", "name": "svc03", "phase": "active" },
                    { "node": "n4", "name": "svc04", "phase": "wake_failed" },
                ] }),
                )
            } else {
                (202, json!({ "id": "t1", "status": { "state": "pending" } }))
            }
        })
        .await;
        let mut out = Vec::new();
        wake_all(&client, false, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node svc02: waking (task t1)\nnode svc04: waking (task t1)\n"
        );
        let paths: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.path().to_string())
            .collect();
        assert_eq!(
            paths,
            [
                "/api/v1/dpm",
                "/api/v1/nodes/svc02/wake",
                "/api/v1/nodes/svc04/wake"
            ]
        );

        let (client, _) = fake_api(|_, _| {
            (
                200,
                json!({ "settings": {}, "standby": 0, "saved_wh": 0, "nodes": [] }),
            )
        })
        .await;
        let mut out = Vec::new();
        wake_all(&client, false, &mut out).await.unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "no node is in standby\n");
    }

    #[tokio::test]
    async fn standby_wake_and_test_post_their_queries() {
        let (client, seen) = fake_api(|_, path| {
            if path.contains("dry_run=true") {
                (200, json!({ "node": "svc02", "plan": { "node": "x", "moves": 3, "reasons": ["sdn gateway moves"] } }))
            } else {
                (202, json!({ "id": "t1", "status": { "state": "pending" } }))
            }
        })
        .await;
        let mut out = Vec::new();
        standby(&client, "svc02", true, false, false, &mut out)
            .await
            .unwrap();
        standby(&client, "svc02", false, true, false, &mut out)
            .await
            .unwrap();
        wake(&client, "svc02", None, false, false, &mut out)
            .await
            .unwrap();
        wake(&client, "svc02", Some(Some(30)), false, false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with(
                "node svc02: can go to standby (3 VM moves)\nnote: sdn gateway moves\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("evacuating before standby (task t1)"),
            "{text}"
        );
        assert!(text.contains("waking (task t1)"), "{text}");
        let paths: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.path().to_string())
            .collect();
        assert_eq!(
            paths,
            [
                "/api/v1/nodes/svc02/standby?dry_run=true&ignore_limits=false",
                "/api/v1/nodes/svc02/standby?dry_run=false&ignore_limits=true",
                "/api/v1/nodes/svc02/wake",
                "/api/v1/nodes/svc02/power-test?ignore_limits=false&wake_after_secs=30",
            ]
        );
    }
}
