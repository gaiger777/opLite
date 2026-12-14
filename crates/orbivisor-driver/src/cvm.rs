//! 노드의 기밀 컴퓨팅 능력(계획 106 §3)과 켠 기밀 VM의 증명 재료(§5.2).
//!
//! 능력 읽기([`detect`])는 순수 함수다: `/proc/cpuinfo`, `/sys/module/kvm_{amd,intel}/parameters`, `/dev/sev`, misc cgroup
//! `misc.capacity`를 바꿀 수 있는 뿌리([`CvmEnv`])에서 읽고, QEMU `-object help` 출력과 C 비트 자리는 부르는 쪽이 넘긴다.

use std::path::{Path, PathBuf};

use orbivisor_qemu::{Accel, HostCvm, SnpHost, TdxHost};
use orbivisor_types::cvm::{CvmState, CvmSupport, CvmTech, NodeConfidential, VmConfidentialStatus};
use orbivisor_types::vm::Arch;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// 능력을 읽는 뿌리(시험은 가짜 디렉터리)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CvmEnv {
    pub proc: PathBuf,
    pub sys: PathBuf,
    pub dev: PathBuf,
    /// cgroup v2 뿌리(`misc.capacity`)
    pub cgroup: PathBuf,
}

impl Default for CvmEnv {
    fn default() -> Self {
        Self {
            proc: "/proc".into(),
            sys: "/sys".into(),
            dev: "/dev".into(),
            cgroup: "/sys/fs/cgroup".into(),
        }
    }
}

impl CvmEnv {
    /// 한 디렉터리 아래(`proc`·`sys`·`dev`·`sys/fs/cgroup`)의 가짜 뿌리
    pub fn under(root: &Path) -> Self {
        Self {
            proc: root.join("proc"),
            sys: root.join("sys"),
            dev: root.join("dev"),
            cgroup: root.join("sys/fs/cgroup"),
        }
    }
}

/// 설정 `[confidential]`(계획 106 §3)과 펌웨어 descriptor 디렉터리
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CvmSettings {
    pub env: CvmEnv,
    /// SNP 펌웨어(비면 descriptor)
    pub snp_firmware: Option<PathBuf>,
    /// TDX 펌웨어(비면 descriptor)
    pub tdx_firmware: Option<PathBuf>,
    /// TDX quote 생성 서비스(QGS) 유닉스 소켓(비면 없음)
    pub tdx_qgs: Option<PathBuf>,
    /// firmware descriptor 디렉터리(QEMU 차례)
    pub descriptor_dirs: Vec<PathBuf>,
}

impl Default for CvmSettings {
    fn default() -> Self {
        Self {
            env: CvmEnv::default(),
            snp_firmware: None,
            tdx_firmware: None,
            tdx_qgs: None,
            descriptor_dirs: orbivisor_qemu::firmware::SYSTEM_DIRS
                .map(PathBuf::from)
                .to_vec(),
        }
    }
}

/// 능력 읽기의 결과: 노드가 알리는 값과 드라이버가 명령줄에 쓰는 노드 쪽 값(`ready`인 기술만)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CvmCaps {
    pub node: NodeConfidential,
    pub host: HostCvm,
}

/// QEMU가 SNP의 C 비트로 쓰는 값(`query-sev-capabilities`의 `reduced-phys-bits`는 QEMU가 늘 1로 알린다)
pub const REDUCED_PHYS_BITS: u32 = 1;

/// 이 노드의 기밀 컴퓨팅 능력(설계 §3 표의 차례 — CPU → KVM → 장치 → QEMU → 펌웨어, 처음 빠진 것이 `reason`).
/// x86_64가 아니면 None이다. `object_help`는 `qemu-system-x86_64 -object help` 출력, `cbitpos`는 CPUID 0x8000001F의 C 비트
/// 자리(읽지 못하면 None).
pub fn detect(
    settings: &CvmSettings,
    arch: Arch,
    accel: Accel,
    object_help: &str,
    cbitpos: Option<u32>,
) -> Option<CvmCaps> {
    if arch != Arch::X86_64 {
        return None;
    }
    let env = &settings.env;
    let cpuinfo = std::fs::read_to_string(env.proc.join("cpuinfo")).unwrap_or_default();
    let flags = cpu_field(&cpuinfo, "flags").unwrap_or_default();
    let has_flag = |f: &str| flags.split_whitespace().any(|x| x == f);
    let param = |module: &str, name: &str| {
        std::fs::read_to_string(
            env.sys
                .join("module")
                .join(module)
                .join("parameters")
                .join(name),
        )
        .ok()
        .map(|v| matches!(v.trim(), "Y" | "y" | "1"))
    };
    let objects: Vec<&str> = object_help.lines().map(str::trim).collect();
    let capacity = std::fs::read_to_string(env.cgroup.join("misc.capacity")).unwrap_or_default();
    let slots = |key: &str| {
        capacity.lines().find_map(|l| {
            let (k, v) = l.split_once(char::is_whitespace)?;
            (k == key).then(|| v.trim().parse().ok()).flatten()
        })
    };
    let kvm = accel == Accel::Kvm;
    let mut host = HostCvm::default();

    // SEV-SNP
    let snp_fw = firmware(
        settings.snp_firmware.as_deref(),
        &settings.descriptor_dirs,
        CvmTech::SevSnp,
    );
    let snp_slots = slots("sev_es");
    let snp = if !has_flag("sev_snp") {
        unsupported()
    } else {
        let missing = if !kvm {
            Some("KVM is not available".to_string())
        } else {
            match param("kvm_amd", "sev_snp") {
                None => {
                    Some("kvm_amd has no sev_snp parameter (load kvm_amd; kernel 6.11+)".into())
                }
                Some(false) => Some("kvm_amd has SEV-SNP off (sev_snp=N)".into()),
                Some(true) if !env.dev.join("sev").exists() => {
                    Some("no /dev/sev (load the ccp driver)".into())
                }
                Some(true) if !objects.contains(&"sev-snp-guest") => {
                    Some("this QEMU has no sev-snp-guest object (QEMU 9.1+)".into())
                }
                Some(true) => snp_fw.as_ref().err().cloned().or_else(|| {
                    cbitpos
                        .is_none()
                        .then(|| "cannot read the C-bit position (CPUID 0x8000001F)".into())
                }),
            }
        };
        if let (None, Ok((path, _)), Some(cbitpos)) = (&missing, &snp_fw, cbitpos) {
            host.snp = Some(SnpHost {
                firmware: path.clone(),
                cbitpos,
                reduced_phys_bits: REDUCED_PHYS_BITS,
                cpu_sig: cpu_sig(&cpuinfo),
            });
        }
        support(missing, snp_slots, snp_fw.as_ref().ok(), false)
    };

    // TDX: 커널이 `tdx_host_platform`을 모르면 KVM 값만 본다(설계 §10.3-9).
    let tdx_param = param("kvm_intel", "tdx");
    let tdx_fw = firmware(
        settings.tdx_firmware.as_deref(),
        &settings.descriptor_dirs,
        CvmTech::Tdx,
    );
    let qgs = settings.tdx_qgs.clone();
    let tdx = if !has_flag("tdx_host_platform") && tdx_param != Some(true) {
        unsupported()
    } else {
        let missing = if !kvm {
            Some("KVM is not available".to_string())
        } else if tdx_param != Some(true) {
            Some("kvm_intel has TDX off (load it with kvm_intel.tdx=1; kernel 6.16+)".into())
        } else if !objects.contains(&"tdx-guest") {
            Some("this QEMU has no tdx-guest object (QEMU 10.1+)".into())
        } else {
            tdx_fw.as_ref().err().cloned()
        };
        if let (None, Ok((path, _))) = (&missing, &tdx_fw) {
            host.tdx = Some(TdxHost {
                firmware: path.clone(),
                qgs: qgs.clone(),
            });
        }
        support(missing, slots("tdx"), tdx_fw.as_ref().ok(), qgs.is_some())
    };
    Some(CvmCaps {
        node: NodeConfidential { sev_snp: snp, tdx },
        host,
    })
}

fn unsupported() -> CvmSupport {
    CvmSupport {
        state: CvmState::Unsupported,
        reason: None,
        slots: None,
        firmware: None,
        firmware_sha256: None,
        qgs: false,
    }
}

fn support(
    missing: Option<String>,
    slots: Option<u32>,
    firmware: Option<&(PathBuf, String)>,
    qgs: bool,
) -> CvmSupport {
    CvmSupport {
        state: if missing.is_some() {
            CvmState::Disabled
        } else {
            CvmState::Ready
        },
        reason: missing,
        slots,
        firmware: firmware.map(|(p, _)| p.display().to_string()),
        firmware_sha256: firmware.map(|(_, h)| h.clone()),
        qgs,
    }
}

/// 쓸 펌웨어와 그 SHA-256: 설정이 이기고(파일이 없으면 까닭), 없으면 descriptor
fn firmware(
    configured: Option<&Path>,
    dirs: &[PathBuf],
    tech: CvmTech,
) -> Result<(PathBuf, String), String> {
    let path = match configured {
        Some(p) => p.to_path_buf(),
        None => orbivisor_qemu::firmware::discover_cvm(dirs, tech).ok_or_else(|| {
            let (key, feature) = match tech {
                CvmTech::SevSnp => ("snp_firmware", "amd-sev-snp"),
                CvmTech::Tdx => ("tdx_firmware", "intel-tdx"),
            };
            format!(
                "no {} firmware (set [confidential] {key} or install a firmware descriptor with {feature})",
                tech.label()
            )
        })?,
    };
    let bytes = std::fs::read(&path).map_err(|e| {
        format!(
            "cannot read the {} firmware {}: {e}",
            tech.label(),
            path.display()
        )
    })?;
    Ok((path, orbivisor_types::attest::hex(&Sha256::digest(&bytes))))
}

/// `/proc/cpuinfo` 첫 CPU의 `name : value`
fn cpu_field<'a>(cpuinfo: &'a str, name: &str) -> Option<&'a str> {
    cpuinfo.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == name).then(|| v.trim())
    })
}

/// `/proc/cpuinfo`의 `cpu family`·`model`·`stepping`으로 만든 CPUID(1).EAX(`-cpu host`라 게스트 값과 같다)
fn cpu_sig(cpuinfo: &str) -> u32 {
    let num = |name| {
        cpu_field(cpuinfo, name)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    orbivisor_qemu::cvm_measure::cpu_sig(num("cpu family"), num("model"), num("stepping"))
}

/// 이 CPU의 SEV C 비트 자리(CPUID 0x8000001F EBX[5:0] — QEMU `query-sev-capabilities`의 `cbitpos`와 같은 값). x86_64가
/// 아니거나 CPU가 그 잎을 모르면 None.
pub fn host_cbitpos() -> Option<u32> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        // SAFETY: x86_64는 늘 CPUID를 한다(잎이 없으면 그 값만 쓰지 않는다).
        #[allow(unused_unsafe)]
        let (max, ebx) = unsafe { (__cpuid(0x8000_0000).eax, __cpuid(0x8000_001f).ebx) };
        (max >= 0x8000_001f && ebx & 0x3f != 0).then_some(ebx & 0x3f)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        None
    }
}

/// QMP `query-sev`의 답이 SNP로 켜져 도는 게스트(`sev-type: sev-snp`, `state: running`)인지
pub fn snp_running(reply: &serde_json::Value) -> bool {
    reply["sev-type"] == "sev-snp" && reply["state"] == "running"
}

/// 켠 기밀 VM의 증명 재료(계획 106 §5.2): `firmware`는 켤 때 쓴 펌웨어 파일 내용(읽지 못했으면 비어 있다 — 해시·measurement
/// 없음). measurement를 셈하지 못하면 빈 문자열이다. `node`는 nil — reconciler가 채운다.
pub fn launch_status(
    id: Uuid,
    tech: CvmTech,
    firmware: &[u8],
    vcpus: u32,
    cpu_sig: Option<u32>,
    verified: Option<bool>,
    started_at: u64,
) -> VmConfidentialStatus {
    use orbivisor_qemu::cvm_measure;
    let hex = orbivisor_types::attest::hex;
    let measured = match tech {
        CvmTech::SevSnp => cvm_measure::snp_launch_digest(firmware, vcpus, cpu_sig.unwrap_or(0)),
        CvmTech::Tdx => cvm_measure::tdx_mrtd(firmware),
    };
    let snp = tech == CvmTech::SevSnp;
    VmConfidentialStatus {
        tech,
        node: Uuid::nil(),
        started_at,
        measurement: measured.map(|m| hex(&m)).unwrap_or_default(),
        host_data: orbivisor_types::cvm::binding_hex(tech, id),
        firmware_sha256: if firmware.is_empty() {
            String::new()
        } else {
            hex(&Sha256::digest(firmware))
        },
        vcpus,
        cpu_sig: cpu_sig.filter(|_| snp).map(|s| format!("{s:#x}")),
        policy: snp.then(|| format!("{:#x}", cvm_measure::SNP_POLICY)),
        verified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AMD EPYC Genoa(family 25 model 17 stepping 1)의 `/proc/cpuinfo` 앞부분
    const AMD: &str = "processor\t: 0\nvendor_id\t: AuthenticAMD\ncpu family\t: 25\nmodel\t\t: 17\nmodel name\t: AMD EPYC 9124 16-Core Processor\nstepping\t: 1\nflags\t\t: fpu vme sev sev_es sev_snp tsc\n\nprocessor\t: 1\nflags\t\t: fpu\n";
    const INTEL: &str = "processor\t: 0\nvendor_id\t: GenuineIntel\ncpu family\t: 6\nmodel\t\t: 207\nstepping\t: 2\nflags\t\t: fpu vmx tdx_host_platform\n";
    const HELP: &str = "List of user creatable objects:\n  authz-list\n  memory-backend-memfd\n  sev-guest\n  sev-snp-guest\n  tdx-guest\n";

    struct Fake {
        dir: tempfile::TempDir,
    }

    impl Fake {
        fn new(cpuinfo: &str) -> Self {
            let f = Fake {
                dir: tempfile::tempdir().unwrap(),
            };
            f.write("proc/cpuinfo", cpuinfo);
            f
        }

        fn write(&self, rel: &str, text: &str) {
            let p = self.dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }

        fn remove(&self, rel: &str) {
            std::fs::remove_file(self.dir.path().join(rel)).unwrap();
        }

        /// SNP가 다 갖춰진 노드: kvm_amd sev_snp=Y, /dev/sev, misc.capacity, 설정 펌웨어
        fn snp_ready() -> Self {
            let f = Fake::new(AMD);
            f.write("sys/module/kvm_amd/parameters/sev_snp", "Y\n");
            f.write("dev/sev", "");
            f.write("sys/fs/cgroup/misc.capacity", "sev 0\nsev_es 509\n");
            f.write("fw/OVMF.amdsev.fd", "snp firmware");
            f
        }

        fn tdx_ready() -> Self {
            let f = Fake::new(INTEL);
            f.write("sys/module/kvm_intel/parameters/tdx", "Y\n");
            f.write("sys/fs/cgroup/misc.capacity", "tdx 31\n");
            f.write("fw/OVMF.inteltdx.fd", "tdx firmware");
            f
        }

        fn settings(&self) -> CvmSettings {
            CvmSettings {
                env: CvmEnv::under(self.dir.path()),
                snp_firmware: Some(self.dir.path().join("fw/OVMF.amdsev.fd")),
                tdx_firmware: Some(self.dir.path().join("fw/OVMF.inteltdx.fd")),
                tdx_qgs: None,
                descriptor_dirs: vec![self.dir.path().join("descriptors")],
            }
        }

        fn detect(&self, settings: &CvmSettings) -> CvmCaps {
            detect(settings, Arch::X86_64, Accel::Kvm, HELP, Some(51)).unwrap()
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.dir.path().join(rel)
        }
    }

    fn sha(text: &str) -> String {
        orbivisor_types::attest::hex(&Sha256::digest(text.as_bytes()))
    }

    #[test]
    fn snp_ready_node() {
        let f = Fake::snp_ready();
        let caps = f.detect(&f.settings());
        assert_eq!(
            caps.node.sev_snp,
            CvmSupport {
                state: CvmState::Ready,
                reason: None,
                slots: Some(509),
                firmware: Some(f.path("fw/OVMF.amdsev.fd").display().to_string()),
                firmware_sha256: Some(sha("snp firmware")),
                qgs: false,
            }
        );
        assert_eq!(caps.node.tdx.state, CvmState::Unsupported);
        assert_eq!(
            caps.host,
            HostCvm {
                snp: Some(SnpHost {
                    firmware: f.path("fw/OVMF.amdsev.fd"),
                    cbitpos: 51,
                    reduced_phys_bits: 1,
                    cpu_sig: 0x00a1_0f11,
                }),
                tdx: None,
            }
        );
    }

    /// 빠진 것 가운데 표의 차례로 처음 것이 까닭이다(펌웨어·자리는 찾았으면 그대로 알린다).
    #[test]
    fn snp_disabled_reasons_follow_the_table_order() {
        let reason = |f: &Fake, settings: &CvmSettings, help: &str, cbit: Option<u32>| {
            let caps = detect(settings, Arch::X86_64, Accel::Kvm, help, cbit).unwrap();
            assert_eq!(caps.node.sev_snp.state, CvmState::Disabled);
            assert!(caps.host.snp.is_none());
            let _ = f;
            caps.node.sev_snp.reason.unwrap()
        };
        let f = Fake::snp_ready();
        let s = f.settings();
        assert_eq!(
            reason(&f, &s, HELP, None),
            "cannot read the C-bit position (CPUID 0x8000001F)"
        );
        let mut missing_fw = s.clone();
        missing_fw.snp_firmware = Some(f.path("fw/none.fd"));
        assert!(
            reason(&f, &missing_fw, HELP, Some(51))
                .starts_with("cannot read the SEV-SNP firmware "),
        );
        let mut no_fw = s.clone();
        no_fw.snp_firmware = None;
        assert_eq!(
            reason(&f, &no_fw, HELP, Some(51)),
            "no SEV-SNP firmware (set [confidential] snp_firmware or install a firmware descriptor with amd-sev-snp)"
        );
        assert_eq!(
            reason(
                &f,
                &s,
                "List of user creatable objects:\n  sev-guest\n",
                Some(51)
            ),
            "this QEMU has no sev-snp-guest object (QEMU 9.1+)"
        );
        f.remove("dev/sev");
        assert_eq!(
            reason(&f, &s, HELP, Some(51)),
            "no /dev/sev (load the ccp driver)"
        );
        f.write("sys/module/kvm_amd/parameters/sev_snp", "N\n");
        assert_eq!(
            reason(&f, &s, HELP, Some(51)),
            "kvm_amd has SEV-SNP off (sev_snp=N)"
        );
        f.remove("sys/module/kvm_amd/parameters/sev_snp");
        assert_eq!(
            reason(&f, &s, HELP, Some(51)),
            "kvm_amd has no sev_snp parameter (load kvm_amd; kernel 6.11+)"
        );
        let tcg = detect(&s, Arch::X86_64, Accel::Tcg, HELP, Some(51)).unwrap();
        assert_eq!(
            tcg.node.sev_snp.reason.as_deref(),
            Some("KVM is not available")
        );
        // 자리·펌웨어는 disabled여도 알린다.
        assert_eq!(tcg.node.sev_snp.slots, Some(509));
        assert_eq!(tcg.node.sev_snp.firmware_sha256, Some(sha("snp firmware")));
    }

    /// 설정이 없으면 descriptor의 `amd-sev-snp` 펌웨어를 쓴다.
    #[test]
    fn snp_firmware_falls_back_to_the_descriptor() {
        let f = Fake::snp_ready();
        f.write(
            "descriptors/60-amdsev.json",
            &serde_json::json!({
                "interface-types": ["uefi"],
                "mapping": {"device": "memory", "filename": f.path("fw/OVMF.amdsev.fd")},
                "targets": [{"architecture": "x86_64", "machines": ["pc-q35-*"]}],
                "features": ["amd-sev-snp"]
            })
            .to_string(),
        );
        let mut s = f.settings();
        s.snp_firmware = None;
        let caps = f.detect(&s);
        assert_eq!(caps.node.sev_snp.state, CvmState::Ready);
        assert_eq!(caps.host.snp.unwrap().firmware, f.path("fw/OVMF.amdsev.fd"));
    }

    #[test]
    fn cpus_without_the_flags_are_unsupported_and_slots_are_optional() {
        let f = Fake::snp_ready();
        f.write(
            "proc/cpuinfo",
            "processor\t: 0\nflags\t\t: fpu sev sev_es\n",
        );
        let caps = f.detect(&f.settings());
        assert_eq!(caps.node.sev_snp.state, CvmState::Unsupported);
        assert_eq!(caps.node.tdx.state, CvmState::Unsupported);
        assert_eq!(caps.host, HostCvm::default());
        // misc.capacity에 줄이 없으면 자리를 모른다(제한 없음).
        let f = Fake::snp_ready();
        f.write("sys/fs/cgroup/misc.capacity", "sev 0\n");
        assert_eq!(f.detect(&f.settings()).node.sev_snp.slots, None);
        f.remove("sys/fs/cgroup/misc.capacity");
        assert_eq!(f.detect(&f.settings()).node.sev_snp.slots, None);
        // aarch64·macOS 노드는 알리지 않는다.
        assert_eq!(
            detect(&f.settings(), Arch::Aarch64, Accel::Kvm, HELP, None),
            None
        );
    }

    #[test]
    fn tdx_ready_and_disabled() {
        let f = Fake::tdx_ready();
        let mut s = f.settings();
        s.tdx_qgs = Some("/var/run/tdx-qgs/qgs.socket".into());
        let caps = f.detect(&s);
        assert_eq!(
            caps.node.tdx,
            CvmSupport {
                state: CvmState::Ready,
                reason: None,
                slots: Some(31),
                firmware: Some(f.path("fw/OVMF.inteltdx.fd").display().to_string()),
                firmware_sha256: Some(sha("tdx firmware")),
                qgs: true,
            }
        );
        assert_eq!(caps.node.sev_snp.state, CvmState::Unsupported);
        assert_eq!(
            caps.host.tdx,
            Some(TdxHost {
                firmware: f.path("fw/OVMF.inteltdx.fd"),
                qgs: Some("/var/run/tdx-qgs/qgs.socket".into()),
            })
        );
        let reason = |help: &str, s: &CvmSettings| {
            let caps = detect(s, Arch::X86_64, Accel::Kvm, help, None).unwrap();
            assert!(caps.host.tdx.is_none());
            caps.node.tdx.reason.unwrap()
        };
        assert_eq!(
            reason("  sev-snp-guest\n", &s),
            "this QEMU has no tdx-guest object (QEMU 10.1+)"
        );
        let mut no_fw = s.clone();
        no_fw.tdx_firmware = None;
        assert_eq!(
            reason(HELP, &no_fw),
            "no TDX firmware (set [confidential] tdx_firmware or install a firmware descriptor with intel-tdx)"
        );
        f.write("sys/module/kvm_intel/parameters/tdx", "N\n");
        assert_eq!(
            reason(HELP, &s),
            "kvm_intel has TDX off (load it with kvm_intel.tdx=1; kernel 6.16+)"
        );
        // 커널이 `tdx_host_platform`을 모르면 KVM 값만 본다: 켜져 있으면 ready, 아니면 unsupported.
        f.write("proc/cpuinfo", "cpu family\t: 6\nflags\t\t: fpu vmx\n");
        assert_eq!(f.detect(&s).node.tdx.state, CvmState::Unsupported);
        f.write("sys/module/kvm_intel/parameters/tdx", "Y\n");
        assert_eq!(f.detect(&s).node.tdx.state, CvmState::Ready);
    }

    /// QEMU QAPI `SevInfo`(`query-sev`)의 모양 — 실제 SNP 호스트의 답은 실기에서 다시 본다(설계 §10.2)
    #[test]
    fn snp_running_reads_query_sev() {
        let reply = |sev_type: &str, state: &str| {
            serde_json::json!({
                "enabled": true, "api-major": 1, "api-minor": 55, "build-id": 21,
                "state": state, "handle": 1, "sev-type": sev_type,
                "snp-policy": 196608
            })
        };
        assert!(snp_running(&reply("sev-snp", "running")));
        assert!(!snp_running(&reply("sev-snp", "launch-update")));
        assert!(!snp_running(&reply("sev-es", "running")));
        assert!(!snp_running(&serde_json::json!({"enabled": false})));
    }

    #[test]
    fn launch_status_records_what_a_verifier_needs() {
        let id: Uuid = "00112233-4455-6677-8899-aabbccddeeff".parse().unwrap();
        // 표가 없는 펌웨어: measurement는 비우고 나머지는 남긴다(VM은 막지 않음).
        let s = launch_status(
            id,
            CvmTech::SevSnp,
            b"not ovmf",
            4,
            Some(0xa10f11),
            Some(true),
            7,
        );
        assert_eq!(
            s,
            VmConfidentialStatus {
                tech: CvmTech::SevSnp,
                node: Uuid::nil(),
                started_at: 7,
                measurement: String::new(),
                host_data: "b6c015c8fbb2bffff70f9a275f932223b4f1ac8eb6ae847de515b4528b8a31db"
                    .into(),
                firmware_sha256: sha("not ovmf"),
                vcpus: 4,
                cpu_sig: Some("0xa10f11".into()),
                policy: Some("0x30000".into()),
                verified: Some(true),
            }
        );
        let t = launch_status(id, CvmTech::Tdx, &[], 2, None, None, 9);
        assert_eq!(t.measurement, "");
        assert_eq!(t.firmware_sha256, "");
        assert_eq!(
            t.host_data,
            orbivisor_types::cvm::binding_hex(CvmTech::Tdx, id)
        );
        assert_eq!((t.cpu_sig, t.policy, t.verified), (None, None, None));
    }
}
