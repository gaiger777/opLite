//! 노드 다시 켜기 Task(`node-restart`, 계획 118 클러스터 업그레이드)와 시험 빌드의 꾸러미 흉내.
//!
//! 다시 켜기는 Task를 `succeeded`로 쓰고 Raft에 닿은 것을 본 뒤에 한다(다시 켠 뒤에는 쓸 수 없다 — DPM 대기와 같다).
//! `systemd-run`으로 2초 뒤에 `systemctl restart <유닛>`(또는 `systemctl reboot`)을 orbivisord 밖의 일시 유닛에서 돌리므로
//! orbivisord가 멈춰도 명령은 끝까지 간다. 다시 켜졌는지는 업그레이드 실행기가 노드 상태 `started_at`으로 본다.

use std::path::PathBuf;
use std::time::Duration;

use orbivisor_types::task::{Task, TaskState};

use super::{Ctx, set_status};

/// 다시 켜는 방법
#[derive(Debug, Clone)]
pub enum RestartMethod {
    /// `systemd-run --on-active=2 <systemctl> restart <unit>` 또는 `… reboot`
    Systemd {
        systemd_run: PathBuf,
        systemctl: PathBuf,
        /// orbivisord의 systemd 유닛(`orbivisord.service`)
        unit: String,
    },
    /// 시험 빌드: 프로세스를 끝낸다(재부팅도 같다). 시험이 다시 띄운다.
    Exit,
}

pub(super) async fn restart(
    ctx: &Ctx,
    task: &Task,
    reboot: bool,
) -> Result<Option<String>, String> {
    let method = ctx
        .config
        .restart
        .clone()
        .ok_or("this node cannot restart itself")?;
    // 성공이 Raft에 닿은 뒤에 다시 켠다.
    set_status(ctx, task.id, TaskState::Succeeded, None, None).await;
    tracing::warn!(task = %task.id, reboot, "restarting this node for the cluster upgrade");
    match method {
        RestartMethod::Systemd {
            systemd_run,
            systemctl,
            unit,
        } => {
            let mut cmd = tokio::process::Command::new(&systemd_run);
            cmd.arg(format!("--unit=orbivisor-restart-{}", task.id.simple()))
                .arg("--collect")
                .arg("--on-active=2")
                .arg(&systemctl);
            if reboot {
                cmd.arg("reboot");
            } else {
                cmd.args(["restart", &unit]);
            }
            let out = cmd
                .stdin(std::process::Stdio::null())
                .output()
                .await
                .map_err(|e| format!("cannot run {}: {e}", systemd_run.display()))?;
            if !out.status.success() {
                // 성공은 이미 썼다 — 업그레이드 실행기가 다시 켜지지 않은 것을 보고 멈춘다.
                tracing::error!(
                    status = %out.status,
                    stderr = %String::from_utf8_lossy(&out.stderr),
                    "cannot schedule the restart"
                );
            }
        }
        RestartMethod::Exit => {
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                tracing::warn!("test hook: exiting instead of restarting");
                std::process::exit(0);
            });
        }
    }
    Ok(None)
}

/// 시험 빌드의 꾸러미 단계: 표시 파일(`fake_upgrade`)이 있으면 그 내용으로 실패하고, 없으면 1초 뒤 성공한다.
pub(super) async fn fake_upgrade(ctx: &Ctx) -> Result<(), String> {
    let Some(marker) = &ctx.config.fake_upgrade else {
        return Err("no fake upgrade".into());
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    match std::fs::read_to_string(marker) {
        Ok(text) => Err(format!("the upgrade failed (test hook): {}", text.trim())),
        Err(_) => Ok(()),
    }
}
