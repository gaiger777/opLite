//! SAN Task(계획 181): 노드의 잠금 준비(`san-prepare`)와 볼륨 그룹 만들기(`san-volume-group-create`).

use orbivisor_types::task::Task;

use super::Ctx;
use super::restart::RestartMethod;

/// 설정을 쓰고, orbivisord를 멈춘 사이에 잠금 데몬을 켠다(orbivisord 밖의 일시 유닛). 다시 뜬 orbivisord가 이 Task를
/// 이어받아(`resume`) 데몬이 떴는지 보고 끝낸다.
pub(super) async fn prepare(
    ctx: &Ctx,
    task: &Task,
    host_id: u16,
    resume: bool,
) -> Result<(), String> {
    let san = &ctx.config.san;
    if resume {
        return san.check_locking().await;
    }
    let node = ctx.config.node;
    // API의 검사 뒤에 바뀌었을 수 있다. 다른 노드로 함께 온 요청이 같은 번호를 골랐으면 둘 다 물러날 수도 있다.
    let taken = crate::san::taken_host_ids(&ctx.cluster, node).map_err(|e| e.to_string())?;
    if taken.contains(&host_id) {
        return Err(format!(
            "host_id {host_id} was given to another node at the same time; try again"
        ));
    }
    let Some(RestartMethod::Systemd {
        systemd_run,
        systemctl,
        unit,
    }) = ctx.config.restart.clone()
    else {
        return Err("this node cannot restart itself".into());
    };
    let may_stop = || {
        let blocker = crate::san::restart_blocker(&ctx.cluster, node, Some(task.id));
        if let Some((_, text)) = blocker.map_err(|e| e.to_string())? {
            return Err(text);
        }
        let vms = crate::san::guarded_vms(&ctx.cluster, node).map_err(|e| e.to_string())?;
        if vms.is_empty() {
            return Ok(());
        }
        Err(format!(
            "HA or FT VMs came to this node ({}); drain it and try again",
            vms.join(", ")
        ))
    };
    may_stop()?;
    if !san.configure_locking(host_id).await? {
        return Ok(());
    }
    // 설정하는 사이에 왔을 수 있다.
    may_stop()?;
    let script = orbivisor_driver::san::SanHost::start_script(&systemctl, &unit);
    tracing::warn!(task = %task.id, "restarting orbivisord to start the lock daemons");
    let out = tokio::process::Command::new(&systemd_run)
        .arg(format!("--unit=orbivisor-san-{}", task.id.simple()))
        .args([
            "--collect",
            "--property=Type=exec",
            "/bin/sh",
            "-c",
            &script,
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("cannot run {}: {e}", systemd_run.display()))?;
    if !out.status.success() {
        return Err(format!(
            "cannot start the lock daemons: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    // 곧 orbivisord가 멈춘다. 다시 뜬 쪽이 이어받으므로 여기서 끝내지 않는다(멈추지 않으면 Task 한도가 끝낸다).
    std::future::pending().await
}

/// 빈 LUN에 공유 볼륨 그룹을 만든다. 두 노드가 같은 LUN을 함께 비었다고 읽지 않게, 다른 Task가 만드는 중이면 물러난다(둘 다
/// 물러날 수도 있다).
pub(super) async fn create_vg(ctx: &Ctx, task: &Task, wwid: &str, vg: &str) -> Result<(), String> {
    if crate::san::creating_vg(&ctx.cluster, Some(task.id), wwid, vg).map_err(|e| e.to_string())? {
        return Err("another task makes a volume group with this LUN or name; try again".into());
    }
    ctx.config.san.create_vg(wwid, vg).await
}
