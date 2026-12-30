//! 실제 QEMU를 띄우는 통합 테스트. `cargo test -p orbivisor-qemu --features qemu-it`
//! macOS(Apple Silicon)는 `brew install qemu`, Linux는 `apt install qemu-system ovmf qemu-efi-aarch64 qemu-utils`가 필요하다.
#![cfg(feature = "qemu-it")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_qemu::{HostProfile, QmpClient, RunState, RuntimePaths, build_cmdline};
use orbivisor_types::runtime::{
    DiskKind, ImageFormat, NicBackend, RuntimeDisk, RuntimeNic, VmRuntimeSpec,
};
use orbivisor_types::vm::{Arch, CpuModel, CpuSpec, DiskBus, Firmware, NicModel};
use uuid::Uuid;

fn host() -> HostProfile {
    let share = orbivisor_types::legacy::env("QEMU_SHARE")
        .unwrap_or_else(|| "/opt/homebrew/share/qemu".into());
    HostProfile::native(Path::new(&share))
}

fn spec(id: Uuid, disk: PathBuf) -> VmRuntimeSpec {
    VmRuntimeSpec {
        tpm_key: None,
        gpus: Vec::new(),
        shares: vec![],
        guest_os: None,
        scsi_controller: false,
        id,
        name: "it-vm".into(),
        cpu: CpuSpec {
            emulator: None,
            policy: Default::default(),
            thread_policy: None,
            flags: Vec::new(),
            sockets: 1,
            cores: 1,
            model: CpuModel::Host,
            max_vcpus: None,
        },
        memory_mib: 256,
        firmware: Firmware::Uefi,
        machine: Arch::native().machine(),
        disks: vec![RuntimeDisk {
            shared: false,
            secrets: Default::default(),
            read_only: false,
            serial: None,
            wwn: None,
            path: disk,
            kind: DiskKind::File,
            rbd: None,
            format: ImageFormat::Qcow2,
            bus: DiskBus::VirtioBlk,
            boot_order: Some(1),
            discard: false,
        }],
        nics: vec![RuntimeNic {
            mac: "52:54:00:12:34:56".parse().unwrap(),
            model: NicModel::Virtio,
            queues: 1,
            backend: NicBackend::User,
        }],
        guest_agent: false,
        agent_port: false,
        tools_cd: false,
        tools_iso: None,
        hotplug: None,
        cdroms: vec![],
        cloud_init: None,
        tpm: None,
        secure_boot: false,
        freeze_fs: false,
        firmware_epoch: 0,
        keep_tpm: false,
        cpu_resolved: None,
        numa: None,
        host_placement: None,
        pinning: None,
        free_page_reporting: false,
        balloon: false,
        hardened: false,
        confidential: None,
        container: None,
        ft: None,
        appliance: None,
    }
}

async fn wait_for(path: &Path) {
    for _ in 0..100 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{path:?} did not appear within 10s");
}

/// qcow2 디스크 하나(OS 없음)로 QEMU를 `-S`로 띄우고 QMP 소켓이 생길 때까지 기다린다.
async fn launch(host: &HostProfile) -> (tempfile::TempDir, tokio::process::Child, RuntimePaths) {
    // macOS의 기본 TMPDIR은 경로가 길어 소켓 경로 한도(103바이트)를 넘기므로 /tmp를 쓴다.
    let tmp = tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/tmp")
        .unwrap();
    let id = Uuid::now_v7();
    let paths = RuntimePaths::new(tmp.path(), id).unwrap();
    std::fs::create_dir_all(&paths.dir).unwrap();
    std::fs::copy(&host.uefi_vars_template, &paths.uefi_vars).unwrap();

    let disk = tmp.path().join("root.qcow2");
    let status = std::process::Command::new("qemu-img")
        .args(["create", "-q", "-f", "qcow2"])
        .arg(&disk)
        .arg("1G")
        .status()
        .unwrap();
    assert!(status.success());

    let args = build_cmdline(&spec(id, disk), host, &paths).unwrap();
    let child = tokio::process::Command::new(&host.qemu_binary)
        .args(&args)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_for(&paths.qmp_socket).await;
    (tmp, child, paths)
}

#[tokio::test]
async fn boots_paused_resumes_reconnects_and_quits() {
    let host = host();
    let (_tmp, mut child, paths) = launch(&host).await;

    let qmp = QmpClient::connect(&paths.qmp_socket).await.unwrap();
    assert_eq!(qmp.query_status().await.unwrap(), RunState::Prelaunch);
    qmp.cont().await.unwrap();
    assert_eq!(qmp.query_status().await.unwrap(), RunState::Running);

    // opld 재시작을 흉내 낸다: 연결을 끊고 다시 붙어도 VM은 계속 실행 중이어야 한다.
    drop(qmp);
    let qmp = QmpClient::connect(&paths.qmp_socket).await.unwrap();
    assert_eq!(qmp.query_status().await.unwrap(), RunState::Running);

    qmp.quit().await.unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("qemu did not exit within 10s")
        .unwrap();
    assert!(exit.success(), "qemu exited with {exit}");
}

/// QMP의 `disk0` 노드에 있는 내부 스냅샷 이름들과 가상 크기
async fn disk0(qmp: &QmpClient) -> (Vec<String>, u64) {
    let nodes = qmp.execute("query-named-block-nodes", None).await.unwrap();
    let node = nodes
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["node-name"] == "disk0")
        .unwrap();
    let tags = node["image"]["snapshots"]
        .as_array()
        .map(|s| {
            s.iter()
                .map(|s| s["name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default();
    (tags, node["image"]["virtual-size"].as_u64().unwrap())
}

#[tokio::test]
async fn snapshot_jobs_and_block_resize() {
    let host = host();
    let (_tmp, mut child, paths) = launch(&host).await;
    let qmp = QmpClient::connect(&paths.qmp_socket).await.unwrap();
    qmp.cont().await.unwrap();
    let devices = ["disk0".to_string()];
    let t = Duration::from_secs(60);

    // 메모리 스냅샷: 저장하는 동안 멈췄다가 다시 실행된다.
    qmp.snapshot_save("mem", "disk0", &devices, t)
        .await
        .unwrap();
    assert_eq!(qmp.query_status().await.unwrap(), RunState::Running);
    // 디스크만 스냅샷
    qmp.snapshot_disks("disk", &devices).await.unwrap();
    assert_eq!(disk0(&qmp).await.0, ["mem", "disk"]);

    qmp.snapshot_load("mem", "disk0", &devices, t)
        .await
        .unwrap();
    assert_eq!(qmp.query_status().await.unwrap(), RunState::Running);
    // 없는 태그를 불러오면 작업이 오류로 끝난다.
    let err = qmp
        .snapshot_load("nope", "disk0", &devices, t)
        .await
        .unwrap_err();
    assert!(
        matches!(err, orbivisor_qemu::QmpError::JobFailed { .. }),
        "{err:?}"
    );

    qmp.snapshot_delete("disk", &devices, t).await.unwrap();
    // 없는 태그를 지워도 성공한다.
    qmp.snapshot_delete("disk", &devices, t).await.unwrap();
    assert_eq!(disk0(&qmp).await.0, ["mem"]);

    qmp.block_resize("disk0", 2 << 30).await.unwrap();
    assert_eq!(disk0(&qmp).await.1, 2 << 30);

    qmp.quit().await.unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("qemu did not exit within 10s")
        .unwrap();
    assert!(exit.success(), "qemu exited with {exit}");
}

/// `disk0` 장치(qdev `disk0-dev`)의 blockstats
async fn disk0_stats(qmp: &QmpClient) -> orbivisor_qemu::BlockStats {
    let stats = qmp.query_blockstats().await.unwrap();
    stats
        .iter()
        .find(|s| {
            s.qdev
                .as_deref()
                .is_some_and(|q| q.starts_with("/machine/peripheral/disk0-dev"))
        })
        .unwrap_or_else(|| panic!("no disk0-dev in {stats:?}"))
        .clone()
}

#[tokio::test]
async fn blockstats_count_writes_to_the_disk() {
    let host = host();
    let (_tmp, mut child, paths) = launch(&host).await;
    let qmp = QmpClient::connect(&paths.qmp_socket).await.unwrap();
    qmp.cont().await.unwrap();

    let before = disk0_stats(&qmp).await;
    // -blockdev로 붙인 디스크는 device 이름이 없고 맨 위 노드가 disk0이다.
    assert_eq!(before.device, "");
    assert_eq!(before.node_name.as_deref(), Some("disk0"));

    // 게스트 대신 장치의 블록 백엔드에 직접 쓴다. qemu-io의 aio_write는 장치처럼 I/O를 센다.
    // virtio-blk-pci는 백엔드가 자식 장치 virtio-backend에 있어 그 qdev 경로를 준다.
    for io in ["aio_write -q 0 64k", "aio_flush"] {
        let cmd = format!(r#"qemu-io -d /machine/peripheral/disk0-dev/virtio-backend "{io}""#);
        let out = qmp
            .execute(
                "human-monitor-command",
                Some(serde_json::json!({ "command-line": cmd })),
            )
            .await
            .unwrap();
        // HMP 오류는 QMP 오류가 아닌 출력 문자열로 온다.
        assert_eq!(out, "", "{cmd}");
    }
    let after = disk0_stats(&qmp).await;
    assert!(
        after.wr_bytes >= before.wr_bytes + 65536,
        "{before:?} -> {after:?}"
    );
    assert!(after.wr_operations > before.wr_operations, "{after:?}");

    qmp.quit().await.unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("qemu did not exit within 10s")
        .unwrap();
    assert!(exit.success(), "qemu exited with {exit}");
}

/// x86_64 TCG에서 Secure Boot 펌웨어를 고를 수 있으면 그 쌍. Linux는 descriptor로 찾고(`ovmf`의 MS 키 등록 펌웨어),
/// macOS는 Homebrew의 `edk2-x86_64-secure-code.fd`(descriptor에 `enrolled-keys`가 없어 discover는 고르지 않는다)를
/// 쓴다. `qemu-system-x86_64`나 펌웨어가 없으면 None이다.
fn secure_boot_x86_host() -> Option<HostProfile> {
    let found = std::process::Command::new("qemu-system-x86_64")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !found {
        return None;
    }
    let pair = if cfg!(target_os = "macos") {
        let share = PathBuf::from(
            orbivisor_types::legacy::env("QEMU_SHARE")
                .unwrap_or_else(|| "/opt/homebrew/share/qemu".into()),
        );
        orbivisor_qemu::FirmwarePair {
            code: share.join("edk2-x86_64-secure-code.fd"),
            vars_template: share.join("edk2-i386-vars.fd"),
        }
    } else {
        let dirs = orbivisor_qemu::firmware::SYSTEM_DIRS.map(PathBuf::from);
        orbivisor_qemu::firmware::discover(&dirs, Arch::X86_64)?
    };
    if !pair.code.exists() || !pair.vars_template.exists() {
        return None;
    }
    Some(HostProfile {
        vfio: false,
        mem_merge: true,
        tcg_tb_size_mib: 0,
        confidential: Default::default(),
        arch: Arch::X86_64,
        accel: orbivisor_qemu::Accel::Tcg,
        qemu_binary: PathBuf::from("qemu-system-x86_64"),
        uefi_code: PathBuf::new(),
        uefi_vars_template: pair.vars_template.clone(),
        secure_boot: Some(pair),
        box_image: None,
        ft_qemu: None,
    })
}

/// Secure Boot q35: `smm=on`과 secure pflash로 Secure Boot 펌웨어가 켜져 돈다(SMM이 없으면 펌웨어가 멈춘다).
#[tokio::test]
async fn secure_boot_firmware_runs_with_smm_and_secure_flash() {
    let Some(host) = secure_boot_x86_host() else {
        eprintln!("no x86_64 QEMU or Secure Boot firmware; skipping");
        return;
    };
    let tmp = tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/tmp")
        .unwrap();
    let id = Uuid::now_v7();
    let paths = RuntimePaths::new(tmp.path(), id).unwrap();
    std::fs::create_dir_all(&paths.dir).unwrap();
    let pair = host.secure_boot.clone().unwrap();
    std::fs::copy(&pair.vars_template, &paths.uefi_vars).unwrap();
    let disk = tmp.path().join("root.qcow2");
    let status = std::process::Command::new("qemu-img")
        .args(["create", "-q", "-f", "qcow2"])
        .arg(&disk)
        .arg("1G")
        .status()
        .unwrap();
    assert!(status.success());
    let spec = VmRuntimeSpec {
        machine: orbivisor_types::vm::MachineType::Q35,
        cpu: CpuSpec {
            model: CpuModel::Max,
            ..spec(id, disk.clone()).cpu
        },
        secure_boot: true,
        ..spec(id, disk)
    };
    let args = build_cmdline(&spec, &host, &paths).unwrap();
    assert!(
        args.contains(&"q35,smm=on,accel=tcg".to_string()),
        "{args:?}"
    );
    let mut child = tokio::process::Command::new(&host.qemu_binary)
        .args(&args)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_for(&paths.qmp_socket).await;
    let qmp = QmpClient::connect(&paths.qmp_socket).await.unwrap();
    assert_eq!(qmp.qom_get("/machine", "smm").await.unwrap(), "on");
    assert_eq!(
        qmp.qom_get("/machine/system.flash0", "secure")
            .await
            .unwrap(),
        true
    );
    qmp.cont().await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(qmp.query_status().await.unwrap(), RunState::Running);
    qmp.quit().await.unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("qemu did not exit within 10s")
        .unwrap();
    assert!(exit.success(), "qemu exited with {exit}");
}
