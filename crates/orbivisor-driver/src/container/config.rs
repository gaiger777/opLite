//! 컨테이너 하나를 켜는 데 쓰는 것과 `crun`에 줄 OCI 설정.

use std::path::{Path, PathBuf};

use orbivisor_types::numa::CpuSet;
use orbivisor_types::runtime::VmRuntimeSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ids::UID_COUNT;
use crate::selinux::{CONTAINER_DOMAIN, Categories};

/// `cpu.max`의 주기(마이크로초)
pub(crate) const CPU_PERIOD: u64 = 100_000;
/// 프로세스·스레드 수의 상한. 컨테이너 하나가 노드의 pid를 다 쓰지 못하게 한다.
const PIDS_LIMIT: u32 = 10_000;
/// 사용자 이름공간 안의 권한. SELinux 정책(`orbivisor.cil`)의 `cap_userns`와 같은 목록이다. 모듈 넣기, 시간 바꾸기, 장치 만들기는 없다.
const CAPABILITIES: [&str; 18] = [
    "CAP_CHOWN",
    "CAP_DAC_OVERRIDE",
    "CAP_FOWNER",
    "CAP_FSETID",
    "CAP_KILL",
    "CAP_SETGID",
    "CAP_SETUID",
    "CAP_SETPCAP",
    "CAP_NET_BIND_SERVICE",
    "CAP_NET_ADMIN",
    "CAP_NET_RAW",
    "CAP_SYS_CHROOT",
    "CAP_SYS_ADMIN",
    "CAP_SYS_BOOT",
    "CAP_SYS_PTRACE",
    "CAP_SYS_RESOURCE",
    "CAP_AUDIT_WRITE",
    "CAP_SETFCAP",
];
/// 노드 전체의 정보가 보이는 것
const MASKED: [&str; 12] = [
    "/proc/acpi",
    "/proc/asound",
    "/proc/kcore",
    "/proc/keys",
    "/proc/latency_stats",
    "/proc/timer_list",
    "/proc/timer_stats",
    "/proc/sched_debug",
    "/proc/scsi",
    "/sys/firmware",
    "/sys/devices/virtual/powercap",
    // 배열의 인증 키가 누구나 읽는 파일로 있다.
    "/sys/devices/virtual/nvme-fabrics",
];
const READ_ONLY: [&str; 5] = [
    "/proc/bus",
    "/proc/fs",
    "/proc/irq",
    "/proc/sys",
    "/proc/sysrq-trigger",
];
/// lxcfs가 컨테이너의 제한값으로 만들어 주는 `/proc` 파일
const LXCFS_FILES: [&str; 6] = ["cpuinfo", "diskstats", "meminfo", "stat", "swaps", "uptime"];

/// 켤 때 데몬이 정해 상태 디렉터리에 적고 지킴이가 읽는 것. NIC·CPU·메모리는 도는 동안 바뀌면 다시 적는다(안에서 재부팅하면 지킴이가
/// 다시 읽는다).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Launch {
    pub spec: VmRuntimeSpec,
    /// 지금 vCPU 수와 메모리(켠 뒤 바뀌면 `spec`의 켤 때 값과 다르다)
    pub vcpus: u16,
    pub memory_mib: u32,
    /// 컨테이너 0번 사용자의 노드 UID
    pub uid_base: u32,
    /// SELinux 범주. SELinux가 꺼진 노드면 없다.
    pub categories: Option<Categories>,
    /// 쓸 CPU
    pub cpus: Option<CpuSet>,
    /// 루트 볼륨의 파일이나 블록 장치
    pub root: PathBuf,
    /// 콘솔 기록
    pub log: PathBuf,
    /// 이 노드의 클러스터 태그(관리 이름 브리지를 가린다)
    pub cluster_tag: Option<String>,
    pub crun: PathBuf,
    /// lxcfs가 마운트된 디렉터리(있는 노드만)
    pub lxcfs: Option<PathBuf>,
}

/// `crun`의 OCI 설정. `rootfs`는 마운트한 루트, `cgroup`은 컨테이너의 cgroup이다.
pub fn oci_config(launch: &Launch, rootfs: &Path, cgroup: &str) -> Value {
    let spec = &launch.spec;
    let nesting = spec.container.is_some_and(|c| c.nesting);
    let mut mounts = vec![
        mount("/proc", "proc", "proc", &["nosuid", "noexec", "nodev"]),
        mount(
            "/dev",
            "tmpfs",
            "tmpfs",
            &["nosuid", "strictatime", "mode=755", "size=65536k"],
        ),
        mount(
            "/dev/pts",
            "devpts",
            "devpts",
            &[
                "nosuid",
                "noexec",
                "newinstance",
                "ptmxmode=0666",
                "mode=0620",
                "gid=5",
            ],
        ),
        mount(
            "/dev/shm",
            "tmpfs",
            "shm",
            &["nosuid", "nodev", "mode=1777"],
        ),
        mount(
            "/dev/mqueue",
            "mqueue",
            "mqueue",
            &["nosuid", "noexec", "nodev"],
        ),
        mount(
            "/sys",
            "sysfs",
            "sysfs",
            &["nosuid", "noexec", "nodev", "ro"],
        ),
        // 자기 cgroup만 보인다(cgroup 이름공간). systemd가 그 아래를 나눠 쓴다.
        mount(
            "/sys/fs/cgroup",
            "cgroup",
            "cgroup",
            &["nosuid", "noexec", "nodev", "relatime", "rw"],
        ),
        mount("/run", "tmpfs", "tmpfs", &["nosuid", "nodev", "mode=755"]),
        mount("/tmp", "tmpfs", "tmpfs", &["nosuid", "nodev", "mode=1777"]),
    ];
    if let Some(dir) = &launch.lxcfs {
        for file in LXCFS_FILES {
            let source = dir.join("proc").join(file);
            mounts.push(mount(
                &format!("/proc/{file}"),
                "bind",
                &source.to_string_lossy(),
                &["bind", "nosuid", "nodev", "noexec"],
            ));
        }
    }
    let map = json!([{ "containerID": 0, "hostID": launch.uid_base, "size": UID_COUNT }]);
    let memory = u64::from(launch.memory_mib) << 20;
    let mut cpu = json!({ "quota": cpu_quota(launch.vcpus.into()), "period": CPU_PERIOD });
    if let Some(cpus) = &launch.cpus {
        cpu["cpus"] = cpus.to_string().into();
    }
    let hidden = |paths: &[&str]| if nesting { json!([]) } else { json!(paths) };
    let namespaces =
        ["pid", "network", "ipc", "uts", "mount", "user", "cgroup"].map(|t| json!({ "type": t }));
    let mut config = json!({
        "ociVersion": "1.0.2",
        "hostname": hostname(&spec.name),
        "root": { "path": rootfs, "readonly": false },
        "process": {
            "terminal": true,
            "user": { "uid": 0, "gid": 0 },
            "args": ["/sbin/init"],
            "cwd": "/",
            "env": [
                "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                "TERM=linux",
                "container=orbivisor",
            ],
            "capabilities": {
                "bounding": CAPABILITIES,
                "effective": CAPABILITIES,
                "permitted": CAPABILITIES,
            },
            // 안에서 `sudo`·`su`를 쓴다. 이름공간 밖의 권한은 늘지 않는다.
            "noNewPrivileges": false,
        },
        "mounts": mounts,
        "linux": {
            "cgroupsPath": cgroup,
            "namespaces": namespaces,
            "uidMappings": map,
            "gidMappings": map,
            "resources": {
                // 장치는 crun이 늘 만드는 여섯(null·zero·full·random·urandom·tty)만 열린다.
                "devices": [{ "allow": false, "access": "rwm" }],
                // `swap`은 메모리와 스왑을 더한 값이다: 스왑을 쓰지 않는다.
                "memory": { "limit": memory, "swap": memory },
                "cpu": cpu,
                "pids": { "limit": PIDS_LIMIT },
            },
            "maskedPaths": hidden(&MASKED),
            "readonlyPaths": hidden(&READ_ONLY),
            "seccomp": seccomp(),
        },
    });
    if let Some(c) = launch.categories {
        config["process"]["selinuxLabel"] =
            format!("system_u:system_r:{CONTAINER_DOMAIN}:{c}").into();
        config["linux"]["mountLabel"] = file_label(c).into();
    }
    config
}

/// 범주 `c`의 컨테이너가 쓰는 파일의 문맥
pub(crate) fn file_label(c: Categories) -> String {
    format!("system_u:object_r:container_file_t:{c}")
}

/// vCPU `vcpus`개의 `cpu.max` 몫(주기 [`CPU_PERIOD`]마다 마이크로초)
pub(crate) fn cpu_quota(vcpus: u32) -> u64 {
    u64::from(vcpus) * CPU_PERIOD
}

fn mount(destination: &str, kind: &str, source: &str, options: &[&str]) -> Value {
    json!({ "destination": destination, "type": kind, "source": source, "options": options })
}

/// 이름에서 호스트 이름으로 쓸 수 있는 글자만 남긴다. 안쪽 systemd가 `/etc/hostname`을 읽기 전까지만 쓰인다.
fn hostname(name: &str) -> String {
    name.chars()
        .take(63)
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// `seccomp.json`(containers-common 6.1의 기본 허용 목록을 [`CAPABILITIES`]로 풀고 위험한 것을 뺀 것)을 이 CPU의 필터로
fn seccomp() -> Value {
    let list: Value = serde_json::from_str(include_str!("seccomp.json")).expect("bundled list");
    let arch = std::env::consts::ARCH;
    let architectures = match arch {
        "x86_64" => json!(["SCMP_ARCH_X86_64", "SCMP_ARCH_X86", "SCMP_ARCH_X32"]),
        _ => json!(["SCMP_ARCH_AARCH64", "SCMP_ARCH_ARM"]),
    };
    let mut rules = vec![
        json!({ "names": list["deny"], "action": "SCMP_ACT_ERRNO", "errnoRet": libc::EPERM }),
        json!({ "names": list["allow"], "action": "SCMP_ACT_ALLOW" }),
    ];
    if list["allow_arch"][arch].is_array() {
        rules.push(json!({ "names": list["allow_arch"][arch], "action": "SCMP_ACT_ALLOW" }));
    }
    rules.extend(list["rules"].as_array().into_iter().flatten().cloned());
    json!({
        "defaultAction": "SCMP_ACT_ERRNO",
        // 모르는 호출은 ENOSYS: libc가 옛 호출로 물러난다.
        "defaultErrnoRet": 38,
        "architectures": architectures,
        "syscalls": rules,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn launch(nesting: bool) -> Launch {
        let spec = json!({
            "id": "0192d2a0-0000-7000-8000-000000000001", "name": "Web 서버_1", "cpu": { "cores": 2 },
            "memory_mib": 512, "firmware": "uefi", "machine": "virt", "disks": [], "nics": [],
            "container": { "nesting": nesting },
        });
        Launch {
            spec: serde_json::from_value(spec).unwrap(),
            vcpus: 2,
            memory_mib: 512,
            log: "/state/serial.log".into(),
            uid_base: 1_065_536,
            categories: Some(Categories(3, 4)),
            cpus: Some("2-3".parse().unwrap()),
            root: "/dev/vg/root".into(),
            cluster_tag: None,
            crun: "crun".into(),
            lxcfs: None,
        }
    }

    fn config(launch: &Launch) -> Value {
        oci_config(launch, "/run/ct/root".as_ref(), "/system.slice/x/ct")
    }

    /// 격리하는 칸이 모두 있는지. 하나라도 빠지면 무엇이 빠졌는지 알린다.
    fn check_hardened(c: &Value) -> Result<(), String> {
        let need = |ok: bool, what: &str| ok.then_some(()).ok_or_else(|| what.to_string());
        let types: Vec<&str> = c["linux"]["namespaces"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n["type"].as_str())
            .collect();
        for ns in ["pid", "network", "ipc", "uts", "mount", "user", "cgroup"] {
            need(types.contains(&ns), ns)?;
        }
        for map in ["uidMappings", "gidMappings"] {
            need(
                c["linux"][map] == json!([{"containerID": 0, "hostID": 1_065_536, "size": 65536}]),
                map,
            )?;
        }
        need(
            c["process"]["selinuxLabel"] == "system_u:system_r:orbivisor_container_t:s0:c3,c4",
            "label",
        )?;
        need(
            c["linux"]["mountLabel"] == "system_u:object_r:container_file_t:s0:c3,c4",
            "mount label",
        )?;
        need(
            c["linux"]["seccomp"]["defaultAction"] == "SCMP_ACT_ERRNO",
            "seccomp",
        )?;
        let masked = c["linux"]["maskedPaths"].as_array().map_or(0, Vec::len);
        need(masked >= 10, "masked paths")?;
        let read_only = c["linux"]["readonlyPaths"].to_string();
        need(read_only.contains("/proc/sys\""), "read-only paths")?;
        need(
            c["linux"]["resources"]["devices"] == json!([{"allow": false, "access": "rwm"}]),
            "devices",
        )?;
        need(c["linux"].get("devices").is_none(), "extra devices")?;
        for limit in ["memory", "pids", "cpu"] {
            need(c["linux"]["resources"][limit].is_object(), limit)?;
        }
        let caps = &c["process"]["capabilities"];
        need(
            caps["bounding"].as_array().is_some_and(|b| b.len() == 18),
            "capabilities",
        )?;
        need(caps.get("ambient").is_none(), "ambient capabilities")?;
        need(c["process"]["noNewPrivileges"] == false, "setuid programs")?;
        Ok(())
    }

    #[test]
    fn every_isolation_setting_is_there() {
        let c = config(&launch(false));
        assert_eq!(check_hardened(&c), Ok(()));
        for path in [
            "/linux/namespaces/5",
            "/linux/uidMappings",
            "/linux/gidMappings",
            "/process/selinuxLabel",
            "/linux/mountLabel",
            "/linux/seccomp",
            "/linux/maskedPaths",
            "/linux/readonlyPaths",
            "/linux/resources/devices",
            "/linux/resources/pids",
            "/process/capabilities",
        ] {
            let mut broken = c.clone();
            *broken.pointer_mut(path).unwrap() = Value::Null;
            assert!(check_hardened(&broken).is_err(), "{path}");
        }
    }

    /// 중첩은 `/proc` 가리기만 푼다.
    #[test]
    fn nesting_only_uncovers_proc() {
        let plain = config(&launch(false));
        let mut nested = config(&launch(true));
        assert_eq!(nested["linux"]["maskedPaths"], json!([]));
        assert_eq!(nested["linux"]["readonlyPaths"], json!([]));
        for paths in ["maskedPaths", "readonlyPaths"] {
            nested["linux"][paths] = plain["linux"][paths].clone();
        }
        assert_eq!(nested, plain);
    }

    #[test]
    fn dangerous_system_calls_are_not_allowed() {
        let c = config(&launch(true));
        let rules = c["linux"]["seccomp"]["syscalls"].as_array().unwrap();
        let allowed: Vec<&str> = rules
            .iter()
            .filter(|r| r["action"] == "SCMP_ACT_ALLOW" && r.get("args").is_none())
            .flat_map(|r| r["names"].as_array().unwrap())
            .filter_map(Value::as_str)
            .collect();
        for call in ["read", "clone3", "mount", "unshare", "execve"] {
            assert!(allowed.contains(&call), "{call}");
        }
        for call in [
            "kexec_load",
            "init_module",
            "finit_module",
            "bpf",
            "perf_event_open",
            "open_by_handle_at",
            "userfaultfd",
            "io_uring_setup",
            "add_key",
            "swapon",
        ] {
            assert!(!allowed.contains(&call), "{call}");
        }
        // vsock(40)은 노드의 다른 VM에 닿을 수 있다. 커널은 앞 32비트를 버리므로 40과 같은지로 막으면 0x100000028이 지난다.
        let socket: Vec<_> = rules
            .iter()
            .filter(|r| r["names"] == json!(["socket"]))
            .map(|r| (&r["action"], &r["args"][0]["op"], &r["args"][0]["value"]))
            .collect();
        assert_eq!(
            json!(socket),
            json!([
                ["SCMP_ACT_ERRNO", "SCMP_CMP_GE", 40],
                ["SCMP_ACT_ALLOW", "SCMP_CMP_LT", 40]
            ])
        );
        // 32비트 프로그램의 같은 길: 인자가 메모리에 있어 필터가 보지 못한다.
        assert!(!allowed.contains(&"socketcall"));
    }

    /// 노드를 바꾸는 권한이 없고 노드의 정보가 보이는 자리를 가린다.
    #[test]
    fn capabilities_and_masks_name_the_right_things() {
        for cap in [
            "CAP_SYS_MODULE",
            "CAP_SYS_RAWIO",
            "CAP_SYS_TIME",
            "CAP_MKNOD",
            "CAP_BPF",
            "CAP_PERFMON",
            "CAP_SYSLOG",
            "CAP_MAC_ADMIN",
            "CAP_MAC_OVERRIDE",
            "CAP_DAC_READ_SEARCH",
            "CAP_NET_BROADCAST",
        ] {
            assert!(!CAPABILITIES.contains(&cap), "{cap}");
        }
        for path in [
            "/proc/kcore",
            "/proc/keys",
            "/proc/timer_list",
            "/sys/firmware",
        ] {
            assert!(MASKED.contains(&path), "{path}");
        }
        for path in ["/proc/sys", "/proc/sysrq-trigger", "/proc/irq", "/proc/bus"] {
            assert!(READ_ONLY.contains(&path), "{path}");
        }
    }

    #[test]
    fn limits_come_from_the_spec() {
        let mut l = launch(false);
        let c = config(&l);
        let r = &c["linux"]["resources"];
        assert_eq!(r["memory"], json!({"limit": 512 << 20, "swap": 512 << 20}));
        assert_eq!(
            r["cpu"],
            json!({"quota": 200_000, "period": 100_000, "cpus": "2-3"})
        );
        assert_eq!(c["hostname"], "Web----1");
        assert_eq!(c["root"]["path"], "/run/ct/root");
        assert_eq!(c["linux"]["cgroupsPath"], "/system.slice/x/ct");
        // SELinux가 꺼진 노드
        l.categories = None;
        let c = config(&l);
        assert!(c["process"].get("selinuxLabel").is_none());
        assert!(c["linux"].get("mountLabel").is_none());
    }

    /// lxcfs가 있으면 `free`·`uptime`이 제한값을 보인다.
    #[test]
    fn lxcfs_covers_proc_files() {
        let mut l = launch(false);
        let count = config(&l)["mounts"].as_array().unwrap().len();
        l.lxcfs = Some("/var/lib/lxcfs".into());
        let c = config(&l);
        let mounts = c["mounts"].as_array().unwrap();
        assert!(mounts.len() > count);
        assert!(
            mounts.iter().any(|m| m["destination"] == "/proc/meminfo"
                && m["source"] == "/var/lib/lxcfs/proc/meminfo")
        );
    }
}
