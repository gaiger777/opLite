//! 구성 요소 판(계획 143-5): 이 노드의 QEMU·커널·OVS·OVN·swtpm·redb·orbivisord 판을 `NodeStatus.components`에 알린다.
//! 등록 작업이 켤 때와 [`REFRESH`]마다 다시 재어 바뀔 때만 쓴다. 권고 파일 대조(143-5b)가 이 판을 본다.
//!
//! 명령은 [`Tools`]로 바꿀 수 있다(시험은 가짜 셸 스크립트). 없거나 [`COMMAND_TIMEOUT`] 안에 끝나지 않거나 판을 읽지 못한
//! 도구는 키를 뺀다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_cluster::Cluster;

/// 다시 재는 간격(하루)
pub const REFRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// 명령 하나의 시간 한도
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
/// 빌드 때 `Cargo.lock`에서 읽은 redb 판(`build.rs`)
pub const REDB_VERSION: &str = env!("ORBIVISOR_REDB_VERSION");

/// 판을 묻는 명령
#[derive(Debug, Clone)]
pub struct Tools {
    pub uname: PathBuf,
    pub ovs_vswitchd: PathBuf,
    pub ovn_controller: PathBuf,
    /// `[hypervisor] swtpm`
    pub swtpm: PathBuf,
}

impl Tools {
    pub fn new(swtpm: PathBuf) -> Self {
        Self {
            uname: "uname".into(),
            ovs_vswitchd: "ovs-vswitchd".into(),
            ovn_controller: "ovn-controller".into(),
            swtpm,
        }
    }
}

/// 이 노드의 구성 요소 판을 모두 잰다. `qemu`는 드라이버가 읽은 QEMU 판(읽지 못했으면 None).
pub async fn collect(qemu: Option<String>, tools: &Tools) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(v) = qemu {
        out.insert("qemu".to_string(), v);
    }
    if let Some(text) = output(&tools.uname, &["-r"]).await
        && let Some(release) = text.lines().next().map(str::trim).filter(|l| !l.is_empty())
    {
        out.insert("kernel".to_string(), release.to_string());
    }
    for (key, bin) in [
        ("ovs", &tools.ovs_vswitchd),
        ("ovn", &tools.ovn_controller),
        ("swtpm", &tools.swtpm),
    ] {
        if let Some(v) = output(bin, &["--version"])
            .await
            .as_deref()
            .and_then(version_word)
        {
            out.insert(key.to_string(), v);
        }
    }
    out.insert("redb".to_string(), REDB_VERSION.to_string());
    out.insert(
        "orbivisord".to_string(),
        orbivisor_types::version::BUILD.to_string(),
    );
    out
}

/// `--version` 출력 첫 줄에서 숫자로 시작하고 점이 있는 첫 낱말(끝의 `,` 뺌): `ovs-vswitchd (Open vSwitch) 3.3.0` → `3.3.0`,
/// `TPM emulator version 0.8.0, Copyright …` → `0.8.0`. 없으면 None
pub fn version_word(text: &str) -> Option<String> {
    let line = text.lines().find(|l| !l.trim().is_empty())?;
    line.split_whitespace()
        .map(|w| w.trim_end_matches([',', ';', ')']))
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.'))
        .map(str::to_string)
}

/// 이 노드의 `NodeStatus.components`가 `components`와 다르면 쓴다. 노드 기록이 아직 없으면(합류 직후) 쓰지 않고 false.
pub async fn record(
    cluster: &Cluster,
    components: &BTreeMap<String, String>,
) -> anyhow::Result<bool> {
    let mut found = false;
    crate::bootstrap::update_node_status(cluster, |status| {
        found = true;
        if status.components == *components {
            return false;
        }
        status.components = components.clone();
        true
    })
    .await?;
    Ok(found)
}

/// 명령이 0으로 끝났을 때의 표준 출력. 부르지 못했거나 시간 안에 끝나지 않았으면 None.
async fn output(bin: &Path, args: &[&str]) -> Option<String> {
    let child = tokio::process::Command::new(bin)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(COMMAND_TIMEOUT, child).await {
        Ok(Ok(out)) if out.status.success() => {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        Ok(Ok(_)) => None,
        Ok(Err(e)) => {
            tracing::debug!(error = %e, bin = %bin.display(), "cannot run");
            None
        }
        Err(_) => {
            tracing::debug!(bin = %bin.display(), "the version command timed out");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn reads_each_tools_version_line() {
        assert_eq!(
            version_word("ovs-vswitchd (Open vSwitch) 3.3.0\n").as_deref(),
            Some("3.3.0")
        );
        assert_eq!(
            version_word(
                "ovn-controller 24.03.8\nOpen vSwitch Library 3.3.9\nOpenFlow versions 0x6:0x6\n"
            )
            .as_deref(),
            Some("24.03.8")
        );
        assert_eq!(
            version_word(
                "TPM emulator version 0.8.0, Copyright (c) 2014-2022 IBM Corp. and others\n"
            )
            .as_deref(),
            Some("0.8.0")
        );
        assert_eq!(version_word("command not found\n"), None);
        assert_eq!(version_word(""), None);
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn collects_present_tools_and_drops_missing_ones() {
        let dir = tempfile::tempdir().unwrap();
        let tools = Tools {
            uname: script(dir.path(), "uname", "echo 6.12.0-55.el10.aarch64"),
            ovs_vswitchd: script(
                dir.path(),
                "ovs",
                "echo 'ovs-vswitchd (Open vSwitch) 3.3.0'",
            ),
            // 없는 명령·실패하는 명령은 키를 뺀다.
            ovn_controller: dir.path().join("missing"),
            swtpm: script(
                dir.path(),
                "swtpm",
                "echo 'TPM emulator version 0.8.0, Copyright'; exit 1",
            ),
        };
        let got = collect(Some("9.2.0".into()), &tools).await;
        assert_eq!(got["qemu"], "9.2.0");
        assert_eq!(got["kernel"], "6.12.0-55.el10.aarch64");
        assert_eq!(got["ovs"], "3.3.0");
        assert!(!got.contains_key("ovn"));
        assert!(!got.contains_key("swtpm"));
        assert_eq!(got["redb"], REDB_VERSION);
        assert!(REDB_VERSION.starts_with(|c: char| c.is_ascii_digit()));
        assert_eq!(got["orbivisord"], orbivisor_types::version::BUILD);
        // QEMU 판을 읽지 못하면 그 키도 없다.
        assert!(!collect(None, &tools).await.contains_key("qemu"));
    }

    /// 다시 쓸 때 바뀐 것만 쓰고, 다시 등록해도 지우지 않는다.
    #[tokio::test]
    async fn records_only_when_changed_and_survives_registration() {
        use crate::bootstrap::tests::{single_node, test_config};
        use orbivisor_types::node::NodeSpec;
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = crate::host::Host::from_config(&config, "t").unwrap();
        host.net = None;
        let mut c = BTreeMap::from([("qemu".to_string(), "9.2.0".to_string())]);
        // 노드 기록이 아직 없으면 쓰지 않았다고 알린다(등록 작업이 다음 회차에 다시 잰다).
        assert!(!record(&cluster, &c).await.unwrap());
        crate::bootstrap::register_node(&cluster, &config, &host)
            .await
            .unwrap();
        let read = || cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert!(record(&cluster, &c).await.unwrap());
        let first = read();
        assert_eq!(first.status.components, c);
        record(&cluster, &c).await.unwrap();
        assert_eq!(read().revision, first.revision);
        c.insert("qemu".into(), "9.2.3".into());
        record(&cluster, &c).await.unwrap();
        assert_eq!(read().status.components["qemu"], "9.2.3");
        crate::bootstrap::register_node(&cluster, &config, &host)
            .await
            .unwrap();
        assert_eq!(read().status.components, c);
        cluster.shutdown().await.unwrap();
    }
}
