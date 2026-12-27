//! `orbivisord rollback-local`(계획 179): 데몬이 뜨지 않아 화면에서 되돌릴 수 없는 노드를, 이 노드에 남은 앞 판 묶음으로 내린다. 멈춘
//! 노드에서 root로 돈다. 서명과 "앞 판이 지금 상태를 읽을 수 있는지"는 화면의 되돌리기와 같은 코드로 본다.

use anyhow::{Context, anyhow, bail};

use crate::config::Config;
use crate::member::{UPDATES_DIR, bundle_tools, cluster_dir};

pub fn run(config: &Config, yes: bool, accept_loss: bool) -> anyhow::Result<()> {
    let db = cluster_dir(config).join(orbivisor_cluster::DB_FILE);
    let state = orbivisor_cluster::recover::stopped_state(&db).with_context(|| {
        format!(
            "cannot open {} — stop orbivisord on this node first (systemctl stop orbivisord)",
            db.display()
        )
    })?;
    // 죽고 다시 뜨기를 되풀이하는 데몬은 그 사이에 저장소가 열린다: 유닛이 멈춰 있어야 확인한 상태가 바뀌지 않는다.
    let stopped = || unit_stopped(&config.updates.systemctl);
    stopped().map_err(|e| anyhow!(e))?;
    let tools = bundle_tools(config, &config.data_dir.join(UPDATES_DIR), None)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let went = rt
        .block_on(tools.go_back(state, yes, accept_loss, stopped, &mut std::io::stdout()))
        .map_err(|e| anyhow!(e))?;
    let Some(version) = went else {
        return Ok(());
    };
    // 데몬이 멈춰 있어 감사 기록에 적을 수 없다: 저널에 남긴다.
    let note = format!(
        "rollback-local: went back from {} to {version}{}",
        orbivisor_types::version::BUILD,
        if accept_loss { " (loss accepted)" } else { "" }
    );
    let noted = std::process::Command::new("logger")
        .args(["-t", "orbivisord", "-p", "auth.notice", &note])
        .status();
    if !noted.is_ok_and(|s| s.success()) {
        eprintln!("warning: cannot write to the journal: {note}");
    }
    let status = std::process::Command::new(&config.updates.systemctl)
        .args(["start", "orbivisord"])
        .status()
        .context("cannot run systemctl")?;
    if !status.success() {
        bail!("{version} is installed, but orbivisord did not start ({status})");
    }
    println!("{version} is installed and orbivisord is running");
    Ok(())
}

fn unit_stopped(systemctl: &std::path::Path) -> Result<(), String> {
    let out = std::process::Command::new(systemctl)
        .args(["show", "-p", "ActiveState", "--value", "orbivisord"])
        .output()
        .map_err(|e| format!("cannot run {}: {e}", systemctl.display()))?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "inactive" | "failed" => Ok(()),
        state => Err(format!(
            "orbivisord is {state:?} — stop it on this node first (systemctl stop orbivisord)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 멈춘 것만 지난다. 죽고 다시 뜨기를 기다리는 것(`activating`)은 멈춘 것이 아니다.
    #[test]
    fn the_unit_must_be_stopped() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("systemctl");
        for (state, ok) in [
            ("inactive", true),
            ("failed", true),
            ("activating", false),
            ("active", false),
            ("", false),
        ] {
            std::fs::write(&fake, format!("#!/bin/sh\necho {state}\n")).unwrap();
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(unit_stopped(&fake).is_ok(), ok, "{state}");
        }
    }

    #[test]
    fn refuses_while_the_daemon_runs() {
        let dir = tempfile::tempdir().unwrap();
        let config: Config = toml::from_str(&format!(
            "name = \"n\"\naddress = \"192.0.2.1\"\ndata_dir = {:?}",
            dir.path()
        ))
        .unwrap();
        std::fs::create_dir_all(cluster_dir(&config)).unwrap();
        let db = cluster_dir(&config).join(orbivisor_cluster::DB_FILE);
        let _daemon = orbivisor_cluster::store::Store::open(&db).unwrap();
        let e = run(&config, true, false).unwrap_err();
        assert!(
            e.to_string().contains("stop orbivisord on this node first"),
            "{e:#}"
        );
    }
}
