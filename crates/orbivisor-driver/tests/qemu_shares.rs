//! 실제 QEMU와 virtiofsd로 공유 폴더(계획 194 2부)가 붙은 VM을 켠다.
//! `cargo test -p orbivisor-driver --features qemu-it --test qemu_shares -- --nocapture`
//! SELinux로 가르는 노드에서만 뜻이 있다. root 셸(`unconfined_t`)이 아니라 opld처럼 systemd 서비스로 돌려야 같은 문맥이다.
#![cfg(all(feature = "qemu-it", target_os = "linux"))]

use std::path::Path;

use orbivisor_driver::{Hypervisor, QemuConfig, QemuHypervisor, StopMode};
use orbivisor_qemu::HostProfile;
use orbivisor_types::runtime::VmRuntimeSpec;
use orbivisor_types::share::RuntimeShare;
use orbivisor_types::vm::{Arch, CpuModel, CpuSpec, Firmware};
use uuid::Uuid;

fn spec(share: RuntimeShare) -> VmRuntimeSpec {
    VmRuntimeSpec {
        tpm_key: None,
        gpus: Vec::new(),
        shares: vec![share],
        guest_os: None,
        scsi_controller: false,
        id: Uuid::now_v7(),
        name: "share-vm".into(),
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

/// SELinux로 가른 VM도 공유 폴더를 물려받는다. virtiofsd에 이은 소켓을 opld 문맥으로 만들면 커널이 QEMU를 띄울 때 감사 기록 없이
/// /dev/null로 바꿔 "File descriptor is not a socket"으로 켜지지 않았다(실험실, 0.1.56).
#[tokio::test]
async fn a_shared_folder_reaches_an_selinux_separated_vm() {
    let tmp = tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/var/tmp")
        .unwrap();
    let share =
        orbivisor_types::legacy::env("QEMU_SHARE").unwrap_or_else(|| "/opt/qemu/share/qemu".into());
    let mut host = HostProfile::native(Path::new(&share));
    // 배포판 것이 아닌 QEMU(`/opt/qemu`)는 제 share 디렉터리 옆에 있다.
    let prefix = Path::new(&share).parent().and_then(Path::parent).unwrap();
    let qemu = prefix
        .join("bin")
        .join(host.qemu_binary.file_name().unwrap());
    if qemu.exists() && qemu != host.qemu_binary {
        host.qemu_binary = qemu;
        host.uefi_code = Path::new(&share).join("edk2-aarch64-code.fd");
        host.uefi_vars_template = Path::new(&share).join("edk2-arm-vars.fd");
    }
    let tcg = host.accel == orbivisor_qemu::Accel::Tcg;
    let mcs = orbivisor_driver::selinux::resolve(&host.qemu_binary, true, tcg);
    if !mcs.is_on() || !Path::new("/usr/libexec/virtiofsd").exists() {
        eprintln!("no SELinux VM separation or virtiofsd here ({mcs:?}); skipping");
        return;
    }
    let me = std::fs::read_to_string("/proc/self/attr/current").unwrap();
    eprintln!("running as {}", me.trim_end_matches('\0'));
    let hv = QemuHypervisor::new(QemuConfig {
        host,
        run_dir: tmp.path().join("run"),
        state_dir: tmp.path().join("state"),
        net: None,
        systemd_scope: false,
        sandbox: true,
        user: Default::default(),
        mcs,
        core_sched: false,
        swtpm: Default::default(),
        confidential: Default::default(),
    })
    .await
    .unwrap();
    let dir = tmp.path().join("folder");
    std::fs::create_dir(&dir).unwrap();
    let vm = spec(RuntimeShare {
        tag: "data".into(),
        dir,
        mount: None,
        read_only: false,
        owner: None,
    });
    let started = hv.start(&vm, None).await;
    let pid = match hv.inspect(vm.id).await {
        Ok(Some(info)) => Some(info.pid),
        _ => None,
    };
    let separated = pid.and_then(orbivisor_driver::selinux::categories_of);
    let _ = hv.stop(vm.id, StopMode::Force).await;
    started.unwrap();
    assert!(separated.is_some(), "the VM was not separated");
}
