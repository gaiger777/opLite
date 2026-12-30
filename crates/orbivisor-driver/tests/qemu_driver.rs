//! 실제 QEMU를 띄우는 드라이버 통합 테스트. `cargo test -p orbivisor-driver --features qemu-it`
//! macOS(Apple Silicon)는 `brew install qemu`, Linux는 `apt install qemu-system ovmf qemu-efi-aarch64 qemu-utils`가 필요하다.
#![cfg(feature = "qemu-it")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_driver::{
    ActualState, BackupTarget, DirStorage, EventKind, Hypervisor, HypervisorEvent, QemuConfig,
    QemuHypervisor, RuntimeStatus, StopMode, Storage, VolumeSource,
};
use orbivisor_qemu::{Accel, HostProfile};
use orbivisor_types::cloud_init::CloudInitSeed;
use orbivisor_types::runtime::{
    DiskKind, HOTPLUG_PORTS, HotplugLayout, ImageFormat, NicBackend, RuntimeCdrom, RuntimeDisk,
    RuntimeMedium, RuntimeNic, VmRuntimeSpec,
};
use orbivisor_types::vm::{Arch, CpuModel, CpuSpec, DiskBus, Firmware, MachineType, NicModel};
use tokio::sync::broadcast;
use uuid::Uuid;

fn config(root: &Path) -> QemuConfig {
    let share = orbivisor_types::legacy::env("QEMU_SHARE")
        .unwrap_or_else(|| "/opt/homebrew/share/qemu".into());
    QemuConfig {
        host: HostProfile::native(Path::new(&share)),
        run_dir: root.join("run"),
        state_dir: root.join("state"),
        net: None,
        // systemd가 있는 Linux(CI)에서 `ORBIVISOR_TEST_SYSTEMD=1`로 스코프 실행까지 확인한다.
        systemd_scope: std::env::var_os("ORBIVISOR_TEST_SYSTEMD").is_some(),
        sandbox: false,
        user: Default::default(),
        mcs: Default::default(),
        core_sched: false,
        swtpm: Default::default(),
        confidential: Default::default(),
    }
}

fn spec() -> VmRuntimeSpec {
    VmRuntimeSpec {
        tpm_key: None,
        gpus: Vec::new(),
        shares: vec![],
        guest_os: None,
        scsi_controller: false,
        id: Uuid::now_v7(),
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
        disks: vec![],
        nics: vec![],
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

fn short_tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/tmp")
        .unwrap()
}

async fn next_event_for(rx: &mut broadcast::Receiver<HypervisorEvent>, id: Uuid) -> EventKind {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = rx.recv().await.unwrap();
            if ev.id == id {
                return ev.kind;
            }
        }
    })
    .await
    .expect("no event within 10s")
}

#[tokio::test]
async fn start_inspect_and_force_stop() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let mut rx = hv.subscribe();
    let vm = spec();

    hv.start(&vm, None).await.unwrap();
    assert_eq!(next_event_for(&mut rx, vm.id).await, EventKind::Started);
    hv.start(&vm, None).await.unwrap(); // 이미 실행 중이면 그대로 성공

    let st = hv.inspect(vm.id).await.unwrap().expect("running");
    assert_eq!(st.status, RuntimeStatus::Running);
    assert!(st.pid > 0);
    assert_eq!(hv.list().await.unwrap().len(), 1);
    assert!(hv.console_endpoint(vm.id).await.unwrap().exists());

    hv.stop(vm.id, StopMode::Force).await.unwrap();
    assert_eq!(
        next_event_for(&mut rx, vm.id).await,
        EventKind::Stopped {
            guest_initiated: false
        }
    );
    assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
    assert!(!tmp.path().join("run/vm").join(vm.id.to_string()).exists());
    assert!(
        tmp.path()
            .join("state/vm")
            .join(vm.id.to_string())
            .join("uefi-vars.fd")
            .exists()
    );
}

/// 계획 98-1: Linux에서 QEMU가 seccomp를 받으면 VM QEMU는 필터 모드(`Seccomp: 2`)로, 시험(= opld)과 다른 세션에서 돈다
/// (`-daemonize` 없이 띄운다). seccomp 없이 빌드한 QEMU면 건너뛴다.
#[tokio::test]
async fn vm_qemu_runs_under_seccomp_in_its_own_session() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let tmp = short_tempdir();
    let mut cfg = config(tmp.path());
    if !orbivisor_driver::sandbox_supported(&cfg.host.qemu_binary).await {
        eprintln!("this QEMU has no seccomp; skipping");
        return;
    }
    cfg.sandbox = true;
    let hv = QemuHypervisor::new(cfg).await.unwrap();
    let vm = spec();
    hv.start(&vm, None).await.unwrap();
    let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    assert!(status.lines().any(|l| l == "Seccomp:\t2"), "{status}");
    // `/proc/<pid>/stat`의 ")" 뒤: 상태 부모 그룹 세션
    let session = |pid: &str| -> String {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let rest = &stat[stat.rfind(')').unwrap() + 2..];
        rest.split_whitespace().nth(3).unwrap().to_string()
    };
    assert_ne!(session(&pid.to_string()), session("self"));
    assert_eq!(session(&pid.to_string()), pid.to_string());
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 계획 99 §2: core scheduling을 하는 노드(SMT·5.14+)면 VM QEMU는 시험(= opld)과 다른 자기 쿠키를 갖는다. 못 하면 건너뛴다.
#[tokio::test]
async fn vm_qemu_gets_its_own_core_scheduling_cookie() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let state = orbivisor_driver::core_sched::resolve(true);
    if state != orbivisor_types::node::CoreScheduling::On {
        eprintln!("no core scheduling here ({state:?}); skipping");
        return;
    }
    let tmp = short_tempdir();
    let mut cfg = config(tmp.path());
    cfg.core_sched = true;
    let hv = QemuHypervisor::new(cfg).await.unwrap();
    let vm = spec();
    hv.start(&vm, None).await.unwrap();
    let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
    let own = orbivisor_driver::core_sched::cookie(0).unwrap();
    let qemu = orbivisor_driver::core_sched::cookie(pid as i32).unwrap();
    assert_ne!(qemu, 0);
    assert_ne!(qemu, own);
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 계획 98-5: root인 opld가 사용자를 내리게 하면(`nobody`) VM QEMU는 그 사용자로 돌고, 넘겨받은 디스크로는 그대로 돌며
/// 실행 중에도 디스크를 붙이지만, 넘기지 않은 root 파일은 열지 못한다. root가 아니거나 Linux가 아니면 건너뛴다.
#[tokio::test]
async fn vm_qemu_drops_to_an_unprivileged_user() {
    let tmp = short_tempdir();
    let mut cfg = config(tmp.path());
    cfg.user = orbivisor_driver::qemu_user::resolve(&cfg.host.qemu_binary, "nobody").await;
    let orbivisor_driver::QemuUser::Drop { uid, .. } = cfg.user else {
        eprintln!("cannot drop to nobody here ({:?}); skipping", cfg.user);
        return;
    };
    cfg.sandbox = orbivisor_driver::sandbox_supported(&cfg.host.qemu_binary).await;
    let hv = QemuHypervisor::new(cfg).await.unwrap();
    let mut vm = with_qcow2_disk(spec(), &tmp.path().join("disk0.qcow2"));
    vm.hotplug = Some(hot_layout());
    hv.start(&vm, None).await.unwrap();
    let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    assert!(
        status
            .lines()
            .any(|l| l == format!("Uid:\t{uid}\t{uid}\t{uid}\t{uid}")),
        "{status}"
    );

    let hot = with_qcow2_disk(spec(), &tmp.path().join("disk1.qcow2")).disks[0].clone();
    hv.add_disk(vm.id, 1, &hot, 0).await.unwrap();
    assert!(has_device(&hv, vm.id, "disk1-dev").await);
    let secret = tmp.path().join("secret.raw");
    std::fs::write(&secret, b"root only").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let out = hv
        .human_monitor_command(
            vm.id,
            &format!(
                "drive_add 0 if=none,id=stolen,format=raw,file={}",
                secret.display()
            ),
        )
        .await
        .unwrap();
    assert!(out.contains("Permission denied"), "{out}");
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// QEMU가 연 파일들(`/proc/<pid>/fd`의 링크)
fn open_files(pid: u32) -> Vec<PathBuf> {
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .collect()
}

/// 디스크는 opld가 열어 넘긴다(계획 98-2): QEMU의 블록 노드는 `/dev/fdset/N`이고 디스크 파일을 하나만 쥐고 있다.
#[tokio::test]
async fn disks_are_passed_as_descriptors() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let disk = tmp.path().join("d.qcow2");
    let made = std::process::Command::new("qemu-img")
        .args(["create", "-q", "-f", "qcow2"])
        .arg(&disk)
        .arg("16M")
        .status()
        .unwrap();
    assert!(made.success());
    let mut vm = spec();
    vm.disks.push(RuntimeDisk {
        shared: false,
        secrets: Default::default(),
        read_only: false,
        serial: None,
        wwn: None,
        path: disk.clone(),
        kind: DiskKind::File,
        rbd: None,
        format: ImageFormat::Qcow2,
        bus: DiskBus::VirtioBlk,
        boot_order: None,
        discard: false,
    });
    hv.start(&vm, None).await.unwrap();
    let block = hv.human_monitor_command(vm.id, "info block").await.unwrap();
    assert!(
        block.contains("/dev/fdset/100") && !block.contains("d.qcow2"),
        "{block}"
    );
    if cfg!(target_os = "linux") {
        let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
        // 넘긴 원본은 켠 뒤 닫았다: 노드가 쥔 복제 하나만 남는다(원본이 남으면 디스크를 떼도 잠금이 남는다).
        let held = open_files(pid);
        assert_eq!(held.iter().filter(|f| **f == disk).count(), 1, "{held:?}");
    }
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 계획 103 §4·§5: 암호화 볼륨(qcow2 내장 LUKS·raw LUKS)을 저장소가 만들고 QEMU가 봉한 secret으로 연다. 게스트 쪽에서 쓴 표시
/// 글이 파일에는 평문으로 없고, 켠 뒤 마스터 키 파일은 지워졌으며 명령줄에 문구가 없다. 꺼진 뒤 문구로 다시 읽힌다.
#[tokio::test]
async fn encrypted_disks_open_with_sealed_secrets() {
    use orbivisor_types::disk_key::{Dek, DiskSecret};
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let pool = orbivisor_types::resource::Resource::new(
        "local",
        orbivisor_types::storage::StoragePoolSpec {
            backend: orbivisor_types::storage::PoolBackend::Dir {
                path: tmp.path().join("pool"),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    std::fs::create_dir_all(tmp.path().join("pool")).unwrap();
    let storage = DirStorage::new("qemu-img", "/nonexistent");
    let mut vm = spec();
    let mut keys = Vec::new();
    for format in [ImageFormat::Qcow2, ImageFormat::Raw] {
        let key = DiskSecret::from(&Dek::generate());
        let path = storage
            .create_encrypted_volume(&pool, Uuid::now_v7(), 16 << 20, format, &key)
            .await
            .unwrap();
        let mut disk = RuntimeDisk {
            shared: false,
            secrets: Default::default(),
            read_only: false,
            serial: None,
            wwn: None,
            path: path.clone(),
            kind: DiskKind::File,
            rbd: None,
            format,
            bus: DiskBus::VirtioBlk,
            boot_order: None,
            discard: false,
        };
        disk.secrets.image = Some(key.clone());
        vm.disks.push(disk);
        keys.push((path, format, key));
    }
    hv.start(&vm, None).await.unwrap();
    let run = tmp.path().join("run/vm").join(vm.id.to_string());
    assert!(
        !run.join("master.key").exists(),
        "the master key file is left"
    );
    let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
    let cmdline = std::process::Command::new("ps")
        .args(["-ww", "-o", "args=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let cmdline = String::from_utf8_lossy(&cmdline.stdout).to_string();
    assert!(cmdline.contains("secret,id=master0"), "{cmdline}");
    for (i, (_, _, key)) in keys.iter().enumerate() {
        assert!(
            !cmdline.contains(key.expose()),
            "passphrase on the command line"
        );
        let out = hv
            .human_monitor_command(
                vm.id,
                &format!(
                    "qemu-io -d /machine/peripheral/disk{i}-dev/virtio-backend \"write -P 0x5a 1M 1M\""
                ),
            )
            .await
            .unwrap();
        assert!(!out.contains("rror"), "{out}");
    }
    hv.stop(vm.id, StopMode::Force).await.unwrap();
    let marker = [b'Z'; 64];
    for (path, format, key) in &keys {
        let bytes = std::fs::read(path).unwrap();
        assert!(
            !bytes.windows(64).any(|w| w == marker),
            "{format:?} volume holds plaintext"
        );
        let secret = tmp.path().join("pass");
        std::fs::write(&secret, key.expose()).unwrap();
        let driver = match format {
            ImageFormat::Qcow2 => "driver=qcow2,encrypt.key-secret=s0",
            ImageFormat::Raw => "driver=luks,key-secret=s0",
        };
        let read = std::process::Command::new("qemu-io")
            .args([
                "--object",
                &format!("secret,id=s0,file={},format=raw", secret.display()),
                "--image-opts",
                &format!("{driver},file.filename={}", path.display()),
                "-c",
                "read -P 0x5a 1M 1M",
            ])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(read.success(), "{format:?} volume does not read back");
    }
}

/// 게스트 감시를 켠 VM은 게스트 에이전트(QGA) 채널을 달고 뜬다(QEMU가 장치 인자를 받는다). 게스트 OS가 없어
/// `guest_ping`은 3초 기다린 뒤 false다. 채널 없이 띄운 VM은 오류다.
#[tokio::test]
async fn guest_agent_channel_without_a_guest_does_not_answer() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let plain = spec();
    let watched = VmRuntimeSpec {
        guest_agent: true,
        agent_port: false,
        tools_cd: false,
        tools_iso: None,
        ..spec()
    };
    hv.start(&plain, None).await.unwrap();
    hv.start(&watched, None).await.unwrap();

    assert!(hv.guest_ping(plain.id).await.is_err());
    let asked = std::time::Instant::now();
    assert!(!hv.guest_ping(watched.id).await.unwrap());
    assert!(
        asked.elapsed() >= Duration::from_secs(2),
        "{:?}",
        asked.elapsed()
    );
    // 다시 불러도 같다(앞 연결이 남긴 것이 없다).
    assert!(!hv.guest_ping(watched.id).await.unwrap());

    hv.stop(plain.id, StopMode::Force).await.unwrap();
    hv.stop(watched.id, StopMode::Force).await.unwrap();
    assert_eq!(hv.guest_ping(watched.id).await.ok(), None);
}

/// 게스트 OS가 없으면(채널은 있음) 에이전트 호출이 모두 물러선다: 정보는 `GuestAgent` 오류, 에이전트 종료는 ACPI로
/// 넘어가고, 얼려 찍는 스냅샷은 얼리지 못한 이유와 함께 찍힌다.
#[tokio::test]
async fn agent_calls_without_a_guest_fall_back() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let disk = tmp.path().join("disk0.qcow2");
    let vm = with_qcow2_disk(
        VmRuntimeSpec {
            guest_agent: true,
            agent_port: false,
            tools_cd: false,
            tools_iso: None,
            ..spec()
        },
        &disk,
    );
    hv.start(&vm, None).await.unwrap();
    let err = hv.guest_info(vm.id).await.unwrap_err();
    assert!(
        matches!(err, orbivisor_driver::DriverError::GuestAgent(_)),
        "{err}"
    );
    let err = hv.set_user_password(vm.id, "root", "pw").await.unwrap_err();
    assert!(!err.to_string().contains("pw"), "{err}");
    let q = hv.snapshot_save(vm.id, "q", false, true).await.unwrap();
    assert!(q.warning().is_some(), "{q:?}");
    assert_eq!(image_info(&disk).0, ["q"]);
    assert!(
        !tmp.path()
            .join("run/vm")
            .join(vm.id.to_string())
            .join("fsfrozen")
            .exists()
    );
    // ACPI로 넘어가 요청만 보낸다(펌웨어만 도는 VM은 꺼지지 않을 수 있다).
    hv.stop(vm.id, StopMode::Agent).await.unwrap();
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 실제 swtpm(`vtpm-it`, Linux CI의 swtpm·swtpm-tools): TPM VM을 켜면 `swtpm_setup`이 상태를 만들고 QEMU에 emulator
/// TPM이 붙는다. 끄면 swtpm도 끝나고, 다시 켜면 같은 상태 파일을 쓴다.
#[cfg(feature = "vtpm-it")]
#[tokio::test]
async fn a_tpm_vm_runs_with_its_own_swtpm() {
    use orbivisor_types::runtime::RuntimeTpm;

    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let mut vm = VmRuntimeSpec {
        tpm: Some(RuntimeTpm {
            fresh: true,
            epoch: 0,
        }),
        ..spec()
    };
    hv.start(&vm, None).await.unwrap();
    let state = tmp.path().join("state");
    let permall = orbivisor_driver::tpm_state_path(&state, vm.id);
    let first = std::fs::read(&permall).unwrap();
    assert!(!first.is_empty());
    let info = hv.human_monitor_command(vm.id, "info tpm").await.unwrap();
    assert!(info.contains("emulator"), "{info}");
    let run = tmp.path().join("run/vm").join(vm.id.to_string());
    let pid: u32 = std::fs::read_to_string(run.join("swtpm.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(process_exists(pid));
    hv.stop(vm.id, StopMode::Force).await.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while process_exists(pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "swtpm {pid} outlived its QEMU"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 다시 켜면(이번에는 fresh가 아님) 같은 TPM이다.
    vm.tpm = Some(RuntimeTpm {
        fresh: false,
        epoch: 0,
    });
    hv.start(&vm, None).await.unwrap();
    let info = hv.human_monitor_command(vm.id, "info tpm").await.unwrap();
    assert!(info.contains("emulator"), "{info}");
    hv.stop(vm.id, StopMode::Force).await.unwrap();
    assert!(!std::fs::read(&permall).unwrap().is_empty());
    assert!(
        hv.firmware_caps().await.tpm,
        "swtpm and the emulator backend are installed"
    );
}

#[tokio::test]
async fn reattaches_after_driver_restart() {
    let tmp = short_tempdir();
    let vm = spec();
    let pid = {
        let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
        hv.start(&vm, None).await.unwrap();
        hv.inspect(vm.id).await.unwrap().unwrap().pid
        // 드라이버(= opld)가 내려간다. QEMU는 분리되어 있으므로 계속 돌아야 한다.
    };

    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let st = hv
        .inspect(vm.id)
        .await
        .unwrap()
        .expect("VM should survive driver restart");
    assert_eq!(st.pid, pid);
    assert_eq!(st.status, RuntimeStatus::Running);

    hv.stop(vm.id, StopMode::Force).await.unwrap();
    assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
}

#[tokio::test]
async fn reports_crash_when_qemu_is_killed() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let vm = spec();
    hv.start(&vm, None).await.unwrap();
    let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
    let mut rx = hv.subscribe();

    let status = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .unwrap();
    assert!(status.success());

    assert_eq!(next_event_for(&mut rx, vm.id).await, EventKind::Crashed);
    assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
    assert!(!tmp.path().join("run/vm").join(vm.id.to_string()).exists());
}

fn signal(sig: &str, pid: u32) -> bool {
    std::process::Command::new("kill")
        .args([sig, &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn process_exists(pid: u32) -> bool {
    signal("-0", pid)
}

/// 테스트가 중간에 실패해도 멈춰 둔 QEMU가 남지 않게 drop에서 SIGKILL을 보낸다.
/// 이미 끝났으면 pid가 재사용됐을 수 있으므로 아무것도 하지 않는다.
struct KillOnDrop(u32);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if process_exists(self.0) {
            signal("-KILL", self.0);
        }
    }
}

/// 드라이버 A로 VM을 띄우고 A를 내린 뒤 QEMU를 SIGSTOP한다. 재시작한 opld가 멈춘 VM을 만나는 상황이다.
async fn start_then_stop_process(root: &Path, vm: &VmRuntimeSpec) -> (u32, KillOnDrop) {
    let pid = {
        let a = QemuHypervisor::new(config(root)).await.unwrap();
        a.start(vm, None).await.unwrap();
        a.inspect(vm.id).await.unwrap().unwrap().pid
    };
    let guard = KillOnDrop(pid);
    assert!(signal("-STOP", pid));
    (pid, guard)
}

fn unresponsive(id: Uuid, pid: u32) -> ActualState {
    ActualState {
        id,
        pid,
        status: RuntimeStatus::Other("unresponsive".into()),
    }
}

#[tokio::test]
async fn start_does_not_destroy_unresponsive_running_vm() {
    let tmp = short_tempdir();
    let vm = spec();
    let run_dir = tmp.path().join("run/vm").join(vm.id.to_string());
    let (pid, _guard) = start_then_stop_process(tmp.path(), &vm).await;

    // 멈춘 QEMU는 QMP에 답하지 않는다. 살아 있으므로 파일을 지우지 않고 등록하지 않지만,
    // 조회에는 pidfile 잠금 소유자(= QEMU) pid와 함께 드러난다.
    let b = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    assert!(run_dir.exists());
    assert_eq!(
        b.inspect(vm.id).await.unwrap(),
        Some(unresponsive(vm.id, pid))
    );

    // 새로 띄우거나 파일을 지우지 않고, 다시 시도할 수 있는 오류로 끝난다.
    let err = b.start(&vm, None).await.unwrap_err();
    assert!(err.is_transient(), "{err:?}");
    assert!(run_dir.join("qemu.pid").exists());
    assert!(run_dir.join("qmp.sock").exists());
    assert!(process_exists(pid));

    assert!(signal("-CONT", pid));
    b.start(&vm, None).await.unwrap();
    let st = b.inspect(vm.id).await.unwrap().expect("reattached");
    assert_eq!(st.pid, pid);
    assert_eq!(st.status, RuntimeStatus::Running);

    b.stop(vm.id, StopMode::Force).await.unwrap();
    assert_eq!(b.inspect(vm.id).await.unwrap(), None);
    assert!(!run_dir.exists());
}

#[tokio::test]
async fn force_stop_kills_unresponsive_qemu() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let vm = spec();
    hv.start(&vm, None).await.unwrap();
    let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
    let _guard = KillOnDrop(pid);
    let mut rx = hv.subscribe();
    assert!(signal("-STOP", pid));
    // QMP에 답하지 않아도 살아 있는 VM으로 드러난다.
    assert_eq!(
        hv.inspect(vm.id).await.unwrap(),
        Some(unresponsive(vm.id, pid))
    );

    tokio::time::timeout(Duration::from_secs(30), hv.stop(vm.id, StopMode::Force))
        .await
        .expect("force stop took longer than 30s")
        .unwrap();
    // SHUTDOWN 이벤트 없이 죽였으므로 Crashed로 보고된다.
    assert_eq!(next_event_for(&mut rx, vm.id).await, EventKind::Crashed);
    // launchd/init이 회수할 때까지 잠시 걸릴 수 있다.
    let mut gone = false;
    for _ in 0..100 {
        if !process_exists(pid) {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone, "QEMU {pid} is still alive");
    assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
    assert!(!tmp.path().join("run/vm").join(vm.id.to_string()).exists());
}

#[tokio::test]
async fn force_stop_after_restart_kills_stopped_qemu() {
    let tmp = short_tempdir();
    let vm = spec();
    let run_dir = tmp.path().join("run/vm").join(vm.id.to_string());
    let (pid, _guard) = start_then_stop_process(tmp.path(), &vm).await;

    let b = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    assert_eq!(b.list().await.unwrap(), vec![unresponsive(vm.id, pid)]);
    // QMP 없이는 ACPI 요청을 보낼 수 없다.
    assert!(
        b.stop(vm.id, StopMode::Acpi)
            .await
            .unwrap_err()
            .is_transient()
    );

    tokio::time::timeout(Duration::from_secs(30), b.stop(vm.id, StopMode::Force))
        .await
        .expect("force stop took longer than 30s")
        .unwrap();
    let mut gone = false;
    for _ in 0..100 {
        if !process_exists(pid) {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone, "QEMU {pid} is still alive");
    assert!(!run_dir.exists());
    assert_eq!(b.inspect(vm.id).await.unwrap(), None);
    assert!(b.list().await.unwrap().is_empty());
}

/// `path`에 OS 없는 1GiB qcow2 디스크를 만들어 VM 스펙에 붙인다.
fn with_qcow2_disk(mut vm: VmRuntimeSpec, path: &Path) -> VmRuntimeSpec {
    let status = std::process::Command::new("qemu-img")
        .args(["create", "-q", "-f", "qcow2"])
        .arg(path)
        .arg("1G")
        .status()
        .unwrap();
    assert!(status.success());
    vm.disks.push(RuntimeDisk {
        shared: false,
        secrets: Default::default(),
        read_only: false,
        serial: None,
        wwn: None,
        path: path.to_path_buf(),
        kind: DiskKind::File,
        rbd: None,
        format: ImageFormat::Qcow2,
        bus: DiskBus::VirtioBlk,
        boot_order: None,
        discard: false,
    });
    vm
}

/// 디스크 이미지의 내부 스냅샷 이름과 가상 크기 (QEMU가 쓰는 중이어도 읽는다)
fn image_info(path: &Path) -> (Vec<String>, u64) {
    let out = std::process::Command::new("qemu-img")
        .args(["info", "-U", "--output=json"])
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let tags = info["snapshots"]
        .as_array()
        .map(|s| {
            s.iter()
                .map(|s| s["name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default();
    (tags, info["virtual-size"].as_u64().unwrap())
}

#[tokio::test]
async fn snapshots_of_running_vm_and_start_restoring_memory() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let disk = tmp.path().join("disk0.qcow2");
    let vm = with_qcow2_disk(spec(), &disk);
    hv.start(&vm, None).await.unwrap();

    // 실행 중 크기 늘리기
    hv.block_resize(vm.id, 0, 2 << 30).await.unwrap();
    assert_eq!(image_info(&disk).1, 2 << 30);

    // 메모리 스냅샷: 저장하는 동안 멈췄다가 다시 실행된다.
    hv.snapshot_save(vm.id, "mem", true, false).await.unwrap();
    let st = hv.inspect(vm.id).await.unwrap().unwrap();
    assert_eq!(st.status, RuntimeStatus::Running);
    // 디스크만 스냅샷
    hv.snapshot_save(vm.id, "disk", false, false).await.unwrap();
    assert_eq!(image_info(&disk).0, ["mem", "disk"]);
    hv.snapshot_delete(vm.id, "disk").await.unwrap();
    // 없는 태그를 지워도 성공한다.
    hv.snapshot_delete(vm.id, "disk").await.unwrap();
    assert_eq!(image_info(&disk).0, ["mem"]);

    hv.stop(vm.id, StopMode::Force).await.unwrap();
    assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
    let mut rx = hv.subscribe();

    // 없는 태그를 불러오면 QEMU를 끝내고 다시 시도하지 않을 오류로 끝난다.
    let err = hv.start(&vm, Some("nope")).await.unwrap_err();
    assert!(
        matches!(
            err,
            orbivisor_driver::DriverError::Qmp(orbivisor_qemu::QmpError::JobFailed { .. })
        ),
        "{err:?}"
    );
    assert!(!err.is_transient());
    assert_eq!(next_event_for(&mut rx, vm.id).await, EventKind::Started);
    assert!(matches!(
        next_event_for(&mut rx, vm.id).await,
        EventKind::Stopped { .. } | EventKind::Crashed
    ));
    assert_eq!(hv.inspect(vm.id).await.unwrap(), None);

    // 메모리 스냅샷을 불러오며 시작하면 실행 상태다.
    hv.start(&vm, Some("mem")).await.unwrap();
    let st = hv.inspect(vm.id).await.unwrap().unwrap();
    assert_eq!(st.status, RuntimeStatus::Running);
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

#[tokio::test]
async fn memory_snapshot_needs_a_disk() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let vm = spec();
    hv.start(&vm, None).await.unwrap();
    let err = hv
        .snapshot_save(vm.id, "mem", true, false)
        .await
        .unwrap_err();
    assert!(
        matches!(err, orbivisor_driver::DriverError::InvalidSpec(_)),
        "{err:?}"
    );
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 다른 QEMU(다른 노드)가 쓰는 이미지로 켜면 잠금 오류로 구분된다(실제 QEMU 문구 확인).
#[tokio::test]
async fn image_locked_by_another_qemu_is_transient() {
    let tmp = short_tempdir();
    let disk = tmp.path().join("disk0.qcow2");
    let vm = with_qcow2_disk(spec(), &disk);
    let a = QemuHypervisor::new(config(&tmp.path().join("a")))
        .await
        .unwrap();
    a.start(&vm, None).await.unwrap();

    // 같은 디스크를 쓰는 다른 VM(systemd 스코프 이름이 겹치지 않게 다른 id)
    let other = VmRuntimeSpec {
        id: Uuid::now_v7(),
        ..vm.clone()
    };
    let b = QemuHypervisor::new(config(&tmp.path().join("b")))
        .await
        .unwrap();
    let err = b.start(&other, None).await.unwrap_err();
    assert!(
        matches!(err, orbivisor_driver::DriverError::ImageLocked(_)),
        "{err:?}"
    );
    assert!(err.is_transient());
    assert_eq!(b.inspect(other.id).await.unwrap(), None);

    // 잠금이 풀리면 켤 수 있다.
    a.stop(vm.id, StopMode::Force).await.unwrap();
    b.start(&other, None).await.unwrap();
    b.stop(other.id, StopMode::Force).await.unwrap();
}

/// `ORBIVISOR_TEST_SYSTEMD=1`(systemd가 있는 Linux)일 때만 확인한다: QEMU가 VM 전용 스코프에서 돌고, 그 스코프는
/// `orbivisord.service` 앞에 묶였다.
#[tokio::test]
async fn qemu_runs_in_its_own_systemd_scope() {
    if std::env::var_os("ORBIVISOR_TEST_SYSTEMD").is_none() {
        return;
    }
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let vm = spec();
    hv.start(&vm, None).await.unwrap();
    let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
    assert!(
        cgroup.contains(&format!("opl-vm-{}.scope", vm.id)),
        "{cgroup}"
    );
    // 호스트가 꺼질 때 orbivisord가 먼저 끝나도록 스코프가 orbivisord.service 앞에 묶였다.
    let show = std::process::Command::new("systemctl")
        .args(["show", "-p", "Before", &format!("opl-vm-{}.scope", vm.id)])
        .output()
        .unwrap();
    let before = String::from_utf8_lossy(&show.stdout);
    assert!(
        before
            .split_whitespace()
            .any(|u| u.ends_with("orbivisord.service")),
        "{before}"
    );
    hv.stop(vm.id, StopMode::Force).await.unwrap();
    // 끝난 스코프가 아직 남아 있어도 시작 전에 지우므로 곧바로 다시 시작할 수 있다.
    hv.start(&vm, None).await.unwrap();
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 이미지에 `qemu-io` 명령 하나(꺼진 VM의 디스크에 쓰기, 읽어 확인하기). `read -P`는 패턴이 다르면 실패한다.
fn qemu_io(path: &Path, cmd: &str) -> bool {
    std::process::Command::new("qemu-io")
        .args(["-f", "qcow2", "-c", cmd])
        .arg(path)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// 디스크 노드마다 비트맵 이름
async fn bitmap_names(hv: &QemuHypervisor, id: Uuid) -> Vec<Vec<String>> {
    hv.backup_bitmaps(id)
        .await
        .unwrap()
        .into_iter()
        .map(|d| d.bitmaps.into_iter().map(|b| b.name).collect())
        .collect()
}

/// 증분 백업: 전체 백업의 시점에 만든 비트맵(qcow2라 VM을 껐다 켜도 남는다) 뒤에 바뀐 블록만 증분
/// 파일에 담기고, 전체·증분 체인을 가져오면 디스크와 같다. 실패하면 앞 비트맵이 남아 다시 할 수 있다.
#[tokio::test]
async fn incremental_backup_holds_only_changed_blocks() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let storage = DirStorage::new("qemu-img", tmp.path().join("pools"));
    let disk = tmp.path().join("disk0.qcow2");
    let vm = with_qcow2_disk(spec(), &disk);
    assert!(qemu_io(&disk, "write -P 0xab 0 1M"));
    hv.start(&vm, None).await.unwrap();

    // 전체 백업: 스냅샷과 비트맵을 한 시점에 만들고 스냅샷을 내보낸다.
    hv.snapshot_save_with_bitmap(vm.id, "full", "opl-a", false)
        .await
        .unwrap();
    let disks = hv.backup_bitmaps(vm.id).await.unwrap();
    assert_eq!(disks.len(), 1);
    assert_eq!(disks[0].node, "disk0");
    let a = &disks[0].bitmaps[0];
    assert_eq!(
        (a.name.as_str(), a.recording, a.inconsistent, a.persistent),
        ("opl-a", true, false, true)
    );
    let full = tmp.path().join("full.qcow2");
    let source = VolumeSource {
        key: None,
        path: disk.clone(),
        format: ImageFormat::Qcow2,
        snapshot: Some("full".into()),
        size_bytes: 1 << 30,
        rbd: None,
    };
    storage.export_volume(&source, true, &full).await.unwrap();
    hv.snapshot_delete(vm.id, "full").await.unwrap();

    // 게스트가 없으므로 VM을 끄고 쓴다. 저장된 비트맵을 연 qemu-io의 쓰기도 비트맵에 남는다.
    hv.stop(vm.id, StopMode::Force).await.unwrap();
    assert!(qemu_io(&disk, "write -P 0xcd 512k 64k"));
    assert!(qemu_io(&disk, "write -P 0xef 600M 64k"));
    hv.start(&vm, None).await.unwrap();
    let a = &hv.backup_bitmaps(vm.id).await.unwrap()[0].bitmaps[0];
    assert_eq!(
        (a.name.as_str(), a.recording, a.inconsistent),
        ("opl-a", true, false)
    );

    // 없는 비트맵에서는 실패하고, 대상 노드를 닫고 비트맵은 그대로다.
    let incr = tmp.path().join("incr.qcow2");
    storage.create_backup_target(&incr, 1 << 30).await.unwrap();
    let targets = [BackupTarget {
        node: "disk0".into(),
        path: incr.clone(),
        size: 1 << 30,
    }];
    let err = hv
        .incremental_backup(vm.id, "opl-x", "opl-b", &targets, false)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("opl-x"), "{err}");
    assert_eq!(bitmap_names(&hv, vm.id).await, [["opl-a"]]);

    hv.incremental_backup(vm.id, "opl-a", "opl-b", &targets, false)
        .await
        .unwrap();
    assert_eq!(bitmap_names(&hv, vm.id).await, [["opl-b"]]);
    hv.stop(vm.id, StopMode::Force).await.unwrap();

    // 증분 파일에는 바뀐 블록만 있다(나머지는 비어 0으로 읽힌다).
    assert!(qemu_io(&incr, "read -P 0xcd 512k 64k"));
    assert!(qemu_io(&incr, "read -P 0xef 600M 64k"));
    assert!(qemu_io(&incr, "read -P 0 0 512k"));
    assert!(std::fs::metadata(&incr).unwrap().len() < 1 << 20);

    let pools = tmp.path().join("restore");
    std::fs::create_dir(&pools).unwrap();
    let pool = orbivisor_types::resource::Resource::new(
        "restore",
        orbivisor_types::storage::StoragePoolSpec {
            backend: orbivisor_types::storage::PoolBackend::Dir { path: pools },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    let restored = storage
        .import_chain(&pool, Uuid::now_v7(), &[incr, full], ImageFormat::Qcow2)
        .await
        .unwrap();
    let same = std::process::Command::new("qemu-img")
        .args(["compare", "-q", "-f", "qcow2", "-F", "qcow2"])
        .args([&restored, &disk])
        .status()
        .unwrap();
    assert!(same.success(), "restored chain differs from the disk");

    // 비트맵 더하기·지우기: 백업 비트맵만 지운다. 같은 `opl-` 무리의 복제 비트맵은 남는다.
    hv.start(&vm, None).await.unwrap();
    // 위의 `opl-b`는 백업 비트맵 모양(`opl-` + id)이 아니라 이름으로 지운다.
    hv.remove_named_bitmaps(vm.id, &["opl-b".into()])
        .await
        .unwrap();
    let keep = orbivisor_types::backup::bitmap_name(Uuid::now_v7());
    let repl = orbivisor_types::replication::replica_bitmap(Uuid::now_v7(), Uuid::now_v7());
    hv.add_bitmaps(vm.id, &keep).await.unwrap();
    hv.add_bitmaps(vm.id, &repl).await.unwrap();
    hv.remove_bitmaps(vm.id, Some(&keep)).await.unwrap();
    let mut left = bitmap_names(&hv, vm.id).await;
    left[0].sort();
    let mut want = vec![keep.clone(), repl.clone()];
    want.sort();
    assert_eq!(left, [want]);
    hv.remove_bitmaps(vm.id, None).await.unwrap();
    assert_eq!(bitmap_names(&hv, vm.id).await, [[repl.clone()]]);
    hv.remove_named_bitmaps(vm.id, &[repl]).await.unwrap();
    assert_eq!(bitmap_names(&hv, vm.id).await, [Vec::<String>::new()]);
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// raw 디스크의 비트맵은 QEMU 안에만 있어 VM을 다시 켜면 사라진다. 바뀐 것이 없으면 증분도 비어 있다.
#[tokio::test]
async fn raw_disk_bitmaps_do_not_survive_a_restart() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let storage = DirStorage::new("qemu-img", tmp.path().join("pools"));
    let disk = tmp.path().join("disk0.raw");
    std::fs::File::create(&disk)
        .unwrap()
        .set_len(64 << 20)
        .unwrap();
    let mut vm = spec();
    vm.disks.push(RuntimeDisk {
        shared: false,
        secrets: Default::default(),
        read_only: false,
        serial: None,
        wwn: None,
        path: disk,
        kind: DiskKind::File,
        rbd: None,
        format: ImageFormat::Raw,
        bus: DiskBus::VirtioBlk,
        boot_order: None,
        discard: false,
    });
    hv.start(&vm, None).await.unwrap();
    hv.add_bitmaps(vm.id, "opl-a").await.unwrap();
    let a = &hv.backup_bitmaps(vm.id).await.unwrap()[0].bitmaps[0];
    assert_eq!((a.name.as_str(), a.persistent), ("opl-a", false));

    let incr = tmp.path().join("incr.qcow2");
    storage.create_backup_target(&incr, 64 << 20).await.unwrap();
    let targets = [BackupTarget {
        node: "disk0".into(),
        path: incr.clone(),
        size: 64 << 20,
    }];
    hv.incremental_backup(vm.id, "opl-a", "opl-b", &targets, false)
        .await
        .unwrap();
    assert_eq!(bitmap_names(&hv, vm.id).await, [["opl-b"]]);
    assert!(qemu_io(&incr, "read -P 0 0 64M"));

    hv.stop(vm.id, StopMode::Force).await.unwrap();
    hv.start(&vm, None).await.unwrap();
    assert_eq!(bitmap_names(&hv, vm.id).await, [Vec::<String>::new()]);
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// QEMU에 SIGTERM을 보내 깨끗이 끝내고(QMP `quit`처럼 비트맵을 이미지에 쓴다) 프로세스가 사라지기를
/// 기다린다. `StopMode::Force`와 달리 오래 걸려도 SIGKILL을 보내지 않는다.
async fn stop_cleanly(hv: &QemuHypervisor, id: Uuid) {
    let pid = hv.inspect(id).await.unwrap().unwrap().pid;
    let mut rx = hv.subscribe();
    assert!(signal("-TERM", pid));
    let stopped = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let ev = rx.recv().await.unwrap();
            if ev.id == id {
                return ev.kind;
            }
        }
    })
    .await
    .expect("QEMU did not stop within 120s");
    assert_eq!(
        stopped,
        EventKind::Stopped {
            guest_initiated: false
        }
    );
    tokio::time::timeout(Duration::from_secs(120), async {
        while process_exists(pid) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("QEMU did not exit within 120s");
}

/// 증분이 0 쓰기(`write -z`, 할당을 푼 것 포함)와 discard도 담는다: 전체 위에 증분을 덮은 체인이 디스크와
/// 같다.
#[tokio::test]
async fn incremental_backup_holds_zeroed_and_discarded_blocks() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let storage = DirStorage::new("qemu-img", tmp.path().join("pools"));
    let disk = tmp.path().join("disk0.qcow2");
    let vm = with_qcow2_disk(spec(), &disk);
    assert!(qemu_io(&disk, "write -P 0xab 0 4M"));
    hv.start(&vm, None).await.unwrap();
    hv.snapshot_save_with_bitmap(vm.id, "full", "opl-a", false)
        .await
        .unwrap();
    let full = tmp.path().join("full.qcow2");
    let source = VolumeSource {
        key: None,
        path: disk.clone(),
        format: ImageFormat::Qcow2,
        snapshot: Some("full".into()),
        size_bytes: 1 << 30,
        rbd: None,
    };
    storage.export_volume(&source, true, &full).await.unwrap();
    hv.snapshot_delete(vm.id, "full").await.unwrap();

    // 실행 중에 더한 persistent 비트맵은 QEMU가 끝날 때 이미지에 쓴다. Force는 부하가 크면 SIGKILL로
    // 떨어져 비트맵을 잃으므로 깨끗이 끝낸다.
    stop_cleanly(&hv, vm.id).await;
    for cmd in [
        "write -z 0 64k",
        "write -z -u 128k 64k",
        "discard 256k 64k",
        "write -P 0xcd 512k 64k",
    ] {
        assert!(qemu_io(&disk, cmd), "{cmd}");
    }
    hv.start(&vm, None).await.unwrap();
    assert!(
        bitmap_names(&hv, vm.id).await[0].contains(&"opl-a".to_string()),
        "bitmap lost — VM was not stopped cleanly"
    );
    let incr = tmp.path().join("incr.qcow2");
    storage.create_backup_target(&incr, 1 << 30).await.unwrap();
    let targets = [BackupTarget {
        node: "disk0".into(),
        path: incr.clone(),
        size: 1 << 30,
    }];
    hv.incremental_backup(vm.id, "opl-a", "opl-b", &targets, false)
        .await
        .unwrap();
    hv.stop(vm.id, StopMode::Force).await.unwrap();

    let pools = tmp.path().join("restore");
    std::fs::create_dir(&pools).unwrap();
    let pool = orbivisor_types::resource::Resource::new(
        "restore",
        orbivisor_types::storage::StoragePoolSpec {
            backend: orbivisor_types::storage::PoolBackend::Dir { path: pools },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    let restored = storage
        .import_chain(&pool, Uuid::now_v7(), &[incr, full], ImageFormat::Qcow2)
        .await
        .unwrap();
    let same = std::process::Command::new("qemu-img")
        .args(["compare", "-q", "-f", "qcow2", "-F", "qcow2"])
        .args([&restored, &disk])
        .status()
        .unwrap();
    assert!(same.success(), "restored chain differs from the disk");
    assert!(qemu_io(&restored, "read -P 0 0 64k"));
    assert!(qemu_io(&restored, "read -P 0 256k 64k"));
}

/// QEMU가 비정상으로 끝나 이미지에 inconsistent로 남은 비트맵이 있어도 꺼진 디스크의 크기를 늘린다
/// (증분 백업의 비트맵을 지운다). 다시 켠 VM에는 그런 비트맵이 남지 않는다.
#[tokio::test]
async fn inconsistent_bitmaps_do_not_block_offline_resize_or_restart() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let pools = tmp.path().join("pool");
    std::fs::create_dir(&pools).unwrap();
    let pool = orbivisor_types::resource::Resource::new(
        "pool",
        orbivisor_types::storage::StoragePoolSpec {
            backend: orbivisor_types::storage::PoolBackend::Dir {
                path: pools.clone(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    let storage = DirStorage::new("qemu-img", tmp.path().join("mnt"));
    let id = Uuid::now_v7();
    let disk = pools.join(format!("{id}.qcow2"));
    let vm = with_qcow2_disk(spec(), &disk);
    let mut rx = hv.subscribe();
    // 깨끗이 끝나면 비트맵을 이미지에 저장하고, 다시 연 QEMU는 그것을 in-use로 표시한 채 쓴다.
    let crash_with_bitmap = async |name: &str, rx: &mut broadcast::Receiver<HypervisorEvent>| {
        hv.start(&vm, None).await.unwrap();
        hv.add_bitmaps(vm.id, name).await.unwrap();
        hv.stop(vm.id, StopMode::Force).await.unwrap();
        hv.start(&vm, None).await.unwrap();
        let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
        assert!(signal("-KILL", pid));
        while next_event_for(rx, vm.id).await != EventKind::Crashed {}
        // Linux에서 pidfile 잠금(POSIX)은 fd를 닫을 때 바로 풀리지만 이미지 잠금(OFD)은 파일의 마지막
        // 참조가 사라질 때 풀려 Crashed 뒤에도 잠깐 남을 수 있다. 프로세스가 사라질 때까지 기다린다.
        tokio::time::timeout(Duration::from_secs(10), async {
            while process_exists(pid) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("killed QEMU did not exit within 10s");
    };
    crash_with_bitmap("opl-a", &mut rx).await;
    // 이미지에 in-use로 남아 qemu-img도 크기를 바꾸지 못한다.
    let out = std::process::Command::new("qemu-img")
        .args(["info", "-U", "--output=json"])
        .arg(&disk)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "qemu-img info: {}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let flags = &info["format-specific"]["data"]["bitmaps"][0]["flags"];
    assert!(
        flags
            .as_array()
            .is_some_and(|f| f.iter().any(|f| f == "in-use")),
        "{info}"
    );

    storage
        .resize_volume(&pool, id, ImageFormat::Qcow2, 2 << 30)
        .await
        .unwrap();
    assert_eq!(image_info(&disk).1, 2 << 30);

    // 다시 inconsistent 비트맵을 남기고 켠다: 지워진다.
    crash_with_bitmap("opl-b", &mut rx).await;
    hv.start(&vm, None).await.unwrap();
    assert_eq!(bitmap_names(&hv, vm.id).await, [Vec::<String>::new()]);
    hv.block_resize(vm.id, 0, 3 << 30).await.unwrap();
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 디스크 하나(켤 때)·NIC 없음, 빈 루트 포트 8개의 핫플러그 배치
fn hot_layout() -> HotplugLayout {
    HotplugLayout {
        disk_slots: Vec::new(),
        scsi_controller: false,
        vcpus: 1,
        max_memory_mib: 256,
        plugged_mib: 0,
        ports: HOTPLUG_PORTS,
        boot_disks: 1,
        boot_nics: 0,
        disk_ports: vec![],
        nic_ports: vec![],
    }
}

fn user_nic() -> RuntimeNic {
    RuntimeNic {
        mac: "52:54:00:12:34:57".parse().unwrap(),
        model: NicModel::Virtio,
        queues: 1,
        backend: NicBackend::User,
    }
}

/// 실행 중인 VM의 id를 준 장치 트리(HMP `info qtree`)에 장치 `id`가 있는지
async fn has_device(hv: &QemuHypervisor, vm: Uuid, id: &str) -> bool {
    let tree = hv.human_monitor_command(vm, "info qtree").await.unwrap();
    tree.contains(&format!("id \"{id}\""))
}

/// 핫플러그 배치로 켠 VM(이 노드의 아키텍처, OS 없음)에 루트 포트로 디스크(qcow2)·NIC(user)를 붙인다. aarch64
/// `virt`는 게스트 없이도 곧바로 떼지고, q35는 게스트가 eject해야 해서 짧은 시간 제한 안에 떼지지 않는다(다시 해도
/// 오류 없이 같다).
#[tokio::test]
async fn disks_and_nics_are_hotplugged_on_root_ports() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let mut vm = with_qcow2_disk(spec(), &tmp.path().join("disk0.qcow2"));
    vm.hotplug = Some(hot_layout());
    hv.start(&vm, None).await.unwrap();

    let hot = with_qcow2_disk(spec(), &tmp.path().join("disk1.qcow2")).disks[0].clone();
    hv.add_disk(vm.id, 1, &hot, 0).await.unwrap();
    hv.add_nic(vm.id, 0, &user_nic(), 1).await.unwrap();
    assert!(has_device(&hv, vm.id, "disk1-dev").await);
    assert!(has_device(&hv, vm.id, "nic0").await);
    // 같은 포트에는 붙일 수 없고, 실패한 디스크는 노드를 남기지 않는다(같은 순번으로 다시 붙는다).
    assert!(hv.add_disk(vm.id, 2, &hot, 1).await.is_err());

    if Arch::native() == Arch::Aarch64 {
        let t = Duration::from_secs(5);
        assert!(hv.remove_disk(vm.id, 1, t).await.unwrap());
        assert!(hv.remove_nic(vm.id, 0, t).await.unwrap());
        assert!(!has_device(&hv, vm.id, "disk1-dev").await);
        assert!(!has_device(&hv, vm.id, "nic0").await);
        // 다시 떼도(이미 없음) 뗀 것이다. 닫은 노드 이름으로 다시 붙는다.
        assert!(hv.remove_disk(vm.id, 1, t).await.unwrap());
        assert!(hv.remove_nic(vm.id, 0, t).await.unwrap());
        hv.add_disk(vm.id, 1, &hot, 2).await.unwrap();
        assert!(has_device(&hv, vm.id, "disk1-dev").await);
    } else {
        let t = Duration::from_secs(2);
        assert!(!hv.remove_disk(vm.id, 1, t).await.unwrap());
        assert!(!hv.remove_disk(vm.id, 1, t).await.unwrap());
        assert!(!hv.remove_nic(vm.id, 0, t).await.unwrap());
        assert!(has_device(&hv, vm.id, "disk1-dev").await);
    }
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 계획 88: virtio-scsi 디스크 컨트롤러로 켠 VM(루트 포트 0개)에 serial·WWN을 단 LUN 셋을 붙이고 가운데 LUN을 뗀다.
/// scsi 떼기는 게스트 없이도 곧바로 된다(q35·virt 모두). 켤 때 단 scsi 디스크도 같은 길로 뗀다.
#[tokio::test]
async fn scsi_luns_are_hotplugged_without_root_ports() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let mut vm = with_qcow2_disk(spec(), &tmp.path().join("disk0.qcow2"));
    vm.disks[0].serial = Some("root-0".into());
    let boot_lun = with_qcow2_disk(spec(), &tmp.path().join("disk1.qcow2")).disks[0].clone();
    vm.disks.push(RuntimeDisk {
        bus: DiskBus::Scsi,
        wwn: Some(orbivisor_types::vm::Wwn(0x5000_0000_0000_0001)),
        ..boot_lun
    });
    vm.hotplug = Some(HotplugLayout {
        ports: 0,
        boot_disks: 2,
        scsi_controller: true,
        ..hot_layout()
    });
    hv.start(&vm, None).await.unwrap();
    let tree = hv.human_monitor_command(vm.id, "info qtree").await.unwrap();
    assert!(tree.contains("id \"vscsi0\""), "{tree}");
    assert!(tree.contains("serial = \"root-0\""), "{tree}");

    for i in 2..5u64 {
        let mut hot =
            with_qcow2_disk(spec(), &tmp.path().join(format!("disk{i}.qcow2"))).disks[0].clone();
        hot.bus = DiskBus::Scsi;
        hot.serial = Some(format!("ov{i:018}"));
        hot.wwn = Some(orbivisor_types::vm::Wwn(0x5000_0000_0000_0000 + i));
        let added = hv.add_disk(vm.id, i as usize, &hot, 255).await.unwrap();
        assert_eq!(added, orbivisor_driver::AddOutcome::Added);
        // 다시 붙이면(중단된 Task 다시 하기) 그대로 둔다.
        let again = hv.add_disk(vm.id, i as usize, &hot, 255).await.unwrap();
        assert_eq!(again, orbivisor_driver::AddOutcome::AlreadyPresent);
    }
    let tree = hv.human_monitor_command(vm.id, "info qtree").await.unwrap();
    for i in 2..5u64 {
        assert!(tree.contains(&format!("id \"disk{i}-dev\"")), "{tree}");
        assert!(tree.contains(&format!("serial = \"ov{i:018}\"")), "{tree}");
        let wwn = format!("({:#x})", 0x5000_0000_0000_0000u64 + i);
        assert!(tree.contains(&wwn), "{tree}");
    }
    assert!(tree.contains("lun = 4 (0x4)"), "{tree}");

    // 가운데(3)와 켤 때 단 LUN(1)을 뗀다: 다른 LUN은 그대로다.
    let t = Duration::from_secs(5);
    assert!(hv.remove_disk(vm.id, 3, t).await.unwrap());
    assert!(hv.remove_disk(vm.id, 1, t).await.unwrap());
    for (i, present) in [(1, false), (2, true), (3, false), (4, true)] {
        assert_eq!(
            has_device(&hv, vm.id, &format!("disk{i}-dev")).await,
            present,
            "disk{i}"
        );
    }
    // 다시 떼도 뗀 것이고, 뗀 번호로 다시 붙는다.
    assert!(hv.remove_disk(vm.id, 3, t).await.unwrap());
    let mut hot = with_qcow2_disk(spec(), &tmp.path().join("disk5.qcow2")).disks[0].clone();
    hot.bus = DiskBus::Scsi;
    hv.add_disk(vm.id, 3, &hot, 255).await.unwrap();
    assert!(has_device(&hv, vm.id, "disk3-dev").await);
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 계획 88-2: 가운데 디스크를 뗀 VM을 받는 쪽처럼 배치의 QEMU 번호(`disk_slots` 0, 2)로 켜면 장치·노드·LUN이 그 번호이고,
/// 디스크 순번으로 부르는 늘리기는 그 번호의 노드를 늘린다. 읽기 전용 디스크는 켤 때도 붙일 때도 읽기 전용이다.
#[tokio::test]
async fn disk_numbers_survive_a_middle_removal_and_read_only_disks() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let mut vm = with_qcow2_disk(spec(), &tmp.path().join("disk0.qcow2"));
    let lun = with_qcow2_disk(spec(), &tmp.path().join("disk2.qcow2")).disks[0].clone();
    vm.disks.push(RuntimeDisk {
        bus: DiskBus::Scsi,
        read_only: true,
        ..lun
    });
    vm.hotplug = Some(HotplugLayout {
        ports: 0,
        boot_disks: 1,
        disk_ports: vec![255],
        scsi_controller: true,
        disk_slots: vec![0, 2],
        ..hot_layout()
    });
    hv.start(&vm, None).await.unwrap();
    let tree = hv.human_monitor_command(vm.id, "info qtree").await.unwrap();
    assert!(
        tree.contains("id \"disk2-dev\"") && !tree.contains("id \"disk1-dev\""),
        "{tree}"
    );
    assert!(tree.contains("lun = 2 (0x2)"), "{tree}");
    let block = hv.human_monitor_command(vm.id, "info block").await.unwrap();
    let line = block
        .lines()
        .find(|l| l.starts_with("disk2"))
        .unwrap_or_default();
    assert!(line.contains("read-only"), "{block}");
    // 순번 1(QEMU 번호 2)을 늘린다 — 읽기 전용이라 QEMU가 거절하는 것까지가 그 노드를 고른 증거다.
    let err = hv.block_resize(vm.id, 1, 2 << 30).await.unwrap_err();
    assert!(
        err.to_string().contains("disk2") || err.to_string().contains("read"),
        "{err}"
    );
    hv.block_resize(vm.id, 0, 2 << 30).await.unwrap();
    // 다음 디스크는 번호 3, 읽기 전용으로 붙인다.
    let mut hot = with_qcow2_disk(spec(), &tmp.path().join("disk3.qcow2")).disks[0].clone();
    hot.bus = DiskBus::Scsi;
    hot.read_only = true;
    hv.add_disk(vm.id, 3, &hot, 255).await.unwrap();
    let block = hv.human_monitor_command(vm.id, "info block").await.unwrap();
    let line = block
        .lines()
        .find(|l| l.starts_with("disk3"))
        .unwrap_or_default();
    assert!(line.contains("read-only"), "{block}");
    assert!(
        hv.remove_disk(vm.id, 2, Duration::from_secs(5))
            .await
            .unwrap()
    );
    assert!(has_device(&hv, vm.id, "disk3-dev").await);
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// 노드 능력: vCPU는 Linux x86_64만, 메모리는 QEMU에 virtio-mem이 있을 때(macOS Homebrew QEMU에는 없고, Linux x86_64에는
/// 있어야 한다).
#[tokio::test]
async fn hotplug_caps_follow_the_arch_and_the_qemu_build() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let caps = hv.hotplug_caps().await;
    assert_eq!(
        caps.cpu,
        cfg!(target_os = "linux") && Arch::native() == Arch::X86_64
    );
    if cfg!(target_os = "macos") {
        assert!(!caps.memory);
    }
    if cfg!(target_os = "linux") && Arch::native() == Arch::X86_64 {
        assert!(caps.memory, "QEMU on Linux x86_64 must have virtio-mem-pci");
    }
}

/// x86 q35를 TCG·BIOS로 띄우는 드라이버 설정. `qemu-system-x86_64`가 없으면 None
fn q35_tcg(root: &Path) -> Option<QemuConfig> {
    let found = std::process::Command::new("qemu-system-x86_64")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    found.then(|| QemuConfig {
        host: HostProfile {
            vfio: false,
            mem_merge: true,
            tcg_tb_size_mib: 0,
            confidential: Default::default(),
            arch: Arch::X86_64,
            accel: Accel::Tcg,
            qemu_binary: "qemu-system-x86_64".into(),
            uefi_code: Default::default(),
            uefi_vars_template: Default::default(),
            secure_boot: None,
            box_image: None,
            ft_qemu: None,
        },
        ..config(root)
    })
}

/// q35(TCG, BIOS, OS 없음)에서 vCPU를 하나 붙인다. 떼기는 게스트가 받아야 해서 시간 안에 끝나지 않고(QEMU 11) QEMU
/// 8.2는 게스트가 ACPI CPU 핫플러그를 켜지 않아 거절하므로(`refused`) 그대로 두 개이며, 다시 해도 오류 없이 같다. 루트 포트에 붙인 디스크도 같다.
#[tokio::test]
async fn a_vcpu_is_hotplugged_on_q35() {
    let tmp = short_tempdir();
    let Some(cfg) = q35_tcg(tmp.path()) else {
        eprintln!("qemu-system-x86_64 not found; skipping");
        return;
    };
    let hv = QemuHypervisor::new(cfg).await.unwrap();
    let mut vm = spec();
    vm.machine = MachineType::Q35;
    vm.firmware = Firmware::Bios;
    vm.cpu = CpuSpec {
        emulator: None,
        policy: Default::default(),
        thread_policy: None,
        flags: Vec::new(),
        sockets: 1,
        cores: 1,
        model: CpuModel::Max,
        max_vcpus: Some(4),
    };
    vm.hotplug = Some(HotplugLayout {
        boot_disks: 0,
        ..hot_layout()
    });
    hv.start(&vm, None).await.unwrap();
    let t = Duration::from_secs(2);
    let cpus = async || {
        let out = hv.human_monitor_command(vm.id, "info cpus").await.unwrap();
        out.matches("CPU #").count()
    };
    assert_eq!(cpus().await, 1);
    assert_eq!(
        hv.set_vcpus(vm.id, &vm.cpu, 1, 2, t).await.unwrap().reached,
        2
    );
    assert_eq!(cpus().await, 2);
    assert_eq!(
        hv.set_vcpus(vm.id, &vm.cpu, 2, 1, t).await.unwrap().reached,
        2
    );
    assert_eq!(
        hv.set_vcpus(vm.id, &vm.cpu, 2, 1, t).await.unwrap().reached,
        2
    );
    assert_eq!(cpus().await, 2);

    // PCIe 장치도 게스트가 eject해야 떼진다. 떼는 중인 장치를 다시 떼도 오류가 아니다.
    let hot = with_qcow2_disk(spec(), &tmp.path().join("disk0.qcow2")).disks[0].clone();
    hv.add_disk(vm.id, 0, &hot, 0).await.unwrap();
    assert!(!hv.remove_disk(vm.id, 0, t).await.unwrap());
    assert!(!hv.remove_disk(vm.id, 0, t).await.unwrap());
    assert!(has_device(&hv, vm.id, "disk0-dev").await);
    hv.stop(vm.id, StopMode::Force).await.unwrap();
}

/// CD-ROM 드라이브 둘(하나는 빈)과 cloud-init 씨앗을 단 VM(이 노드의 아키텍처, OS 없음): 켤 때 실행 디렉터리에 씨앗
/// ISO를 쓰고, 실행 중에 매체를 넣고·바꾸고·뺀다(같은 매체는 할 일이 없다). 매체는 HMP `info block`으로 본다.
#[tokio::test]
async fn cdrom_media_change_and_the_cloud_init_seed() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let image = |name: &str| {
        let path = tmp.path().join(format!("{name}.iso"));
        let bytes =
            orbivisor_qemu::iso9660::build(name, &[("readme.txt", name.as_bytes())]).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let (a, b) = (image("alpha"), image("bravo"));
    let seed = CloudInitSeed {
        instance_id: "iid-0123456789abcdef".into(),
        meta_data: "{\"instance-id\": \"iid-0123456789abcdef\", \"local-hostname\": \"it-vm\"}"
            .into(),
        user_data: "#cloud-config\n{}".into(),
        vendor_data: None,
        network_config: None,
    };
    let mut vm = spec();
    vm.cdroms = vec![
        RuntimeCdrom {
            medium: Some(RuntimeMedium { path: a.clone() }),
            boot_order: Some(1),
        },
        RuntimeCdrom {
            medium: None,
            boot_order: Some(2),
        },
    ];
    vm.cloud_init = Some(seed.clone());
    hv.start(&vm, None).await.unwrap();

    let file = tmp
        .path()
        .join("run/vm")
        .join(vm.id.to_string())
        .join("cidata.iso");
    let want =
        orbivisor_qemu::iso9660::build("cidata", &orbivisor_qemu::iso9660::cidata_files(&seed))
            .unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), want);
    for dev in ["cd0-dev", "cd1-dev", "cidata-dev"] {
        assert!(has_device(&hv, vm.id, dev).await, "{dev}");
    }
    let block = || hv.human_monitor_command(vm.id, "info block");
    // 켤 때 넣은 매체·씨앗도 opld가 열어 넘긴다(계획 98-3): QEMU는 경로를 보지 않고 파일을 쥔다.
    let info = block().await.unwrap();
    assert!(
        info.contains("/dev/fdset/100000") && info.contains("/dev/fdset/100001"),
        "{info}"
    );
    assert!(!info.contains(&a.display().to_string()), "{info}");
    assert!(!info.contains(&file.display().to_string()), "{info}");
    if cfg!(target_os = "linux") {
        let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
        let held = open_files(pid);
        assert!(held.contains(&a) && held.contains(&file), "{held:?}");
    }

    let bravo = RuntimeMedium { path: b.clone() };
    hv.change_medium(vm.id, 1, Some(&bravo)).await.unwrap();
    hv.change_medium(vm.id, 1, Some(&bravo)).await.unwrap();
    hv.change_medium(vm.id, 0, None).await.unwrap();
    // 실행 중 넣은 매체는 opld가 열어 넘긴다(계획 98-3): QEMU는 fdset으로 열고, 꺼낸 매체는 놓는다.
    let info = block().await.unwrap();
    assert!(!info.contains(&a.display().to_string()), "{info}");
    assert!(info.contains("/dev/fdset/"), "{info}");
    let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
    if cfg!(target_os = "linux") {
        let held = open_files(pid);
        assert!(held.contains(&b) && !held.contains(&a), "{held:?}");
    }
    // 뺀 드라이브에 다시 넣는다(닫은 노드 이름으로 다시 연다).
    let alpha = RuntimeMedium { path: a.clone() };
    hv.change_medium(vm.id, 0, Some(&alpha)).await.unwrap();
    if cfg!(target_os = "linux") {
        // 매체 fdset이 쥔 원본 하나와 QEMU가 /dev/fdset으로 연 사본 하나(계획 98-3); 먼저 꺼낸 매체는 남지 않는다.
        let held = open_files(pid);
        assert_eq!(held.iter().filter(|f| **f == a).count(), 2, "{held:?}");
    }
    assert!(hv.change_medium(vm.id, 2, None).await.is_err());

    let mut rx = hv.subscribe();
    hv.stop(vm.id, StopMode::Force).await.unwrap();
    assert!(matches!(
        next_event_for(&mut rx, vm.id).await,
        EventKind::Stopped { .. }
    ));
    assert!(!file.exists());
}

/// 연결 복제 디스크(기반 raw를 상대 경로 backing으로 둔 qcow2 겹층)로 켠다: opld가 헤더의 backing을 찾아 열어 넘기고(HMP
/// `info block`의 `Backing file`이 fdset, QEMU가 기반 파일을 쥠, 기반 파일에 쓰기 잠금을 못 잡음) 펌웨어가 디스크를 읽는다(`rd_bytes > 0`). 끈 뒤 기반
/// 파일은 바이트까지 그대로다.
#[tokio::test]
async fn a_linked_clone_disk_opens_its_backing_file() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let pools = tmp.path().join("pool");
    std::fs::create_dir(&pools).unwrap();
    let pool = orbivisor_types::resource::Resource::new(
        "local",
        orbivisor_types::storage::StoragePoolSpec {
            backend: orbivisor_types::storage::PoolBackend::Dir { path: pools },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    let storage = DirStorage::new("qemu-img", tmp.path().join("mnt"));
    let (base, clone) = (Uuid::now_v7(), Uuid::now_v7());
    let base_path = storage
        .create_volume(&pool, base, 64 << 20, ImageFormat::Raw)
        .await
        .unwrap();
    let write = std::process::Command::new("qemu-io")
        .args(["-f", "raw", "-c", "write -P 0x5a 0 1M"])
        .arg(&base_path)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(write.success());
    let base_bytes = std::fs::read(&base_path).unwrap();
    let (path, format) = storage
        .link_clone(&pool, base, ImageFormat::Raw, clone)
        .await
        .unwrap();

    let mut vm = spec();
    vm.disks.push(RuntimeDisk {
        shared: false,
        secrets: Default::default(),
        read_only: false,
        serial: None,
        wwn: None,
        path,
        kind: DiskKind::File,
        rbd: None,
        format,
        bus: DiskBus::VirtioBlk,
        boot_order: Some(1),
        discard: false,
    });
    hv.start(&vm, None).await.unwrap();
    // 계획 98-2: opld가 겹층과 기반을 열어 fdset으로 넘긴다(QEMU는 경로를 보지 않는다).
    let block = hv.human_monitor_command(vm.id, "info block").await.unwrap();
    assert!(
        block.contains("Backing file") && block.contains("/dev/fdset/"),
        "{block}"
    );
    if cfg!(target_os = "linux") {
        let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
        let held = open_files(pid);
        assert!(held.contains(&base_path), "{held:?}");
    }
    // QEMU가 기반을 읽기 전용으로 열어 쥐고 있으므로 다른 프로그램이 쓸 수 없다.
    let locked = std::process::Command::new("qemu-io")
        .args(["-f", "raw", "-c", "write -P 0 0 512"])
        .arg(&base_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!locked.success(), "the base is not locked by QEMU");
    let read = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let stats = hv.disk_stats(vm.id).await.unwrap();
            if stats.rd_bytes > 0 {
                return stats.rd_bytes;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the firmware did not read the disk within 60s");
    assert!(read > 0);
    hv.stop(vm.id, StopMode::Force).await.unwrap();
    assert_eq!(std::fs::read(&base_path).unwrap(), base_bytes);
}

/// 노드 CPU 탐침(계획 63): 이 호스트의 QEMU·가속기로 카탈로그를 읽는다. aarch64 KVM·HVF는 명명 모델을 켤 수 없다.
#[tokio::test]
async fn cpu_catalog_probes_the_host_qemu() {
    let tmp = short_tempdir();
    let cfg = config(tmp.path());
    let host = cfg.host.clone();
    let hv = QemuHypervisor::new(cfg).await.unwrap();
    let probe = hv.cpu_catalog().await.unwrap();
    let c = &probe.catalog;
    assert_eq!((c.arch, c.accel.as_str()), (host.arch, host.accel.as_str()));
    assert_eq!(c.qemu, hv.qemu_version().await.unwrap());
    assert_eq!(c.machine, host.arch.machine());
    assert!(!c.models.is_empty() && !c.supported.is_empty());
    if host.arch == Arch::Aarch64 && host.accel != Accel::Tcg {
        assert!(c.models.iter().all(|m| m.missing_other == ["accel"]));
    }
    if host.accel == Accel::Kvm && host.arch == Arch::X86_64 {
        assert!(probe.vendor.is_some());
    }
    // 같은 QEMU면 같은 해시다.
    assert_eq!(hv.cpu_catalog().await.unwrap().catalog.hash(), c.hash());
}

/// 켜진 VM의 디스크를 그보다 큰 raw LUKS 사본으로 옮긴다(계획 145): 블록 장치는 익스텐트 단위로 커서 LUKS가 보이는 크기가
/// 원본보다 크다 — mirror는 크기가 같아야 하므로 드라이버가 대상을 원본 크기만 보이게 열어야 갈아탄다. 옮긴 사본의 앞
/// 부분은 원본과 같다.
#[tokio::test]
async fn a_running_disk_moves_onto_a_larger_encrypted_copy() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let src = tmp.path().join("disk0.raw");
    let data: Vec<u8> = (0..64u32 << 20)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    std::fs::write(&src, &data).unwrap();
    let mut vm = spec();
    let mut disk = with_qcow2_disk(spec(), &tmp.path().join("unused.qcow2")).disks[0].clone();
    disk.path = src.clone();
    disk.format = ImageFormat::Raw;
    vm.disks.push(disk.clone());
    hv.start(&vm, None).await.unwrap();

    // 64 MiB LUKS를 만든 뒤 파일을 4 MiB 단위로 늘린다(LVM 익스텐트처럼): LUKS가 보이는 크기가 원본보다 크다.
    let dst = tmp.path().join("disk0-luks.raw");
    let pass = tmp.path().join("pass");
    let key = orbivisor_types::disk_key::Dek::from_bytes([7; 32]);
    let secret = orbivisor_types::disk_key::DiskSecret::from(&key);
    std::fs::write(&pass, secret.expose()).unwrap();
    let object = format!("secret,id=s,file={}", pass.display());
    let status = std::process::Command::new("qemu-img")
        .args([
            "create",
            "-q",
            "-f",
            "luks",
            "--object",
            &object,
            "-o",
            "key-secret=s,iter-time=10",
        ])
        .arg(&dst)
        .arg("64M")
        .status()
        .unwrap();
    assert!(status.success());
    let len = std::fs::metadata(&dst).unwrap().len();
    std::fs::File::options()
        .write(true)
        .open(&dst)
        .unwrap()
        .set_len(len.div_ceil(4 << 20) * (4 << 20))
        .unwrap();

    let mut target = disk.clone();
    target.path = dst.clone();
    target.secrets.image = Some(secret);
    let opts = orbivisor_driver::MirrorOptions {
        speed: None,
        timeout: Duration::from_secs(60),
        stall: Duration::from_secs(30),
        progress: None,
        cancel: None,
    };
    hv.move_disk(vm.id, 0, &target, &opts).await.unwrap();
    hv.stop(vm.id, StopMode::Force).await.unwrap();

    let out = tmp.path().join("out.raw");
    let opts = format!("driver=luks,key-secret=s,file.filename={}", dst.display());
    let status = std::process::Command::new("qemu-img")
        .args([
            "convert",
            "--object",
            &object,
            "--image-opts",
            &opts,
            "-O",
            "raw",
        ])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let copied = std::fs::read(&out).unwrap();
    assert!(copied.len() > data.len());
    assert!(
        copied[..data.len()] == data[..],
        "the moved copy differs from the source"
    );
}

/// 원본(raw LUKS 블록 장치처럼 명세보다 큰 것)보다 작은 qcow2 사본으로 옮기면 드라이버가 사본을 원본 크기로 키운다(계획 145).
#[tokio::test]
async fn a_running_disk_moves_onto_a_smaller_qcow2_copy() {
    let tmp = short_tempdir();
    let hv = QemuHypervisor::new(config(tmp.path())).await.unwrap();
    let src = tmp.path().join("disk0.raw");
    std::fs::File::create(&src)
        .unwrap()
        .set_len(68 << 20)
        .unwrap();
    let mut vm = spec();
    let mut disk = with_qcow2_disk(spec(), &tmp.path().join("unused.qcow2")).disks[0].clone();
    disk.path = src;
    disk.format = ImageFormat::Raw;
    vm.disks.push(disk.clone());
    hv.start(&vm, None).await.unwrap();

    let dst = tmp.path().join("disk0.qcow2");
    let status = std::process::Command::new("qemu-img")
        .args(["create", "-q", "-f", "qcow2"])
        .arg(&dst)
        .arg("64M")
        .status()
        .unwrap();
    assert!(status.success());
    let mut target = disk.clone();
    target.path = dst.clone();
    target.format = ImageFormat::Qcow2;
    let opts = orbivisor_driver::MirrorOptions {
        speed: None,
        timeout: Duration::from_secs(60),
        stall: Duration::from_secs(30),
        progress: None,
        cancel: None,
    };
    hv.move_disk(vm.id, 0, &target, &opts).await.unwrap();
    hv.stop(vm.id, StopMode::Force).await.unwrap();
    assert_eq!(image_info(&dst).1, 68 << 20);
}
