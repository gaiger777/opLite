//! 공유 폴더(계획 194 2부): `share …`와 `vm share list|add|remove`.

use std::io::Write;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use orbivisor_types::share::{ShareOwner, ShareSnapshots, SharedFolder, VmShare};
use serde_json::{Value, json};

use crate::access::resolve_folder;
use crate::cli::{parse_size, put_spec, spec_update};
use crate::client::{Client, seg};
use crate::output::{bytes, cell, json as print_json, table};

/// `share`
#[derive(Debug, Subcommand)]
pub(crate) enum ShareCmd {
    /// 공유 폴더 목록
    List,
    /// 공유 폴더 하나(JSON)
    Get { share: String },
    /// CephFS나 NFS 풀에 공유 폴더를 생성한다.
    Create {
        name: String,
        #[arg(long)]
        pool: String,
        #[command(flatten)]
        limits: LimitArgs,
        /// 스토리지 폴더(기본: 루트)
        #[arg(long)]
        folder: Option<String>,
    },
    /// 크기 제한이나 스냅샷 일정을 수정한다.
    Set {
        share: String,
        #[command(flatten)]
        limits: LimitArgs,
        /// 크기 제한을 해제한다.
        #[arg(long, conflicts_with = "quota")]
        no_quota: bool,
        /// 스냅샷 일정을 끈다. 이미 생성된 스냅샷은 유지된다.
        #[arg(long, conflicts_with = "snapshot_every")]
        no_snapshots: bool,
    },
    /// 공유 폴더와 그 안의 파일, 스냅샷을 모두 삭제한다.
    Delete {
        share: String,
        /// 삭제를 확인한다.
        #[arg(long)]
        yes: bool,
    },
    /// 공유 폴더의 스냅샷
    Snapshot {
        #[command(subcommand)]
        cmd: ShareSnapshotCmd,
    },
}

/// 크기 제한과 스냅샷 일정. Orbivisor가 관리하는 CephFS에서만 사용할 수 있다.
#[derive(Debug, Args)]
pub(crate) struct LimitArgs {
    /// 크기 제한. 단위 K, M, G, T(1024 배수)
    #[arg(long, value_parser = parse_size)]
    quota: Option<u64>,
    /// 스냅샷 간격(시간, 1~168)
    #[arg(long, value_name = "HOURS", requires = "snapshot_keep")]
    snapshot_every: Option<u16>,
    /// 일정이 생성한 스냅샷을 유지할 개수(1~99)
    #[arg(long, value_name = "N", requires = "snapshot_every")]
    snapshot_keep: Option<u16>,
}

impl LimitArgs {
    fn snapshots(&self) -> Option<ShareSnapshots> {
        let every_hours = self.snapshot_every?;
        let keep = self.snapshot_keep?;
        Some(ShareSnapshots { every_hours, keep })
    }
}

/// `share snapshot`
#[derive(Debug, Subcommand)]
pub(crate) enum ShareSnapshotCmd {
    List { share: String },
    Create { share: String, name: String },
    Delete { share: String, name: String },
}

/// `vm share`
#[derive(Debug, Subcommand)]
pub(crate) enum VmShareCmd {
    /// VM의 공유 폴더
    List { vm: String },
    /// VM에 공유 폴더를 추가한다. 실행 중인 VM은 종료한 뒤 다시 시작하면 적용된다.
    Add {
        vm: String,
        share: String,
        /// 게스트에서 마운트할 때 사용하는 이름(기본: 공유 폴더 이름)
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        read_only: bool,
        /// 모든 파일을 이 UID:GID의 소유로 표시한다(NFS 풀은 기본 0:0).
        #[arg(long, value_name = "UID:GID", value_parser = parse_owner)]
        owner: Option<ShareOwner>,
    },
    /// VM에서 공유 폴더를 제거한다. 파일은 유지된다.
    Remove { vm: String, share: String },
}

fn parse_owner(s: &str) -> Result<ShareOwner, String> {
    let ids = s.split_once(':').and_then(|(uid, gid)| {
        let (uid, gid) = (uid.parse().ok()?, gid.parse().ok()?);
        Some(ShareOwner { uid, gid })
    });
    ids.ok_or_else(|| "use UID:GID, such as 1000:1000".into())
}

fn owner(o: ShareOwner) -> String {
    format!("{}:{}", o.uid, o.gid)
}

fn typed<T: serde::de::DeserializeOwned>(v: &Value) -> anyhow::Result<T> {
    serde_json::from_value(v.clone()).context("unexpected shared folder in the API reply")
}

fn path(share: &str) -> String {
    format!("/shares/{}", seg(share))
}

fn state(s: &SharedFolder) -> String {
    match (&s.status.error, s.status.deleting, s.status.ready) {
        (Some(e), ..) => format!("error: {e}"),
        (_, true, _) => "deleting".into(),
        (_, _, true) => "ready".into(),
        _ => "creating".into(),
    }
}

/// `share`
pub(crate) async fn share(
    client: &Client,
    cmd: ShareCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        ShareCmd::List => {
            let list = client.get("/shares").await?;
            if json_out {
                print_json(out, &list)?;
                return Ok(());
            }
            let shares: Vec<SharedFolder> = typed(&list["items"])?;
            let size = |n: Option<u64>| n.map_or("-".into(), |n| bytes(&n.into()));
            let rows: Vec<Vec<String>> = shares
                .iter()
                .map(|s| {
                    vec![
                        s.name.clone(),
                        s.spec.pool.clone(),
                        size(s.status.used_bytes),
                        size(s.spec.quota_bytes),
                        s.status.snapshots.len().to_string(),
                        state(s),
                    ]
                })
                .collect();
            let head = ["NAME", "POOL", "USED", "LIMIT", "SNAPSHOTS", "STATE"];
            table(out, &head, &rows)?;
        }
        ShareCmd::Get { share } => print_json(out, &client.get(&path(&share)).await?)?,
        ShareCmd::Create {
            name,
            pool,
            limits,
            folder,
        } => {
            let mut spec = json!({ "pool": pool });
            if let Some(quota) = limits.quota {
                spec["quota_bytes"] = json!(quota);
            }
            if let Some(plan) = limits.snapshots() {
                spec["snapshots"] = json!(plan);
            }
            if let Some(folder) = folder {
                spec["folder"] = json!(resolve_folder(client, "storage", &folder).await?);
            }
            let body = json!({ "name": name, "spec": spec });
            let task = client.post("/shares", &body).await?;
            client.wait_task(&task).await?;
            writeln!(out, "shared folder {name} created")?;
        }
        ShareCmd::Set {
            share,
            limits,
            no_quota,
            no_snapshots,
        } => {
            let mut body = json!({});
            if limits.quota.is_some() || no_quota {
                body["quota_bytes"] = json!(limits.quota);
            }
            if limits.snapshot_every.is_some() || no_snapshots {
                body["snapshots"] = json!(limits.snapshots());
            }
            if body == json!({}) {
                bail!("give --quota, --no-quota, --snapshot-every or --no-snapshots");
            }
            let task = client.patch(&path(&share), &body).await?;
            client.wait_task(&task).await?;
            writeln!(out, "shared folder {share} updated")?;
        }
        ShareCmd::Delete { share, yes } => {
            if !yes {
                bail!("this deletes every file in shared folder {share}; add --yes to go on");
            }
            let task = client.delete(&path(&share)).await?;
            client.wait_task(&task).await?;
            writeln!(out, "shared folder {share} deleted")?;
        }
        ShareCmd::Snapshot { cmd } => snapshot(client, cmd, json_out, out).await?,
    }
    Ok(())
}

async fn snapshot(
    client: &Client,
    cmd: ShareSnapshotCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        ShareSnapshotCmd::List { share } => {
            let s: SharedFolder = typed(&client.get(&path(&share)).await?)?;
            if json_out {
                print_json(out, &json!(s.status.snapshots))?;
                return Ok(());
            }
            let rows: Vec<Vec<String>> = s
                .status
                .snapshots
                .iter()
                .map(|s| {
                    let by = if s.scheduled { "schedule" } else { "user" };
                    vec![s.name.clone(), cell(&json!(s.created_at)), by.into()]
                })
                .collect();
            table(out, &["NAME", "CREATED", "BY"], &rows)?;
        }
        ShareSnapshotCmd::Create { share, name } => {
            let at = format!("{}/snapshots", path(&share));
            let task = client.post(&at, &json!({ "name": name })).await?;
            client.wait_task(&task).await?;
            writeln!(out, "snapshot {name} of shared folder {share} created")?;
        }
        ShareSnapshotCmd::Delete { share, name } => {
            let at = format!("{}/snapshots/{}", path(&share), seg(&name));
            let task = client.delete(&at).await?;
            client.wait_task(&task).await?;
            writeln!(out, "snapshot {name} of shared folder {share} deleted")?;
        }
    }
    Ok(())
}

/// `vm share`
pub(crate) async fn vm_share(
    client: &Client,
    cmd: VmShareCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        VmShareCmd::List { vm } => {
            let v = client.get(&format!("/vms/{}", seg(&vm))).await?;
            let shares = shares(&v)?;
            if json_out {
                print_json(out, &json!(shares))?;
                return Ok(());
            }
            let failed = v["status"]["failed_shares"].as_array();
            let rows: Vec<Vec<String>> = shares
                .iter()
                .map(|s| {
                    let failed = failed.is_some_and(|f| f.contains(&json!(s.tag)));
                    vec![
                        s.share.clone(),
                        s.tag.clone(),
                        if s.read_only {
                            "read-only"
                        } else {
                            "read-write"
                        }
                        .into(),
                        s.owner.map_or("-".into(), owner),
                        if failed { "failed" } else { "-" }.into(),
                    ]
                })
                .collect();
            table(out, &["SHARE", "TAG", "ACCESS", "OWNER", "STATE"], &rows)?;
        }
        VmShareCmd::Add {
            vm,
            share,
            tag,
            read_only,
            owner,
        } => {
            let tag = tag.unwrap_or_else(|| share.clone());
            let new = VmShare {
                share: share.clone(),
                tag: tag.clone(),
                read_only,
                owner,
            };
            put_spec(client, &vm, |current| {
                let mut all = shares(current)?;
                all.push(new.clone());
                Ok(spec_update(current, "shares", json!(all)))
            })
            .await?;
            writeln!(out, "shared folder {share} added to vm {vm} as {tag}")?;
            writeln!(out, "in a Linux guest: mount -t virtiofs {tag} /mnt")?;
            writeln!(
                out,
                "a running vm uses the change after it is shut down and started again"
            )?;
        }
        VmShareCmd::Remove { vm, share } => {
            put_spec(client, &vm, |current| {
                let mut all = shares(current)?;
                let at = all.iter().position(|s| s.share == share);
                all.remove(at.with_context(|| format!("vm {vm} has no shared folder {share}"))?);
                Ok(spec_update(current, "shares", json!(all)))
            })
            .await?;
            writeln!(out, "shared folder {share} removed from vm {vm}")?;
            writeln!(
                out,
                "a running vm uses the change after it is shut down and started again"
            )?;
        }
    }
    Ok(())
}

/// VM 스펙의 공유 폴더. 칸이 없으면 빈 목록
fn shares(vm: &Value) -> anyhow::Result<Vec<VmShare>> {
    match &vm["spec"]["shares"] {
        Value::Null => Ok(Vec::new()),
        v => typed(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::{SeenLog, fake_api};

    async fn api() -> (Client, SeenLog) {
        fake_api(|_, path| {
            let task =
                json!({ "id": "t1", "name": "t1", "spec": {}, "status": { "phase": "succeeded" } });
            let share = json!({
                "id": "00000000-0000-0000-0000-000000000007", "name": "data", "revision": 1,
                "spec": { "pool": "files", "quota_bytes": 1u64 << 30 },
                "status": { "ready": true, "used_bytes": 1u64 << 29,
                    "snapshots": [{ "name": "before", "created_at": 1_700_000_000_000u64 }] } });
            let vm = json!({ "name": "web", "revision": 3,
                "spec": { "memory_mib": 256, "shares": [{ "share": "data", "tag": "data" }] },
                "status": { "failed_shares": ["data"] } });
            let body = match path.trim_start_matches("/api/v1") {
                "/shares" => json!({ "items": [share] }),
                "/vms/web" => vm,
                p if p.starts_with("/tasks") => task,
                _ => share,
            };
            (200, body)
        })
        .await
    }

    async fn run(client: &Client, cmd: ShareCmd) -> anyhow::Result<String> {
        let mut out = Vec::new();
        share(client, cmd, false, &mut out).await?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[tokio::test]
    async fn lists_shared_folders_and_their_snapshots() {
        let (client, _) = api().await;
        let text = run(&client, ShareCmd::List).await.unwrap();
        for want in ["data", "files", "512", "1", "ready"] {
            assert!(text.contains(want), "{text}");
        }
        let cmd = ShareSnapshotCmd::List {
            share: "data".into(),
        };
        let text = run(&client, ShareCmd::Snapshot { cmd }).await.unwrap();
        assert!(text.contains("before") && text.contains("user"), "{text}");
    }

    #[tokio::test]
    async fn deleting_files_needs_yes_and_a_change_needs_a_value() {
        let (client, seen) = api().await;
        let delete = |yes| ShareCmd::Delete {
            share: "data".into(),
            yes,
        };
        assert!(run(&client, delete(false)).await.is_err());
        let limits = LimitArgs {
            quota: None,
            snapshot_every: None,
            snapshot_keep: None,
        };
        let set = |no_quota| ShareCmd::Set {
            share: "data".into(),
            limits: LimitArgs { ..limits },
            no_quota,
            no_snapshots: false,
        };
        assert!(run(&client, set(false)).await.is_err());
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn adds_and_removes_by_name() {
        let (client, seen) = api().await;
        let mut out = Vec::new();
        let add = VmShareCmd::Add {
            vm: "web".into(),
            share: "logs".into(),
            tag: None,
            read_only: true,
            owner: Some(parse_owner("1000:100").unwrap()),
        };
        vm_share(&client, add, false, &mut out).await.unwrap();
        let remove = |share: &str| VmShareCmd::Remove {
            vm: "web".into(),
            share: share.into(),
        };
        vm_share(&client, remove("data"), false, &mut out)
            .await
            .unwrap();
        assert!(
            vm_share(&client, remove("other"), false, &mut out)
                .await
                .is_err()
        );
        let puts: Vec<_> = (seen.lock().unwrap().drain(..))
            .filter(|s| s.line.starts_with("PUT"))
            .collect();
        assert_eq!(puts.len(), 2);
        assert_eq!(
            puts[0].body["spec"]["shares"][1],
            json!({ "share": "logs", "tag": "logs", "read_only": true, "owner": { "uid": 1000, "gid": 100 } })
        );
        assert_eq!(puts[1].body["spec"]["shares"], json!([]));
        let mut out = Vec::new();
        let list = VmShareCmd::List { vm: "web".into() };
        vm_share(&client, list, false, &mut out).await.unwrap();
        assert!(String::from_utf8(out).unwrap().contains("failed"));
    }

    #[test]
    fn an_owner_is_two_numbers() {
        assert_eq!(
            parse_owner("0:65535"),
            Ok(ShareOwner { uid: 0, gid: 65535 })
        );
        for bad in ["", "1000", "a:b", "1:2:3", "-1:0"] {
            assert!(parse_owner(bad).is_err(), "{bad}");
        }
    }
}
