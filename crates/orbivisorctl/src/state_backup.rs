//! 클러스터 상태 백업(계획 143-2): `state-backup get|set|key|run|list|download`. 모두 admin(`cluster.admin`).
//! `key`는 봉인 키를 만들거나 돌리고 복구 키를 한 번만 보인다. `download`는 암호화된 파일을 그대로 받아 주인만 읽게(0600) 쓴다.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::Subcommand;
use reqwest::Method;
use serde_json::{Value, json};

use crate::cli::unix_time;
use crate::client::{Client, seg};
use crate::output::{bytes, cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum StateBackupCmd {
    /// 설정과 최근 결과(키는 지문만)
    Get,
    /// 저장소·일정·보존 개수를 설정한다(지정하지 않은 것은 현재 값). 클러스터 외부 저장소(NFS·S3)를 권장한다.
    Set {
        /// 백업 저장소 이름
        #[arg(long)]
        store: Option<String>,
        /// 시각 `HH:MM`(UTC)
        #[arg(long)]
        at: Option<String>,
        /// 요일(mon..sun, 여러 번 — 없으면 매일)
        #[arg(long = "day", value_name = "DAY")]
        days: Vec<String>,
        /// 보존할 파일 수(1–365)
        #[arg(long)]
        keep: Option<u32>,
    },
    /// 봉인 키를 생성하거나 교체한다. 복구 키는 이때 한 번만 표시된다 — 클러스터 외부에 보관한다. 교체하면 이전 파일은 이전 복구 키로만
    /// 복호화할 수 있다.
    Key,
    /// 지금 백업한다(Task를 기다린다).
    Run,
    /// 저장소의 상태 백업 파일(최신순)
    List,
    /// 파일을 암호화된 상태 그대로 다운로드한다(0600).
    Download {
        /// 파일 이름(`YYYYMMDDTHHMMSSZ.osb`)
        name: String,
        /// 저장할 파일(기본: 같은 이름, `-o`는 전역 출력 형식이라 `-O` 사용)
        #[arg(short = 'O', long, value_name = "FILE")]
        out_file: Option<PathBuf>,
    },
}

pub(crate) async fn state_backup(
    client: &Client,
    cmd: StateBackupCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        StateBackupCmd::Get => {
            let view = client.get("/cluster/state-backup").await?;
            write_view(out, &view, json_out)?;
        }
        StateBackupCmd::Set {
            store,
            at,
            days,
            keep,
        } => {
            let now = client.get("/cluster/state-backup").await?;
            let view = client
                .put(
                    "/cluster/state-backup",
                    &set_body(&now, store, at, days, keep),
                )
                .await?;
            write_view(out, &view, json_out)?;
        }
        StateBackupCmd::Key => {
            let k = client.post("/cluster/state-backup/key", &json!({})).await?;
            if json_out {
                print_json(out, &k)?;
            } else {
                writeln!(out, "recovery key:    {}", cell(&k["recovery_key"]))?;
                writeln!(out, "key fingerprint: {}", cell(&k["key_fingerprint"]))?;
                writeln!(
                    out,
                    "Keep the recovery key outside the cluster; it is not shown again. Older state backups open only with the previous recovery key."
                )?;
            }
        }
        StateBackupCmd::Run => {
            let task = client.post("/cluster/state-backup/run", &json!({})).await?;
            let done = client.wait_task(&task).await?;
            if json_out {
                print_json(out, &done)?;
            } else {
                writeln!(out, "state backup: {}", cell(&done["status"]["state"]))?;
            }
        }
        StateBackupCmd::List => {
            let files = client.get("/cluster/state-backup/files").await?;
            if json_out {
                print_json(out, &files)?;
            } else {
                let rows: Vec<Vec<String>> = files
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| {
                        vec![
                            cell(&f["name"]),
                            bytes(&f["size"]),
                            f["created_at"]
                                .as_i64()
                                .map_or_else(|| "-".into(), unix_time),
                            cell(&f["last_log_index"]),
                            cell(&f["orbivisord_version"]),
                        ]
                    })
                    .collect();
                table(
                    out,
                    &["NAME", "SIZE", "CREATED", "LOG INDEX", "VERSION"],
                    &rows,
                )?;
            }
        }
        StateBackupCmd::Download { name, out_file } => {
            let path = out_file.unwrap_or_else(|| PathBuf::from(&name));
            let resp = client
                .request(
                    Method::GET,
                    &format!("/cluster/state-backup/files/{}", seg(&name)),
                )
                .send()
                .await
                .with_context(|| format!("cannot reach {}", client.url("")))?;
            let status = resp.status();
            if !status.is_success() {
                let headers = resp.headers().clone();
                let text = resp.text().await?;
                let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
                return Err(crate::client::failure(status, &headers, &body));
            }
            let data = resp.bytes().await?;
            write_private(&path, &data)
                .with_context(|| format!("cannot write {}", path.display()))?;
            writeln!(out, "wrote {} ({} bytes)", path.display(), data.len())?;
        }
    }
    Ok(())
}

/// `set`의 `PUT` 본문: 주지 않은 것은 지금 설정 그대로
fn set_body(
    now: &Value,
    store: Option<String>,
    at: Option<String>,
    days: Vec<String>,
    keep: Option<u32>,
) -> Value {
    let mut schedule = now["schedule"].clone();
    if let Some(at) = at {
        schedule["at"] = json!(at);
    }
    if !days.is_empty() {
        schedule["days"] = json!(days);
    }
    let mut body = json!({
        "schedule": schedule,
        "keep": keep.map_or_else(|| now["keep"].clone(), |k| json!(k)),
    });
    if let Some(s) = store.or_else(|| now["store"].as_str().map(str::to_string)) {
        body["store"] = json!(s);
    }
    body
}

fn write_view(out: &mut (dyn Write + Send), view: &Value, json_out: bool) -> anyhow::Result<()> {
    if json_out {
        print_json(out, view)?;
        return Ok(());
    }
    let time = |v: &Value| v.as_i64().map_or_else(|| "-".into(), unix_time);
    let days = view["schedule"]["days"]
        .as_array()
        .filter(|d| !d.is_empty())
        .map_or_else(
            || "every day".to_string(),
            |d| d.iter().map(cell).collect::<Vec<_>>().join(","),
        );
    writeln!(out, "store:      {}", cell(&view["store"]))?;
    writeln!(
        out,
        "schedule:   {} UTC, {days}",
        cell(&view["schedule"]["at"])
    )?;
    writeln!(out, "keep:       {}", cell(&view["keep"]))?;
    writeln!(out, "key:        {}", cell(&view["key_fingerprint"]))?;
    let s = &view["status"];
    writeln!(out, "last ok:    {}", time(&s["last_ok"]))?;
    writeln!(out, "last file:  {}", cell(&s["last_file"]))?;
    writeln!(out, "next run:   {}", time(&s["next_run"]))?;
    if !s["last_error"].is_null() {
        writeln!(out, "last error: {}", cell(&s["last_error"]))?;
    }
    Ok(())
}

/// 주인만 읽을 수 있게(0600) 쓴다(이미 있던 파일도).
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::{Reply, fake_api, fake_api_with};

    fn view() -> Value {
        json!({ "store": "s3", "schedule": { "at": "02:30", "days": [] }, "keep": 14,
                "key_fingerprint": "ab:cd", "status": { "last_ok": 1_900_000_000u64 } })
    }

    #[tokio::test]
    async fn set_keeps_what_is_not_given() {
        let (client, seen) = fake_api(|_, _| (200, view())).await;
        let mut out = Vec::new();
        let cmd = StateBackupCmd::Set {
            store: None,
            at: Some("03:00".into()),
            days: vec!["mon".into()],
            keep: None,
        };
        state_backup(&client, cmd, false, &mut out).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[1].method(), "PUT");
        assert_eq!(seen[1].path(), "/api/v1/cluster/state-backup");
        assert_eq!(
            seen[1].body,
            json!({ "store": "s3", "schedule": { "at": "03:00", "days": ["mon"] }, "keep": 14 })
        );
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("key:        ab:cd"), "{text}");
    }

    #[tokio::test]
    async fn run_waits_for_the_task_and_list_prints_files() {
        let task = json!({ "id": "0190d3a0-0000-7000-8000-000000000001",
                           "status": { "state": "succeeded" } });
        let t = task.clone();
        let (client, seen) = fake_api(move |method, path| match (method, path) {
            ("POST", "/api/v1/cluster/state-backup/run") => (202, t.clone()),
            ("GET", "/api/v1/cluster/state-backup/files") => (
                200,
                json!([{ "name": "20261222T023000Z.osb", "size": 2048, "created_at": 1_900_000_000u64,
                         "last_log_index": 42, "orbivisord_version": "0.1.0" }]),
            ),
            _ => (200, t.clone()),
        })
        .await;
        let mut out = Vec::new();
        state_backup(&client, StateBackupCmd::Run, false, &mut out)
            .await
            .unwrap();
        state_backup(&client, StateBackupCmd::List, false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("state backup: succeeded"), "{text}");
        assert!(text.contains("20261222T023000Z.osb"), "{text}");
        assert!(text.contains("42"), "{text}");
        assert_eq!(seen.lock().unwrap()[0].method(), "POST");
    }

    #[tokio::test]
    async fn download_writes_the_file_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (client, _) =
            fake_api_with(|_| Reply::Text(200, "application/octet-stream", "OSB1\nsealed".into()))
                .await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.osb");
        let mut out = Vec::new();
        let cmd = StateBackupCmd::Download {
            name: "20261222T023000Z.osb".into(),
            out_file: Some(path.clone()),
        };
        state_backup(&client, cmd, false, &mut out).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"OSB1\nsealed");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
