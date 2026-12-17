//! `orbivisorctl volume move`·`vm disk move`·`volume share`·`task cancel`(계획 121): 디스크를 다른 풀로 옮기고(켜진 VM이면
//! 멈추지 않고), 볼륨을 공유 디스크로 바꾸고, 옮기기·마이그레이션 Task를 취소한다.

use std::io::Write;

use anyhow::bail;
use serde_json::{Value, json};

use crate::client::{Client, IMPORT_WAIT, seg};
use crate::output::{bytes, cell};

/// 계획(`/move/-preview`의 답)을 사람이 읽는 줄로
fn print_plan(out: &mut (dyn Write + Send), plan: &Value) -> anyhow::Result<()> {
    writeln!(
        out,
        "volume {}: {} -> {} ({}, {} -> {})",
        cell(&plan["volume"]),
        cell(&plan["from_pool"]),
        cell(&plan["to_pool"]),
        cell(&plan["mode"]),
        cell(&plan["from_format"]),
        cell(&plan["to_format"]),
    )?;
    if plan["vm"].is_string() {
        writeln!(out, "  VM: {}", cell(&plan["vm"]))?;
    }
    if plan["node_name"].is_string() {
        writeln!(out, "  node: {}", cell(&plan["node_name"]))?;
    }
    let available = match plan["available_bytes"].as_u64() {
        Some(a) => format!(", {} available", bytes(&a.into())),
        None => String::new(),
    };
    writeln!(out, "  needs {}{available}", bytes(&plan["need_bytes"]))?;
    if plan["flattens"] == true {
        writeln!(out, "  the linked clone is flattened by the move")?;
    }
    for p in plan["problems"].as_array().into_iter().flatten() {
        writeln!(
            out,
            "  problem [{}]: {}",
            cell(&p["code"]),
            cell(&p["message"])
        )?;
    }
    Ok(())
}

/// 볼륨 `volume`을 풀 `pool`로 옮긴다(`preview`면 계획만 보인다).
pub(crate) async fn volume_move(
    client: &Client,
    volume: &str,
    pool: &str,
    preview: bool,
    no_wait: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let body = json!({ "pool": pool });
    if preview {
        let plan = client
            .post(&format!("/volumes/{}/move/-preview", seg(volume)), &body)
            .await?;
        if json_out {
            writeln!(out, "{}", serde_json::to_string_pretty(&plan)?)?;
        } else {
            print_plan(out, &plan)?;
        }
        return Ok(());
    }
    let task = client
        .post(&format!("/volumes/{}/move", seg(volume)), &body)
        .await?;
    if no_wait {
        writeln!(
            out,
            "volume {volume}: move task {} started",
            cell(&task["id"])
        )?;
        return Ok(());
    }
    // 옮기기는 디스크 크기만큼 복사한다(Task에 시간 제한이 없음).
    client.wait_task_for(&task, IMPORT_WAIT).await?;
    writeln!(out, "volume {volume} moved to pool {pool}")?;
    Ok(())
}

/// VM `vm`의 디스크(볼륨 이름·id) `disk`를 풀 `pool`로 옮긴다: 그 VM의 디스크인지 본 뒤 [`volume_move`].
#[allow(clippy::too_many_arguments)]
pub(crate) async fn vm_disk_move(
    client: &Client,
    vm: &str,
    disk: &str,
    pool: &str,
    preview: bool,
    no_wait: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let v = client.get(&format!("/vms/{}", seg(vm))).await?;
    let volume = client.get(&format!("/volumes/{}", seg(disk))).await?;
    let name = volume["name"].as_str().unwrap_or(disk).to_string();
    let attached = v["spec"]["disks"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|d| d["volume"] == name.as_str());
    if !attached {
        bail!("VM {vm} has no disk {disk}");
    }
    volume_move(client, &name, pool, preview, no_wait, json_out, out).await
}

/// 볼륨을 공유 디스크로 바꾸거나(`on`) 되돌린다.
pub(crate) async fn volume_share(
    client: &Client,
    volume: &str,
    on: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    client
        .put(
            &format!("/volumes/{}/shared", seg(volume)),
            &json!({ "shared": on }),
        )
        .await?;
    writeln!(
        out,
        "volume {volume} {}",
        if on {
            "is shared"
        } else {
            "is no longer shared"
        }
    )?;
    Ok(())
}

/// 도는 디스크 옮기기·마이그레이션 Task를 취소한다(실행기가 복사를 끊고 원본을 그대로 둔다).
pub(crate) async fn task_cancel(
    client: &Client,
    task: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    client
        .post(&format!("/tasks/{}/cancel", seg(task)), &json!({}))
        .await?;
    writeln!(out, "task {task}: cancel requested")?;
    Ok(())
}

/// `--disk-pool DISK=POOL` 값을 (디스크, 풀)로
pub(crate) fn parse_disk_pool(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((d, p)) if !d.is_empty() && !p.is_empty() => Ok((d.to_string(), p.to_string())),
        _ => Err(format!("expected DISK=POOL, got {s:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_pools_parse() {
        assert_eq!(
            parse_disk_pool("data=fast"),
            Ok(("data".into(), "fast".into()))
        );
        assert!(parse_disk_pool("data").is_err());
        assert!(parse_disk_pool("=fast").is_err());
    }
}
