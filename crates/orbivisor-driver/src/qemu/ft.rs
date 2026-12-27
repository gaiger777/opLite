//! 무중단 이중화(FT, 계획 177)의 QEMU 쪽. FT VM은 따로 꾸린 QEMU(COLO가 되는 판)로만 켠다.

use std::path::Path;
use std::time::Duration;

use orbivisor_qemu::{Accel, HostProfile};
use orbivisor_types::ft::NodeFt;

/// COLO가 두 노드에서 이어지는 것을 본 가장 앞 판
const MIN_QEMU: (u32, u32) = (11, 1);
const NOT_INSTALLED: &str = "the package orbivisor-qemu-ft is not installed";

/// 이 노드가 FT VM을 돌릴 수 있는지. FT용 QEMU를 실행해 본다.
pub async fn probe(host: &HostProfile, allow_emulated: bool) -> NodeFt {
    let (qemu, checked) = match &host.ft_qemu {
        Some(path) => check_qemu(path).await,
        None => (None, Err(NOT_INSTALLED.into())),
    };
    // HVF에서는 보조의 손님이 멈춘 채 도는 것으로 보이므로 설정으로도 열지 않는다.
    let emulated = host.accel == Accel::Tcg;
    let reason = if host.accel != Accel::Kvm && !(emulated && allow_emulated) {
        Some(crate::container::NO_VIRTUALIZATION.into())
    } else {
        checked.err()
    };
    NodeFt {
        ready: reason.is_none(),
        emulated: emulated && reason.is_none(),
        qemu,
        reason,
    }
}

/// FT용 QEMU의 판과, COLO를 할 수 없으면 그 까닭
async fn check_qemu(path: &Path) -> (Option<String>, Result<(), String>) {
    if !path.exists() {
        return (None, Err(NOT_INSTALLED.into()));
    }
    let (version, objects, formats) = tokio::join!(
        ask(path, &["--version"]),
        ask(path, &["-M", "none", "-object", "help"]),
        ask(path, &["-M", "none", "-drive", "format=help"]),
    );
    let Some(version) = crate::migration::parse_qemu_version(&version) else {
        let why = format!("{} does not run", path.display());
        return (None, Err(why));
    };
    let mut parts = version.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
    let found = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let has = |text: &str, word: &str| text.split_whitespace().any(|w| w == word);
    let missing = if found < MIN_QEMU {
        Some(format!(
            "QEMU {version} is too old; fault tolerance needs {}.{} or newer",
            MIN_QEMU.0, MIN_QEMU.1
        ))
    } else if !has(&objects, "colo-compare") || !has(&objects, "filter-rewriter") {
        Some(format!("QEMU {version} was built without colo-compare"))
    } else if !has(&formats, "replication") {
        Some(format!("QEMU {version} was built without disk replication"))
    } else {
        None
    };
    (Some(version), missing.map_or(Ok(()), Err))
}

/// `path`를 `args`로 실행해 낸 표준 출력. 실행하지 못하면 비었다.
async fn ask(path: &Path, args: &[&str]) -> String {
    let run = tokio::process::Command::new(path)
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(10), run).await {
        Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use orbivisor_types::vm::Arch;

    use super::*;

    /// `--version`·`-object help`·`-drive format=help`에 답하는 가짜 QEMU
    fn fake(dir: &Path, version: &str, objects: &str, formats: &str) -> PathBuf {
        let path = dir.join(format!("qemu-{version}-{}", objects.len() + formats.len()));
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n*--version*) echo 'QEMU emulator version {version} (x)';;\n\
             *'-object help'*) printf '{objects}';;\n*format=help*) echo 'Supported formats: {formats}';;\n\
             *) exit 1;;\nesac\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn probe_reports_why() {
        let tmp = tempfile::tempdir().unwrap();
        let objects = "  colo-compare\\n  filter-mirror\\n  filter-rewriter\\n";
        let good = fake(tmp.path(), "11.1.2", objects, "raw replication qcow2");
        let ask = async |accel, qemu: Option<PathBuf>, allow| {
            let mut host = HostProfile::debian(Arch::X86_64, accel);
            host.ft_qemu = qemu;
            probe(&host, allow).await
        };
        let ready = ask(Accel::Kvm, Some(good.clone()), false).await;
        assert_eq!(
            ready,
            NodeFt {
                ready: true,
                reason: None,
                qemu: Some("11.1.2".into()),
                emulated: false
            }
        );
        let emulated = ask(Accel::Tcg, Some(good.clone()), true).await;
        assert!(emulated.ready && emulated.emulated);

        let missing = tmp.path().join("none");
        let old = fake(tmp.path(), "11.0.3", objects, "raw replication");
        let no_disk = fake(tmp.path(), "11.1.2", objects, "raw qcow2");
        let no_net = fake(tmp.path(), "11.1.2", "  iothread\\n", "raw replication");
        for (accel, qemu, allow, why) in [
            (
                Accel::Tcg,
                Some(good.clone()),
                false,
                "hardware virtualization",
            ),
            // 보조의 손님이 멈춘 채 도는 것으로 보인다.
            (Accel::Hvf, Some(good), true, "hardware virtualization"),
            (Accel::Kvm, None, false, "orbivisor-qemu-ft"),
            (Accel::Kvm, Some(missing), false, "orbivisor-qemu-ft"),
            (Accel::Kvm, Some(old), false, "11.0.3"),
            (Accel::Kvm, Some(no_disk), false, "replication"),
            (Accel::Kvm, Some(no_net), false, "colo-compare"),
        ] {
            let got = ask(accel, qemu, allow).await;
            assert!(!got.ready && !got.emulated, "{why}");
            let reason = got.reason.unwrap_or_default();
            assert!(reason.contains(why), "{why}: {reason}");
        }
    }
}
