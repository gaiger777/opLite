//! 호스트 용량과 가상화 구성. 스케줄러가 노드를 고를 때 쓴다.

use std::sync::Arc;

use orbivisor_driver::{Firewall, HostNet, IpRoute, Nft, QemuConfig};
use orbivisor_qemu::{Accel, HostProfile};
use orbivisor_types::node::{BridgeInfo, FirmwareCaps, NodeHotplug};

use crate::config::{AccelSetting, Config};
use crate::cpu::Probed;

/// 이 노드가 VM을 실행하는 방법
#[derive(Debug, Clone)]
pub struct Host {
    pub profile: HostProfile,
    /// 브리지 NIC의 tap을 다룬다. Linux에서만 있다.
    pub net: Option<Arc<dyn HostNet>>,
    /// VM 방화벽(nftables)을 넣는다. Linux에서 규칙을 넣을 수 있을 때만 있다([`Host::detect_firewall`]).
    pub firewall: Option<Arc<dyn Firewall>>,
    /// tap에 tc 속도 제한을 걸 수 있다(계획 67 §8.2, `NodeStatus.qos`). Linux에서 `clsact`를 만들어 볼 수 있을 때만
    /// 참이다([`Host::detect_qos`]).
    pub qos: bool,
    /// virtio NIC에 vhost-net을 쓴다(계획 139-1, `NodeStatus.vhost_net`): KVM이고 `/dev/vhost-net`을 열어 보았을 때만 참이다
    /// ([`Host::detect_vhost_net`]). 드라이버는 켤 때마다 다시 열어 보고, 못 열면 vhost 없이 켠다.
    pub vhost_net: bool,
    pub systemd_scope: bool,
    /// VM QEMU에 seccomp를 건다(계획 98-1). 설정을 켰고 QEMU가 할 수 있을 때만 참이다([`Host::detect_sandbox`]).
    pub sandbox: bool,
    /// VM QEMU가 내릴 사용자(계획 98-5, [`Host::detect_sandbox`])
    pub qemu_user: orbivisor_driver::QemuUser,
    /// VM QEMU를 SELinux MCS로 가르는지(계획 98-6, [`Host::detect_sandbox`])
    pub mcs: orbivisor_driver::selinux::Mcs,
    /// VM QEMU마다 core scheduling 쿠키를 만드는지(계획 99 §2, [`Host::detect_sandbox`])
    pub core_sched: orbivisor_types::node::CoreScheduling,
    /// VM 메모리를 KSM으로 합치게 두는지(계획 99 §3, `[hypervisor] ksm`)
    pub ksm: bool,
    /// 새로 켜는 VM에 빈 메모리 돌려주기 장치를 다는지(계획 99 §4, `[hypervisor] free_page_reporting`)
    pub free_page_reporting: bool,
    /// 이 노드의 핫플러그 능력(계획 54). 드라이버를 만든 뒤 한 번 읽는다([`Hypervisor::hotplug_caps`]). 그 전에는
    /// 아무것도 못 한다.
    ///
    /// [`Hypervisor::hotplug_caps`]: orbivisor_driver::Hypervisor::hotplug_caps
    pub hotplug: NodeHotplug,
    /// 이 노드의 TPM·Secure Boot 능력(계획 59). 드라이버를 만든 뒤 한 번 읽는다([`Hypervisor::firmware_caps`]). 그 전에는
    /// 아무것도 없다.
    ///
    /// [`Hypervisor::firmware_caps`]: orbivisor_driver::Hypervisor::firmware_caps
    pub firmware_caps: FirmwareCaps,
    /// 이 노드의 기밀 컴퓨팅 능력(계획 106 §3). 드라이버를 만든 뒤 한 번 읽는다(`Hypervisor::confidential_caps`). x86_64 KVM
    /// 노드가 아니면 없다.
    pub confidential: Option<orbivisor_types::cvm::NodeConfidential>,
    /// 컨테이너를 켤 수 있는지(계획 175). Linux가 아니면 없다.
    pub containers: Option<orbivisor_types::container::NodeContainers>,
    /// 공유 폴더가 있는 VM을 켤 수 있는지(계획 194, Linux)
    pub shares: Option<orbivisor_types::share::NodeShares>,
    /// FT VM을 돌릴 수 있는지(계획 177). Linux가 아니면 없다.
    pub ft: Option<orbivisor_types::ft::NodeFt>,
    /// 등록 전에 읽은 CPU 탐침 결과(계획 63). 등록이 `NodeStatus.cpu`에 쓴다. 그 전에는 없다.
    pub cpu: Option<Probed>,
    /// 등록 전에 읽은 NUMA 토폴로지(계획 64). 등록이 `NodeStatus.topology`에 쓴다. Linux가 아니면 없다.
    pub topology: Option<orbivisor_types::numa::NodeTopology>,
    /// swtpm 실행 파일(`[hypervisor] swtpm`·`swtpm_setup`)
    pub swtpm: orbivisor_driver::SwtpmConfig,
    /// 파일 복원 도우미(계획 69). 위트니스가 아닌 노드가 드라이버를 만든 뒤 둔다. 등록이 `NodeStatus.file_restore`에 쓴다.
    pub file_restore: Option<Arc<orbivisor_driver::file_restore::FileRestoreState>>,
}

impl Host {
    /// `tag`는 이 노드의 클러스터 태그다. 관리 이름 브리지(`oplv…`)는 이 클러스터의 것만 쓴다.
    pub fn from_config(config: &Config, tag: &str) -> anyhow::Result<Self> {
        let profile = config.host_profile()?;
        // 관리자가 `accel = "tcg"`를 고른 때는 알리지 않는다.
        if cfg!(target_os = "linux")
            && config.hypervisor.accel == AccelSetting::Auto
            && profile.accel == Accel::Tcg
        {
            tracing::warn!("KVM is not available; VMs run with TCG emulation (slow)");
        }
        let net: Option<Arc<dyn HostNet>> = if cfg!(target_os = "linux") {
            Some(Arc::new(IpRoute::default().with_cluster_tag(tag)))
        } else {
            None
        };
        Ok(Self {
            profile,
            net,
            firewall: None,
            qos: false,
            vhost_net: false,
            systemd_scope: config.hypervisor.systemd_scope,
            sandbox: false,
            qemu_user: orbivisor_driver::QemuUser::Root,
            mcs: orbivisor_driver::selinux::Mcs::Off,
            core_sched: orbivisor_types::node::CoreScheduling::Off,
            ksm: config.hypervisor.ksm,
            free_page_reporting: config.hypervisor.free_page_reporting,
            hotplug: NodeHotplug::default(),
            firmware_caps: FirmwareCaps::default(),
            confidential: None,
            containers: None,
            shares: None,
            ft: None,
            cpu: None,
            topology: None,
            swtpm: config.swtpm(),
            file_restore: None,
        })
    }

    /// `[hypervisor] sandbox`를 켰고 Linux이면 QEMU가 seccomp를 할 수 있는지 한 번 물어 [`Host::sandbox`]를 둔다. 못 하면
    /// 경고하고 없이 띄운다(seccomp 없이 빌드한 QEMU). `[hypervisor] qemu_user`로 내릴 수 있는지도 본다(계획 98-5 —
    /// 못 내리면 VM을 켜지 않으므로 오류로 알린다).
    pub async fn detect_sandbox(&mut self, config: &Config) {
        let user = &config.hypervisor.qemu_user;
        self.qemu_user =
            orbivisor_driver::qemu_user::resolve(&self.profile.qemu_binary, user).await;
        if let orbivisor_driver::QemuUser::Unavailable(why) = &self.qemu_user {
            tracing::error!("VMs cannot start on this node: {why}");
        }
        self.mcs = orbivisor_driver::selinux::resolve(
            &self.profile.qemu_binary,
            config.hypervisor.selinux,
            self.profile.accel == Accel::Tcg,
        );
        if let orbivisor_driver::selinux::Mcs::Unavailable(why) = &self.mcs {
            tracing::warn!("VMs are not separated with SELinux on this node: {why}");
        }
        if cfg!(target_os = "linux") {
            self.core_sched =
                orbivisor_driver::core_sched::resolve(config.hypervisor.core_scheduling);
            if self.core_sched == orbivisor_types::node::CoreScheduling::Unsupported {
                tracing::warn!(
                    "this kernel cannot do core scheduling; VMs may share SMT sibling cores"
                );
            }
        }
        if config.hypervisor.ksm && cfg!(target_os = "linux") {
            start_ksm(std::path::Path::new("/sys"));
        }
        if !config.hypervisor.sandbox || !cfg!(target_os = "linux") {
            return;
        }
        self.sandbox = orbivisor_driver::sandbox_supported(&self.profile.qemu_binary).await;
        if !self.sandbox {
            tracing::warn!(
                qemu = %self.profile.qemu_binary.display(),
                "this QEMU cannot apply seccomp (-sandbox); VMs run without it"
            );
        }
    }

    /// Linux에서 클러스터 태그 `tag`의 테이블에 실제로 규칙을 넣을 수 있으면 VM 방화벽을 켠다. 안
    /// 되면(nftables가 없음, root가 아님) 보안 그룹을 건 VM이 이 노드에서 돌지 않는다고 알린다.
    pub async fn detect_firewall(&mut self, tag: &str) {
        if !cfg!(target_os = "linux") {
            return;
        }
        self.firewall = probe_firewall(Arc::new(Nft::default()), tag).await;
    }

    /// Linux에서 tap에 tc(`clsact`·police)를 걸 수 있는지 본다(시험 장치 하나를 만들었다 지운다). 안 되면 단순 NIC에
    /// 속도 제한을 건 VM이 이 노드에서 돌지 않는다.
    pub async fn detect_qos(&mut self) {
        if let Some(net) = &self.net {
            self.qos = net.probe_qos().await;
        }
    }

    /// KVM 노드에서 `/dev/vhost-net`을 열 수 있는지 본다(열어 보고 바로 닫는다 — 계획 139-1). 못 열면 경고하고 virtio NIC의
    /// 패킷을 QEMU가 나른다(VM은 그대로 켜진다).
    pub fn detect_vhost_net(&mut self) {
        let Some(net) = self
            .net
            .as_ref()
            .filter(|_| self.profile.accel == Accel::Kvm)
        else {
            return;
        };
        self.vhost_net = match net.open_vhost() {
            Ok(fd) => fd.is_some(),
            Err(e) => {
                tracing::warn!(error = %e, "cannot open /dev/vhost-net; virtio NICs run without vhost-net (slower)");
                false
            }
        };
    }

    /// `NodeStatus.qemu_isolation`(계획 98). Linux가 아니면 없다.
    pub fn qemu_isolation(&self) -> Option<orbivisor_types::node::QemuIsolation> {
        use orbivisor_driver::QemuUser;
        if !cfg!(target_os = "linux") {
            return None;
        }
        let (user, error) = match &self.qemu_user {
            QemuUser::Root => (None, None),
            QemuUser::Drop { name, .. } => (Some(name.clone()), None),
            QemuUser::Unavailable(why) => (None, Some(why.clone())),
        };
        let (mcs, mcs_error) = match &self.mcs {
            orbivisor_driver::selinux::Mcs::Off => (false, None),
            orbivisor_driver::selinux::Mcs::On { .. } => (true, None),
            orbivisor_driver::selinux::Mcs::Unavailable(why) => (false, Some(why.clone())),
        };
        Some(orbivisor_types::node::QemuIsolation {
            seccomp: self.sandbox,
            user,
            error,
            mcs,
            mcs_error,
            core_scheduling: Some(self.core_sched),
            ksm: self.ksm,
            free_page_reporting: self.free_page_reporting,
        })
    }

    pub fn qemu_config(&self, config: &Config) -> QemuConfig {
        QemuConfig {
            host: self.profile.clone(),
            run_dir: config.run_dir.clone(),
            state_dir: config.data_dir.clone(),
            net: self.net.clone(),
            systemd_scope: self.systemd_scope,
            sandbox: self.sandbox,
            user: self.qemu_user.clone(),
            mcs: self.mcs.clone(),
            core_sched: self.core_sched == orbivisor_types::node::CoreScheduling::On,
            swtpm: self.swtpm.clone(),
            confidential: orbivisor_driver::cvm::CvmSettings {
                snp_firmware: config.confidential.snp_firmware.clone(),
                tdx_firmware: config.confidential.tdx_firmware.clone(),
                // 설정을 읽을 때 확인했다(`Config::validate`).
                tdx_qgs: config.confidential.qgs_socket().ok().flatten(),
                ..Default::default()
            },
        }
    }

    /// `NodeStatus.hypervisor`: `qemu-kvm`, `qemu-tcg`, `qemu-hvf`
    pub fn hypervisor_name(&self) -> String {
        format!("qemu-{}", self.profile.accel.as_str())
    }

    /// 이 노드의 Linux 브리지. 목록을 얻지 못하면 `None`이다(기록된 목록을 지우지 않게).
    pub async fn bridges(&self) -> Option<Vec<BridgeInfo>> {
        let Some(net) = &self.net else {
            return Some(vec![]);
        };
        match net.bridges().await {
            Ok(bridges) => Some(bridges),
            Err(e) => {
                tracing::warn!(error = %e, "cannot list bridges; keeping the recorded ones");
                None
            }
        }
    }
}

/// `[hypervisor] ksm`을 켠 노드(계획 99 §3): 커널 KSM이 꺼져 있으면(`<sys>/kernel/mm/ksm/run`이 0) 켠다. 다른 값(2 —
/// 합친 것 풀기)이나 KSM 없는 커널은 그대로 두고 알린다.
fn start_ksm(sys: &std::path::Path) {
    let run = sys.join("kernel/mm/ksm/run");
    match std::fs::read_to_string(&run).map(|v| v.trim().to_string()) {
        Ok(v) if v == "0" => match std::fs::write(&run, "1") {
            Ok(()) => tracing::info!("started KSM for VM memory ([hypervisor] ksm = true)"),
            Err(e) => tracing::warn!(error = %e, "cannot start KSM"),
        },
        Ok(v) if v == "1" => {}
        Ok(v) => tracing::warn!(run = %v, "KSM is not running; leaving it as it is"),
        Err(e) => tracing::warn!(error = %e, "this kernel has no KSM; VM memory is not merged"),
    }
}

/// `firewall`로 테이블 `bridge opl_<tag>`를 (없으면) 만드는 글을 넣어 본다. 되면 `firewall`을 돌려준다.
/// 있는 테이블과 규칙은 그대로 둔다(opld를 다시 시작해도 도는 VM을 계속 지킨다).
async fn probe_firewall(firewall: Arc<dyn Firewall>, tag: &str) -> Option<Arc<dyn Firewall>> {
    match firewall
        .apply(&format!("table bridge opl_{tag} {{}}\n"))
        .await
    {
        Ok(()) => Some(firewall),
        Err(e) => {
            tracing::warn!(
                error = %e,
                "cannot apply nftables rules; VMs with security groups cannot run on this node"
            );
            None
        }
    }
}

/// 이번 부팅의 id(계획 205). 커널이 켤 때마다 새로 정한다. Linux가 아니면 None.
pub fn boot_id() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(id.trim().to_string()).filter(|id| !id.is_empty())
}

/// 물리 메모리(MiB). 알 수 없으면 0이다.
pub fn memory_mib() -> u64 {
    bytes().map_or(0, |b| b >> 20)
}

/// 장착 메모리(MiB): 켜진(`online`) 메모리 블록 수 × 블록 크기(`/sys/devices/system/memory`). `memory_mib`(MemTotal)는
/// 커널·펌웨어·kdump 예약을 뺀 값이라 장착 용량보다 작다. 그 디렉터리가 없으면(macOS·핫플러그 없는 커널) None이다.
pub fn memory_installed_mib() -> Option<u64> {
    let dir = std::path::Path::new("/sys/devices/system/memory");
    let block = parse_block_size(&std::fs::read_to_string(dir.join("block_size_bytes")).ok()?)?;
    let states = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("memory"))
        .filter_map(|e| std::fs::read_to_string(e.path().join("state")).ok());
    installed_mib(block, states)
}

/// kdump 예약(MiB, `/sys/kernel/kexec_crash_size`). 없거나 0이면 None이다.
pub fn memory_kdump_mib() -> Option<u64> {
    parse_crash_size(&std::fs::read_to_string("/sys/kernel/kexec_crash_size").ok()?)
}

/// `block_size_bytes`(접두사 없는 16진수, 예 `8000000` = 128 MiB)
fn parse_block_size(text: &str) -> Option<u64> {
    u64::from_str_radix(text.trim(), 16).ok().filter(|&b| b > 0)
}

/// 블록마다 `state` 글 가운데 `online`인 것의 수 × `block`(바이트)을 MiB로. 켜진 블록이 없으면 None이다.
fn installed_mib(block: u64, states: impl IntoIterator<Item = String>) -> Option<u64> {
    let online = states.into_iter().filter(|s| s.trim() == "online").count() as u64;
    (online > 0).then(|| (online * block) >> 20)
}

/// `kexec_crash_size`(10진수 바이트)를 MiB로. 0이면 None이다.
fn parse_crash_size(text: &str) -> Option<u64> {
    text.trim()
        .parse::<u64>()
        .ok()
        .map(|b| b >> 20)
        .filter(|&m| m > 0)
}

#[cfg(target_os = "linux")]
fn bytes() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = info.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

#[cfg(target_os = "macos")]
fn bytes() -> Option<u64> {
    let out = std::process::Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    String::from_utf8(out.stdout).ok()?.trim().parse().ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use orbivisor_driver::{DriverError, Firewall};

    /// 받은 글을 기록하고 `ok`가 아니면 실패한다.
    #[derive(Debug)]
    struct FakeFirewall {
        ok: bool,
        applied: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl Firewall for FakeFirewall {
        async fn apply(&self, ruleset: &str) -> Result<(), DriverError> {
            self.applied.lock().unwrap().push(ruleset.to_string());
            if self.ok {
                Ok(())
            } else {
                Err(DriverError::ToolFailed {
                    tool: "nft",
                    stderr: "Operation not permitted".into(),
                })
            }
        }
    }

    /// 방화벽은 이 클러스터의 테이블을 (지우지 않고) 만들어 보아 될 때만 켠다.
    #[tokio::test]
    async fn the_firewall_is_on_only_when_a_probe_applies() {
        for ok in [true, false] {
            let fake = Arc::new(FakeFirewall {
                ok,
                applied: Mutex::default(),
            });
            let got = super::probe_firewall(fake.clone(), "abc").await;
            assert_eq!(got.is_some(), ok);
            assert_eq!(*fake.applied.lock().unwrap(), ["table bridge opl_abc {}\n"]);
        }
    }

    #[test]
    fn reads_host_memory() {
        assert!(super::memory_mib() > 0);
    }

    /// 실험실 노드(8 GiB, 블록 128 MiB × 64, kdump 320 MiB)에서 읽은 값
    #[test]
    fn counts_installed_memory_and_kdump() {
        assert_eq!(super::parse_block_size("8000000\n"), Some(128 << 20));
        assert_eq!(super::parse_block_size("zz"), None);
        assert_eq!(super::parse_block_size("0"), None);
        let mut states = vec!["online\n".to_string(); 64];
        assert_eq!(super::installed_mib(128 << 20, states.clone()), Some(8192));
        states[0] = "offline\n".into();
        assert_eq!(super::installed_mib(128 << 20, states), Some(8064));
        assert_eq!(super::installed_mib(128 << 20, Vec::new()), None);
        assert_eq!(super::parse_crash_size("335544320\n"), Some(320));
        assert_eq!(super::parse_crash_size("0\n"), None);
        assert_eq!(super::parse_crash_size(""), None);
    }

    #[test]
    fn names_the_hypervisor_by_accelerator() {
        let config: crate::config::Config = toml::from_str(
            "name = \"n\"\naddress = \"h\"\n[hypervisor]\naccel = \"tcg\"\nsystemd_scope = false",
        )
        .unwrap();
        let host = super::Host::from_config(&config, "t").unwrap();
        assert_eq!(host.hypervisor_name(), "qemu-tcg");
        assert_eq!(host.net.is_some(), cfg!(target_os = "linux"));
    }

    /// 계획 99 §3: 꺼진 KSM만 켜고, 켜졌거나 풀기(2)는 그대로 둔다.
    #[test]
    fn ksm_starts_only_when_it_is_off() {
        let sys = tempfile::tempdir().unwrap();
        let dir = sys.path().join("kernel/mm/ksm");
        std::fs::create_dir_all(&dir).unwrap();
        for (before, after) in [("0\n", "1"), ("1\n", "1\n"), ("2\n", "2\n")] {
            std::fs::write(dir.join("run"), before).unwrap();
            super::start_ksm(sys.path());
            assert_eq!(std::fs::read_to_string(dir.join("run")).unwrap(), after);
        }
        // KSM 없는 커널: 아무것도 만들지 않는다.
        let none = tempfile::tempdir().unwrap();
        super::start_ksm(none.path());
        assert!(!none.path().join("kernel").exists());
    }
}
