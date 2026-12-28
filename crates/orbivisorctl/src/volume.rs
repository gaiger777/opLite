//! `orbivisorctl volume snapshot …`와 `volume create --from-snapshot|--from-volume`(계획 88 §7.3): 볼륨 하나의 스냅샷을 찍고
//! 보고 지우며, 같은 풀의 스냅샷·볼륨에서 새 볼륨을 전체 복사로 만든다.

use std::io::Write;

use clap::Subcommand;
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{bytes, cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum VolumeSnapshotCmd {
    /// 볼륨 스냅샷을 생성한다(충돌 일관성 — 켜진 VM의 디스크도 가능, 게스트를 동결하지 않는다).
    Create {
        /// 스냅샷을 생성할 볼륨(이름 또는 id)
        volume: String,
        /// 스냅샷 이름
        #[arg(long)]
        name: String,
        /// 생성 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 볼륨 스냅샷 목록(`--volume`이면 그 볼륨의 것만)
    List {
        #[arg(long)]
        volume: Option<String>,
    },
    Delete {
        snapshot: String,
        /// 삭제 Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

/// `volume snapshot list`의 열
const HEADERS: &[&str] = &["NAME", "VOLUME", "STATE", "SIZE", "CREATED", "ERROR"];

/// 볼륨 id → 이름(모르면 id)
fn volume_name(volumes: &[Value], id: &Value) -> String {
    volumes
        .iter()
        .find(|v| v["id"] == *id)
        .map_or_else(|| cell(id), |v| cell(&v["name"]))
}

fn row(s: &Value, volumes: &[Value]) -> Vec<String> {
    vec![
        cell(&s["name"]),
        volume_name(volumes, &s["spec"]["volume"]),
        cell(&s["status"]["state"]),
        s["status"]["size_bytes"]
            .as_u64()
            .map_or_else(|| "-".into(), |b| bytes(&b.into())),
        cell(&s["status"]["created_at"]),
        cell(&s["status"]["error"]),
    ]
}

pub(crate) async fn volume_snapshot(
    client: &Client,
    cmd: VolumeSnapshotCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        VolumeSnapshotCmd::Create {
            volume,
            name,
            no_wait,
        } => {
            let body = json!({ "name": name, "volume": volume });
            let task = client.post("/volume-snapshots", &body).await?;
            if no_wait {
                writeln!(out, "volume snapshot {name}: task {}", cell(&task["id"]))?;
            } else {
                client.wait_task(&task).await?;
                writeln!(out, "volume snapshot {name} of {volume} created")?;
            }
        }
        VolumeSnapshotCmd::List { volume } => {
            let list = client.get("/volume-snapshots").await?;
            let volumes = crate::cli::items(&client.get("/volumes").await?);
            let mut items = crate::cli::items(&list);
            if let Some(v) = &volume {
                items.retain(|s| {
                    let id = &s["spec"]["volume"];
                    cell(id) == *v || volume_name(&volumes, id) == *v
                });
            }
            if json_out {
                print_json(out, &Value::Array(items))?;
            } else {
                let rows: Vec<_> = items.iter().map(|s| row(s, &volumes)).collect();
                table(out, HEADERS, &rows)?;
            }
        }
        VolumeSnapshotCmd::Delete { snapshot, no_wait } => {
            let task = client
                .delete(&format!("/volume-snapshots/{}", seg(&snapshot)))
                .await?;
            if no_wait {
                writeln!(
                    out,
                    "volume snapshot {snapshot}: task {}",
                    cell(&task["id"])
                )?;
            } else {
                client.wait_task(&task).await?;
                writeln!(out, "volume snapshot {snapshot} deleted")?;
            }
        }
    }
    Ok(())
}

/// `volume create`의 출처
pub(crate) enum CreateFrom {
    Snapshot(String),
    Volume(String),
}

/// 출처 있는 `volume create`의 본문. 풀·크기·형식을 주지 않으면 출처의 것이다(스냅샷은 찍은 때 크기).
pub(crate) async fn create_from_body(
    client: &Client,
    name: &str,
    from: &CreateFrom,
    pool: Option<&str>,
    size: Option<u64>,
    format: Option<String>,
) -> anyhow::Result<Value> {
    let (source, volume_key, snapshot) = match from {
        CreateFrom::Snapshot(s) => {
            let snapshot = client.get(&format!("/volume-snapshots/{}", seg(s))).await?;
            let id = cell(&snapshot["spec"]["volume"]);
            (json!({ "snapshot": s }), id, Some(snapshot))
        }
        CreateFrom::Volume(v) => (json!({ "volume": v }), v.clone(), None),
    };
    let volume = client
        .get(&format!("/volumes/{}", seg(&volume_key)))
        .await?;
    Ok(source_body(
        name,
        source,
        &volume,
        snapshot.as_ref(),
        pool,
        size,
        format,
    ))
}

/// 출처 볼륨(`volume`)과 스냅샷에서 채운 본문
fn source_body(
    name: &str,
    source: Value,
    volume: &Value,
    snapshot: Option<&Value>,
    pool: Option<&str>,
    size: Option<u64>,
    format: Option<String>,
) -> Value {
    let size = size
        .or_else(|| snapshot.and_then(|s| s["status"]["size_bytes"].as_u64()))
        .or_else(|| volume["spec"]["size_bytes"].as_u64());
    json!({
        "name": name,
        "spec": {
            "pool": pool.map_or_else(|| volume["spec"]["pool"].clone(), |p| json!(p)),
            "size_bytes": size,
            "format": format.map_or_else(|| volume["spec"]["format"].clone(), |f| json!(f)),
        },
        "source": source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_body_takes_the_shape_of_the_source() {
        let volume = json!({ "spec": { "pool": "ceph", "size_bytes": 1024, "format": "raw" } });
        let snapshot = json!({ "status": { "size_bytes": 512 } });
        assert_eq!(
            source_body(
                "pvc-2",
                json!({ "snapshot": "snap-1" }),
                &volume,
                Some(&snapshot),
                None,
                None,
                None
            ),
            json!({
                "name": "pvc-2",
                "spec": { "pool": "ceph", "size_bytes": 512, "format": "raw" },
                "source": { "snapshot": "snap-1" }
            })
        );
        assert_eq!(
            source_body(
                "pvc-3",
                json!({ "volume": "pvc-1" }),
                &volume,
                None,
                Some("ceph"),
                Some(4096),
                Some("raw".into())
            )["spec"],
            json!({ "pool": "ceph", "size_bytes": 4096, "format": "raw" })
        );
        let s = json!({ "name": "s1", "spec": { "volume": "v-id" }, "status": { "state": "ready", "size_bytes": 1048576, "created_at": 5 } });
        let volumes = [json!({ "id": "v-id", "name": "pvc-1" })];
        assert_eq!(
            row(&s, &volumes),
            vec!["s1", "pvc-1", "ready", "1.0MiB", "5", "-"]
        );
    }
}
