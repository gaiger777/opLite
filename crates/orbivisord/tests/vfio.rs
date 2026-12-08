//! vfio 길 시험(계획 94-9): 흉내 IOMMU 위에서 우리 코드로 PCI 장치를 vfio-pci에 묶고 `gpu_args` 인자로 중첩 VM에 넘긴다.
//!
//! 1. 호스트(이 시험): L1 QEMU를 `-machine q35,kernel-irqchip=split -device intel-iommu,intremap=on,caching-mode=on
//!    -device edu`로 켠다(KVM이 있으면 KVM). 커널은 호스트 커널(또는 `ORBIVISOR_VFIO_KERNEL_ROOT` — `boot/vmlinuz-<판>`과
//!    `lib/modules/<판>`이 든 디렉터리), initramfs는 이 시험이 만든다: busybox, vfio 모듈, 이 시험 바이너리(L1 도우미), L2용
//!    QEMU(공유 라이브러리·accel 모듈·펌웨어 몇 개), L2 커널(같은 커널)과 L2 initramfs(busybox).
//! 2. L1 안(`l1_inside`, `ORBIVISOR_VFIO_L1=1`): `edu`(`1234:11e8`)를 찾아 `orbivisor_driver::gpu::bind_vfio`로 묶고
//!    (`on_vfio`·`/dev/vfio/<그룹>` 확인), `orbivisor_qemu::gpu::gpu_args`가 만든 인자로 L2 QEMU를 켠다(L2는 TCG — L1
//!    안의 KVM은 기대하지 않는다).
//! 3. L2 init이 `lspci -n`을 표지 사이에 찍고(busybox에 lspci가 없으면 sysfs 목록), 호스트가 L1 시리얼에서 `1234:11e8`을 찾는다.
//!
//! 정적 `bind` 도우미를 따로 빌드하지 않고 이 시험 바이너리를 공유 라이브러리와 함께 L1에 싣는다(같은 `bind_vfio` 코드 길).
//! Linux x86_64·root에서만 돈다: `sudo -E cargo test -p orbivisord --features vfio-it --test vfio -- --nocapture`
//! (QEMU가 PATH 밖이면 `ORBIVISOR_TEST_QEMU=<qemu-system-x86_64>`).
#![cfg(feature = "vfio-it")]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use orbivisor_driver::gpu::bind_vfio;
use orbivisor_driver::gpu::vgpu::{bar_bytes, on_vfio};
use orbivisor_qemu::gpu::gpu_args;
use orbivisor_types::runtime::{GpuSource, RuntimeGpu};
use orbivisor_types::vm::{Firmware, MachineType};

/// L1 도우미로 돌 때 init이 주는 환경 변수
const L1_ENV: &str = "ORBIVISOR_VFIO_L1";
/// L1 안의 고정 경로
const L1_QEMU: &str = "/usr/bin/qemu-system-x86_64";
const L1_QEMU_DATA: &str = "/usr/share/qemu";
const L2_KERNEL: &str = "/boot/vmlinuz";
const L2_INITRD: &str = "/l2.cpio";
/// L2 init이 PCI 목록 앞뒤에 찍는 표지
const BEGIN: &str = "VFIO-IT-L2-PCI-BEGIN";
const END: &str = "VFIO-IT-L2-PCI-END";
/// `edu`의 vendor:device(lspci -n 꼴)
const EDU_ID: &str = "1234:11e8";
/// 전체 제한(L1 부팅 + L2 TCG 부팅)
const TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// L2에 넘길 펌웨어(있는 것만 — q35 SeaBIOS와 `-kernel` 옵션 ROM)
const FIRMWARE: &[&str] = &[
    "bios-256k.bin",
    "linuxboot_dma.bin",
    "linuxboot.bin",
    "kvmvapic.bin",
];

#[test]
fn edu_reaches_l2_through_vfio() {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        eprintln!("skipping: vfio-it needs Linux x86_64 (intel-iommu, vfio)");
        return;
    }
    assert_eq!(
        unsafe { libc::geteuid() },
        0,
        "vfio-it needs root (reads /boot/vmlinuz-*, resolves kernel modules)"
    );
    let initrd = build_l1_initramfs();
    let image = std::env::temp_dir().join(format!("orbivisor-vfio-it-{}.cpio", std::process::id()));
    std::fs::write(&image, &initrd.bytes).unwrap();
    let serial = run_l1(&initrd.kernel, &image);
    let _ = std::fs::remove_file(&image);

    let block = l2_block(&serial).unwrap_or_else(|| {
        panic!("L2 never printed its PCI list ({BEGIN} … {END}); see the L1 serial log above")
    });
    assert!(
        block.iter().any(|l| l.contains(EDU_ID)),
        "L2 does not see {EDU_ID} (edu through vfio-pci): {block:#?}"
    );
}

/// L1 안에서 init이 부르는 도우미(호스트에서 바로 돌리지 않는다).
#[test]
#[ignore = "runs inside the L1 guest started by edu_reaches_l2_through_vfio"]
fn l1_inside() {
    if std::env::var_os(L1_ENV).is_none() {
        eprintln!("skipping: only runs inside the vfio-it L1 guest ({L1_ENV}=1)");
        return;
    }
    let root = Path::new("/");
    let address = find_pci(root, "0x1234", "0x11e8").expect("no edu (1234:11e8) in L1");
    println!("VFIO-IT edu at {address}");
    let dev = root.join("sys/bus/pci/devices").join(&address);
    let group = std::fs::read_link(dev.join("iommu_group"))
        .expect("edu has no IOMMU group (intel-iommu off?)");
    let group = group.file_name().unwrap().to_string_lossy().into_owned();
    println!("VFIO-IT edu IOMMU group {group}");

    let writes = bind_vfio(root, &address, &[]).expect("bind_vfio");
    println!("VFIO-IT bind_vfio wrote {writes:?}");
    assert!(
        on_vfio(root, &address),
        "edu is not on vfio-pci after bind_vfio"
    );
    let node = root.join("dev/vfio").join(&group);
    assert!(node.exists(), "{} missing", node.display());

    let gpu = RuntimeGpu {
        source: GpuSource::Pci(address.clone()),
        functions: vec![],
        display: false,
        bar_bytes: bar_bytes(root, &address),
    };
    let args = gpu_args(&[gpu], MachineType::Q35, Firmware::Bios);
    let mut cmd = Command::new(L1_QEMU);
    cmd.args([
        "-L",
        L1_QEMU_DATA,
        "-machine",
        "q35",
        "-accel",
        "tcg",
        "-m",
        "256",
    ])
    .args(["-smp", "1", "-nodefaults", "-no-reboot", "-display", "none"])
    .args([
        "-serial", "stdio", "-kernel", L2_KERNEL, "-initrd", L2_INITRD,
    ])
    .args(["-append", "console=ttyS0 panic=-1 loglevel=4"]);
    for (flag, value) in &args {
        cmd.arg(flag).arg(value);
    }
    println!("VFIO-IT L2 command: {cmd:?}");
    // L2 시리얼은 L1 콘솔로 그대로 나간다(호스트가 표지를 찾는다).
    let status = cmd.stdin(Stdio::null()).status().expect("start L2 QEMU");
    println!("VFIO-IT L2 QEMU exited: {status}");
    assert!(status.success(), "L2 QEMU failed: {status}");
}

/// vendor·device(sysfs 꼴 `0x1234`)가 맞는 첫 PCI 장치 주소
fn find_pci(root: &Path, vendor: &str, device: &str) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(root.join("sys/bus/pci/devices"))
        .ok()?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    names.into_iter().find(|a| {
        let read = |f: &str| {
            std::fs::read_to_string(root.join("sys/bus/pci/devices").join(a).join(f))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        read("vendor") == vendor && read("device") == device
    })
}

/// 시리얼 줄에서 L2 PCI 목록(표지 사이)
fn l2_block(serial: &[String]) -> Option<Vec<String>> {
    let begin = serial.iter().position(|l| l.contains(BEGIN))?;
    let len = serial[begin + 1..].iter().position(|l| l.contains(END))?;
    Some(serial[begin + 1..begin + 1 + len].to_vec())
}

/// L1 QEMU를 켜고 시리얼 줄을 모은다(끝나거나 제한 시간까지).
fn run_l1(kernel: &Path, initrd: &Path) -> Vec<String> {
    let kvm = Path::new("/dev/kvm").exists();
    let machine = if kvm {
        "q35,accel=kvm,kernel-irqchip=split"
    } else {
        "q35,accel=tcg"
    };
    let mut cmd = Command::new(qemu());
    cmd.args([
        "-machine",
        machine,
        "-cpu",
        if kvm { "host" } else { "max" },
    ])
    .args(["-m", "2048", "-smp", "2", "-nodefaults", "-no-reboot"])
    .args(["-display", "none", "-serial", "stdio"])
    // intel-iommu는 다른 PCI 장치보다 먼저 와야 한다.
    .args(["-device", "intel-iommu,intremap=on,caching-mode=on"])
    .args(["-device", "edu"])
    .arg("-kernel")
    .arg(kernel)
    .arg("-initrd")
    .arg(initrd)
    .args([
        "-append",
        "console=ttyS0 panic=-1 loglevel=4 intel_iommu=on",
    ]);
    eprintln!("L1 command: {cmd:?}");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start L1 QEMU");
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n') {
            let Ok(line) = line else { break };
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + TIMEOUT;
    let mut lines = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(line) => {
                eprintln!("L1| {line}");
                let done = line.contains(END);
                lines.push(line);
                if done {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                eprintln!("L1 timed out after {TIMEOUT:?}");
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    lines
}

fn qemu() -> PathBuf {
    match std::env::var_os("ORBIVISOR_TEST_QEMU") {
        Some(q) => q.into(),
        None => which("qemu-system-x86_64"),
    }
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found in PATH"))
}

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(
        out.status.success(),
        "{cmd:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

struct L1Image {
    kernel: PathBuf,
    bytes: Vec<u8>,
}

/// L1 initramfs(설명은 맨 위)
fn build_l1_initramfs() -> L1Image {
    let (kroot, kver) = kernel_root();
    let kernel = kroot.join(format!("boot/vmlinuz-{kver}"));
    let kernel_bytes =
        std::fs::read(&kernel).unwrap_or_else(|e| panic!("{}: {e}", kernel.display()));
    let busybox = which("busybox");

    // L2: busybox와 PCI 목록을 찍고 끄는 init
    let mut l2 = Tree::default();
    let l2_libs = l2.binary(&busybox, "bin/busybox");
    l2.file(
        "init",
        init_script(
            &l2_libs,
            &format!(
                "echo {BEGIN}\n\
                 if busybox lspci >/dev/null 2>&1; then lspci -n; else\n\
                 echo 'no lspci applet; sysfs list:'\n\
                 for d in /sys/bus/pci/devices/*; do v=$(cat $d/vendor); i=$(cat $d/device); echo \"${{d##*/}} ${{v#0x}}:${{i#0x}}\"; done\n\
                 fi\n\
                 echo {END}\n"
            ),
        ),
        0o755,
    );

    // L1
    let mut l1 = Tree::default();
    let mut libs = l1.binary(&busybox, "bin/busybox");
    let helper = helper_binary();
    libs.extend(l1.binary(&helper, "vfio-it"));
    if helper.starts_with(std::env::temp_dir()) {
        let _ = std::fs::remove_file(&helper);
    }
    let qemu = qemu();
    libs.extend(l1.binary(&qemu, L1_QEMU.trim_start_matches('/')));
    for module in qemu_accel_modules(&qemu) {
        let rel = module.display().to_string();
        libs.extend(l1.binary(&module, rel.trim_start_matches('/')));
    }
    // 우분투는 SeaBIOS(`/usr/share/seabios`)와 `-kernel` 옵션 ROM(`/usr/share/qemu`)을 다른 곳에 둔다 — 파일마다 찾는다.
    let data = qemu_data_dirs(&qemu);
    for f in FIRMWARE {
        match data.iter().find_map(|d| std::fs::read(d.join(f)).ok()) {
            Some(bytes) => l1.file(
                &format!("{}/{f}", L1_QEMU_DATA.trim_start_matches('/')),
                bytes,
                0o644,
            ),
            None => eprintln!("firmware {f} not found in {data:?}"),
        }
    }
    l1.file(L2_KERNEL.trim_start_matches('/'), kernel_bytes, 0o644);
    l1.file(L2_INITRD.trim_start_matches('/'), l2.cpio(), 0o644);
    let mut insmod = String::new();
    for (i, ko) in kernel_modules(&kroot, &kver).into_iter().enumerate() {
        let name = format!(
            "modules/{i:02}-{}.ko",
            ko.file_name()
                .unwrap()
                .to_string_lossy()
                .split('.')
                .next()
                .unwrap()
        );
        l1.file(&name, decompress(&ko), 0o644);
        insmod.push_str(&format!(
            "insmod /{name} || echo 'VFIO-IT insmod {name} failed'\n"
        ));
    }
    l1.file(
        "init",
        init_script(
            &libs,
            &format!(
                "{insmod}echo VFIO-IT-L1-UP\n\
                 {L1_ENV}=1 /vfio-it l1_inside --exact --ignored --nocapture --test-threads 1\n\
                 echo \"VFIO-IT-L1-HELPER-EXIT $?\"\n"
            ),
        ),
        0o755,
    );
    L1Image {
        kernel,
        bytes: l1.cpio(),
    }
}

/// init 공통 앞뒤: 가상 파일 시스템, busybox 애플릿 링크, 라이브러리 경로, 끝에 끄기
fn init_script(libs: &BTreeSet<String>, body: &str) -> Vec<u8> {
    let path: Vec<&str> = libs.iter().map(String::as_str).collect();
    format!(
        "#!/bin/busybox sh\n\
         /bin/busybox mkdir -p /proc /sys /dev /tmp /run\n\
         /bin/busybox mount -t proc proc /proc\n\
         /bin/busybox mount -t sysfs sysfs /sys\n\
         /bin/busybox mount -t devtmpfs devtmpfs /dev\n\
         /bin/busybox --install -s /bin\n\
         export PATH=/bin LD_LIBRARY_PATH={}\n\
         {body}poweroff -f\n",
        path.join(":")
    )
    .into_bytes()
}

/// L1 도우미 = 이 시험 바이너리(디버그 정보를 뺀 사본, `objcopy`가 없으면 그대로)
fn helper_binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let stripped = std::env::temp_dir().join(format!("orbivisor-vfio-it-{}", std::process::id()));
    let ok = Command::new("objcopy")
        .arg("--strip-debug")
        .arg(&exe)
        .arg(&stripped)
        .status()
        .is_ok_and(|s| s.success());
    if ok { stripped } else { exe }
}

/// 커널 뿌리와 판: `ORBIVISOR_VFIO_KERNEL_ROOT`(그 안 `boot/vmlinuz-<판>`) 또는 `/`와 지금 커널
fn kernel_root() -> (PathBuf, String) {
    if let Some(root) = std::env::var_os("ORBIVISOR_VFIO_KERNEL_ROOT") {
        let root = PathBuf::from(root);
        let ver = std::fs::read_dir(root.join("boot"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .find_map(|n| n.strip_prefix("vmlinuz-").map(str::to_string))
            .expect("no boot/vmlinuz-* under ORBIVISOR_VFIO_KERNEL_ROOT");
        return (root, ver);
    }
    let ver = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap();
    ("/".into(), ver.trim().to_string())
}

/// vfio_pci·vfio_iommu_type1을 싣는 데 필요한 모듈 파일(차례대로, 커널에 든 것은 없음)
fn kernel_modules(root: &Path, ver: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for m in ["vfio_pci", "vfio_iommu_type1"] {
        let text = run(Command::new("modprobe").arg("-d").arg(root).args([
            "-S",
            ver,
            "--show-depends",
            m,
        ]));
        for line in text.lines() {
            let Some(path) = line.strip_prefix("insmod ") else {
                continue; // builtin
            };
            let path = PathBuf::from(path.split_whitespace().next().unwrap());
            let path = if path.exists() {
                path
            } else {
                root.join(path.strip_prefix("/").unwrap())
            };
            if !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// `.ko.zst`·`.ko.xz`·`.ko.gz`를 풀어 준다(busybox insmod는 압축 모듈을 못 읽을 수 있다).
fn decompress(ko: &Path) -> Vec<u8> {
    let tool = match ko.extension().and_then(|e| e.to_str()) {
        Some("zst") => "zstd",
        Some("xz") => "xz",
        Some("gz") => "gzip",
        _ => return std::fs::read(ko).unwrap(),
    };
    let out = Command::new(tool).arg("-dc").arg(ko).output().unwrap();
    assert!(out.status.success(), "{tool} -dc {}", ko.display());
    out.stdout
}

/// QEMU 데이터 디렉터리(`-L help`가 알리는 곳 모두와 흔한 곳)
fn qemu_data_dirs(qemu: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = run(Command::new(qemu).args(["-L", "help"]))
        .lines()
        .map(|l| PathBuf::from(l.trim()))
        .collect();
    for d in [
        "/usr/share/qemu",
        "/usr/share/seabios",
        "/usr/lib/ipxe/qemu",
    ] {
        dirs.push(PathBuf::from(d));
    }
    dirs.retain(|d| d.is_dir());
    assert!(
        dirs.iter().any(|d| d.join("bios-256k.bin").exists()),
        "no QEMU data dir with bios-256k.bin in {dirs:?}"
    );
    dirs
}

/// 모듈로 나뉜 QEMU(데비안·우분투)의 accel 모듈(TCG가 모듈일 수 있다)
fn qemu_accel_modules(qemu: &Path) -> Vec<PathBuf> {
    let prefix = qemu
        .parent()
        .and_then(Path::parent)
        .unwrap_or(Path::new("/usr"));
    let dirs = [
        prefix.join("lib/x86_64-linux-gnu/qemu"),
        prefix.join("lib64/qemu"),
        prefix.join("lib/qemu"),
    ];
    let Some(dir) = dirs.iter().find(|d| d.is_dir()) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("accel-") && n.ends_with(".so"))
        })
        .collect();
    out.sort();
    out
}

/// initramfs 내용(뿌리에서의 상대 경로 → 항목)
#[derive(Default)]
struct Tree(BTreeMap<String, Node>);

enum Node {
    Dir,
    File(Vec<u8>, u32),
    Char(u32, u32),
}

impl Tree {
    fn file(&mut self, rel: &str, data: Vec<u8>, mode: u32) {
        let mut parent = Path::new(rel).parent();
        while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
            self.0.insert(p.display().to_string(), Node::Dir);
            parent = p.parent();
        }
        self.0.insert(rel.to_string(), Node::File(data, mode));
    }

    /// 실행 파일과 `ldd`가 알리는 공유 라이브러리를 같은 절대 경로에 넣고, 라이브러리 디렉터리들을 돌려준다.
    fn binary(&mut self, src: &Path, rel: &str) -> BTreeSet<String> {
        self.file(rel, std::fs::read(src).unwrap(), 0o755);
        let mut dirs = BTreeSet::new();
        // 정적 바이너리면 ldd가 실패하거나 "not a dynamic executable"을 알린다.
        let out = Command::new("ldd").arg(src).output().unwrap();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let lib = match line.split_once("=>") {
                Some((_, right)) => right.trim(),
                None => line.trim(),
            };
            let Some(lib) = lib.split_whitespace().next().filter(|l| l.starts_with('/')) else {
                continue;
            };
            self.file(
                lib.trim_start_matches('/'),
                std::fs::read(lib).unwrap(),
                0o755,
            );
            if let Some(dir) = Path::new(lib).parent() {
                dirs.insert(dir.display().to_string());
            }
        }
        dirs
    }

    /// newc cpio(커널이 그대로 푸는 꼴). `dev/console`을 늘 넣는다(init의 표준 입출력).
    fn cpio(mut self) -> Vec<u8> {
        self.0.insert("dev".into(), Node::Dir);
        self.0.insert("dev/console".into(), Node::Char(5, 1));
        let mut out = Vec::new();
        let mut ino = 1;
        for (name, node) in &self.0 {
            let (mode, data, rdev): (u32, &[u8], (u32, u32)) = match node {
                Node::Dir => (0o040755, &[], (0, 0)),
                Node::File(data, mode) => (0o100000 | mode, data, (0, 0)),
                Node::Char(major, minor) => (0o020600, &[], (*major, *minor)),
            };
            cpio_entry(&mut out, ino, name, mode, data, rdev);
            ino += 1;
        }
        cpio_entry(&mut out, ino, "TRAILER!!!", 0, &[], (0, 0));
        out
    }
}

fn cpio_entry(out: &mut Vec<u8>, ino: u32, name: &str, mode: u32, data: &[u8], rdev: (u32, u32)) {
    let nlink = if mode & 0o040000 != 0 { 2 } else { 1 };
    let fields = [
        ino,
        mode,
        0,
        0,
        nlink,
        0,
        data.len() as u32,
        0,
        0,
        rdev.0,
        rdev.1,
        name.len() as u32 + 1,
        0,
    ];
    out.extend_from_slice(b"070701");
    for f in fields {
        out.extend_from_slice(format!("{f:08x}").as_bytes());
    }
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    pad4(out);
    out.extend_from_slice(data);
    pad4(out);
}

fn pad4(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// cpio 꼴과 표지 찾기는 어디서나 본다(실제 부팅은 위 시험).
#[test]
fn cpio_and_marker_parsing() {
    let mut t = Tree::default();
    t.file("a/b/init", b"hi".to_vec(), 0o755);
    let bytes = t.cpio();
    assert!(bytes.starts_with(b"070701"));
    assert!(bytes.len().is_multiple_of(4));
    let text = String::from_utf8_lossy(&bytes);
    for name in [
        "a\0",
        "a/b\0",
        "a/b/init\0",
        "dev/console\0",
        "TRAILER!!!\0",
    ] {
        assert!(text.contains(name), "{name:?} missing");
    }
    let serial: Vec<String> = ["boot", BEGIN, "00:03.0 Class 00ff: 1234:11e8", END, "x"]
        .map(String::from)
        .into();
    assert_eq!(
        l2_block(&serial).unwrap(),
        ["00:03.0 Class 00ff: 1234:11e8"]
    );
    assert!(l2_block(&serial[..3]).is_none());
}
