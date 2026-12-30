//! 진짜 QEMU 둘을 이중화하는 시험(계획 177). `cargo test -p orbivisor-driver --features ft-it --test qemu_ft`
//! 두 하이퍼바이저가 한 호스트의 두 노드를 흉내 낸다. 디스크, tap, 실행 폴더는 저마다 따로다.
//! 손님은 0.2초마다 `디스크에 쓰고 CNT n`을 콘솔에 적으며, 7번 포트로 받은 것을 돌려준다.
#![cfg(all(feature = "ft-it", target_os = "linux"))]

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use orbivisor_driver::ft_gate::{ALIVE, FtGate, Gate};
use orbivisor_driver::qemu::ft::{FtLinks, FtSeat};
use orbivisor_driver::{
    DriverError, HostNet, Hypervisor, IpRoute, MirrorOptions, Nft, Overlay, OverlayChanges,
    QemuConfig, QemuHypervisor, RuntimeStatus, StopMode, Tap, migration_tls_dir, vm_state_dir,
    write_migration_tls,
};
use orbivisor_qemu::{Accel, HostProfile};
use orbivisor_types::ft::VmFt;
use orbivisor_types::network::tap_name;
use orbivisor_types::node::BridgeInfo;
use orbivisor_types::runtime::{
    DiskKind, ImageFormat, NicBackend, RuntimeDisk, RuntimeNic, VmRuntimeSpec,
};
use orbivisor_types::vm::{Arch, CpuModel, CpuSpec, DiskBus, Firmware, NicModel};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use uuid::Uuid;

const HOST: &str = "127.0.0.1";
const BRIDGE: &str = "oplft0";
const QEMU: &str = "/opt/orbivisor/qemu-ft/bin/qemu-system-aarch64";
const DISK_BYTES: u64 = 64 << 20;

fn run(cmd: &str, args: &[&str]) -> String {
    let out = Command::new(cmd).args(args).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{cmd} {args:?}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

/// 두 노드의 tap 이름이 같은 접두사를 쓰므로 자기 것만 지운다.
#[derive(Debug)]
struct NodeNet {
    inner: IpRoute,
    index: usize,
}

#[async_trait]
impl HostNet for NodeNet {
    async fn bridges(&self) -> Result<Vec<BridgeInfo>, DriverError> {
        self.inner.bridges().await
    }
    async fn create_tap(&self, tap: &Tap) -> Result<(), DriverError> {
        self.inner.create_tap(tap).await
    }
    fn open_tap(&self, name: &str, queues: u8) -> Result<Vec<std::os::fd::OwnedFd>, DriverError> {
        self.inner.open_tap(name, queues)
    }
    async fn delete_vm_taps(&self, vm: Uuid) -> Result<(), DriverError> {
        self.inner.delete_tap(&tap_name(vm, self.index)).await
    }
    async fn delete_tap(&self, name: &str) -> Result<(), DriverError> {
        self.inner.delete_tap(name).await
    }
    async fn sync_overlays(&self, _: &str, _: &[Overlay]) -> Result<OverlayChanges, DriverError> {
        unimplemented!()
    }
}

struct Node {
    id: Uuid,
    root: PathBuf,
    config: QemuConfig,
    hv: QemuHypervisor,
    index: usize,
    cores: u16,
}

/// 데몬이 뜰 때처럼 하이퍼바이저를 연다. 살아 있는 QEMU에는 다시 붙는다.
async fn open(config: &QemuConfig) -> QemuHypervisor {
    QemuHypervisor::new(config.clone())
        .await
        .unwrap()
        .with_emulated_ft(true)
        .with_ft_gate(Arc::new(Nft::default()))
}

impl Node {
    /// 데몬만 다시 뜬다. QMP는 한 연결만 받으므로 옛 것을 먼저 내린다.
    async fn restart(&mut self) {
        let mut none = self.config.clone();
        none.run_dir = self.root.join("none");
        drop(std::mem::replace(&mut self.hv, open(&none).await));
        self.hv = open(&self.config).await;
    }

    fn seat(&self, vm: Uuid) -> FtSeat {
        FtSeat {
            epoch: 4,
            volumes: vec![Uuid::from_u128(9)],
            spec: self.vm(vm),
        }
    }

    fn disk(&self) -> PathBuf {
        self.root.join("disk.raw")
    }

    fn vm(&self, id: Uuid) -> VmRuntimeSpec {
        VmRuntimeSpec {
            disks: vec![RuntimeDisk {
                path: self.disk(),
                kind: DiskKind::File,
                format: ImageFormat::Raw,
                bus: DiskBus::VirtioBlk,
                boot_order: Some(1),
                shared: false,
                secrets: Default::default(),
                read_only: false,
                serial: None,
                wwn: None,
                rbd: None,
                discard: false,
            }],
            nics: vec![RuntimeNic {
                mac: "52:54:00:12:34:56".parse().unwrap(),
                model: NicModel::Virtio,
                queues: 1,
                backend: NicBackend::Tap {
                    ifname: tap_name(id, self.index),
                    bridge: BRIDGE.into(),
                    vlan: None,
                    mtu: None,
                    ovn_port: None,
                    qos: None,
                },
            }],
            cpu: CpuSpec {
                cores: self.cores,
                ..blank(id).cpu
            },
            ..blank(id)
        }
    }

    /// 손님이 콘솔에 적은 마지막 `CNT <부팅> <n>`
    fn count(&self, vm: Uuid) -> (String, u64) {
        let log = vm_state_dir(&self.root.join("state"), vm).join("serial.log");
        let text = String::from_utf8_lossy(&std::fs::read(log).unwrap_or_default()).into_owned();
        assert!(!text.contains("BADDISK"), "손님이 자기가 쓴 것을 못 읽음");
        text.lines()
            .filter_map(|l| {
                let mut w = l.trim().strip_prefix("CNT ")?.split(' ');
                Some((w.next()?.to_string(), w.next()?.parse().ok()?))
            })
            .next_back()
            .unwrap_or_default()
    }

    async fn moves_on(&self, vm: Uuid, by: u64) {
        let (boot, from) = self.count(vm);
        let limit = Instant::now() + Duration::from_secs(60);
        loop {
            let (now, n) = self.count(vm);
            if n >= from + by {
                assert!(boot.is_empty() || now == boot, "손님이 다시 켜짐");
                return;
            }
            assert!(Instant::now() < limit, "손님이 {n}에서 멈춤");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// 손님이 `n`까지 쓴 것 가운데 이 노드의 디스크에 없는 것
    fn missing(&self, boot: &str, n: u64) -> Vec<u64> {
        let disk = std::fs::read(self.disk()).unwrap();
        (n.saturating_sub(4000).max(1)..=n)
            .filter(|i| {
                let at = (i % 4096 * 4096) as usize;
                !disk[at..].starts_with(format!("{boot} {i}\0").as_bytes())
            })
            .collect()
    }

    async fn monitor(&self, vm: Uuid, line: &str) -> String {
        self.hv.human_monitor_command(vm, line).await.unwrap()
    }

    /// FT가 남긴 것이 있는지 견줄 QEMU 안의 이름들
    async fn parts(&self, vm: Uuid) -> String {
        let nodes = self.monitor(vm, "info block -n").await;
        let nodes: Vec<&str> = nodes.lines().filter_map(|l| l.split(':').next()).collect();
        let nodes: Vec<&&str> = nodes
            .iter()
            .filter(|n| !n.starts_with([' ', '#']))
            .collect();
        let mut out = format!("{nodes:?}\n");
        for line in [
            "info chardev",
            "qom-list /objects",
            "info network",
            "info block",
        ] {
            // 저절로 붙는 번호는 다를 수 있고, `qom-list`의 차례는 정해져 있지 않다.
            let text = self.monitor(vm, line).await;
            let mut lines: Vec<&str> = text.lines().filter(|l| !l.contains("#block")).collect();
            lines.sort();
            out.push_str(&lines.join("\n"));
        }
        out
    }
}

fn blank(id: Uuid) -> VmRuntimeSpec {
    VmRuntimeSpec {
        id,
        name: "ft-it".into(),
        cpu: CpuSpec {
            sockets: 1,
            cores: 2,
            // TCG의 `max`(`host`가 바뀌는 것)로는 QEMU 11.1.2에서 이 UEFI가 멈춘다.
            model: CpuModel::Named("cortex-a72".into()),
            max_vcpus: None,
            flags: Vec::new(),
            policy: Default::default(),
            thread_policy: None,
            emulator: None,
        },
        memory_mib: 256,
        firmware: Firmware::Uefi,
        machine: Arch::native().machine(),
        ft: Some(VmFt::default()),
        disks: vec![],
        nics: vec![],
        tpm_key: None,
        hardened: false,
        confidential: None,
        container: None,
        gpus: Vec::new(),
        shares: vec![],
        free_page_reporting: false,
        balloon: false,
        guest_os: None,
        scsi_controller: false,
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
        appliance: None,
    }
}

/// 커널을 바로 켜는 인자를 붙이는 FT용 QEMU. 판을 묻는 실행은 그대로 넘긴다.
fn guest_qemu(dir: &Path) -> PathBuf {
    let guest = std::env::var("ORBIVISOR_TEST_FT_GUEST").expect("ORBIVISOR_TEST_FT_GUEST");
    let path = dir.join("qemu-ft");
    let log = dir.join("colo.log").display().to_string();
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*-qmp*) exec {QEMU} \"$@\" -D {log} -msg timestamp=on -trace colo_vm_state_change -trace runstate_set -trace job_state_transition -kernel {guest}/Image -initrd {guest}/i2.gz \
         -append 'console=ttyAMA0 quiet rdinit=/init role=server';;\nesac\nexec {QEMU} \"$@\"\n"
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn node_config(root: &Path, qemu: &Path, index: usize) -> QemuConfig {
    let mut host = HostProfile::debian(Arch::native(), Accel::Tcg);
    host.ft_qemu = Some(qemu.to_path_buf());
    host.qemu_binary = qemu.to_path_buf();
    QemuConfig {
        host,
        run_dir: root.join("run"),
        state_dir: root.join("state"),
        net: Some(Arc::new(NodeNet {
            inner: IpRoute::default(),
            index,
        })),
        systemd_scope: false,
        sandbox: true,
        user: Default::default(),
        mcs: Default::default(),
        core_sched: false,
        swtpm: Default::default(),
        confidential: Default::default(),
    }
}

struct Pair {
    tmp: tempfile::TempDir,
    ca: Issuer<'static, KeyPair>,
    ca_pem: String,
    a: Node,
    b: Node,
    /// 연 tap의 ARP를 살려 두는 일. 데몬의 심장 박동이 할 일이다.
    refresh: tokio::task::JoinHandle<()>,
    /// 살려 둘 tap. 이긴 노드의 것으로 바꾼다.
    alive: Arc<Mutex<String>>,
}

impl Drop for Pair {
    fn drop(&mut self) {
        self.refresh.abort();
        for node in [&self.a, &self.b] {
            let pattern = format!("{}/run", node.root.display());
            let _ = Command::new("pkill").args(["-9", "-f", &pattern]).status();
        }
        let _ = Command::new("ip").args(["link", "del", BRIDGE]).status();
    }
}

fn authority() -> (String, Issuer<'static, KeyPair>) {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params
        .distinguished_name
        .push(DnType::CommonName, "Orbivisor cluster it CA");
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let pem = params.self_signed(&key).unwrap().pem();
    (pem, Issuer::new(params, key))
}

/// `sign_node`와 같은 모양: 이름은 노드 id 하나
fn write_cert(dir: &Path, ca_pem: &str, ca: &Issuer<'static, KeyPair>, node: Uuid, host: &str) {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec![host.to_string()]).unwrap();
    params.distinguished_name = Default::default();
    params
        .distinguished_name
        .push(DnType::CommonName, node.to_string());
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    let cert = params.signed_by(&key, ca).unwrap();
    write_migration_tls(dir, ca_pem, &cert.pem(), &key.serialize_pem()).unwrap();
}

impl Pair {
    async fn new() -> Self {
        let tmp = tempfile::Builder::new()
            .prefix("opl")
            .tempdir_in("/tmp")
            .unwrap();
        run(
            "sh",
            &[
                "-c",
                "for f in /proc/sys/net/bridge/bridge-nf-call-ip*tables; do [ ! -e $f ] || echo 0 > $f; done",
            ],
        );
        run(
            "ip",
            &[
                "link",
                "add",
                BRIDGE,
                "type",
                "bridge",
                "vlan_filtering",
                "1",
            ],
        );
        // 정해 두지 않으면 tap이 생기고 없어질 때 브리지의 MAC이 바뀌어 손님이 아는 상대의 주소가 틀려진다.
        run(
            "ip",
            &["link", "set", BRIDGE, "address", "02:00:00:00:09:02"],
        );
        run("ip", &["addr", "add", "10.9.0.2/24", "dev", BRIDGE]);
        run("ip", &["link", "set", BRIDGE, "up"]);
        let (ca_pem, ca) = authority();
        let qemu = guest_qemu(tmp.path());
        let mut nodes = Vec::new();
        for (index, name) in ["a", "b"].iter().enumerate() {
            let (id, root) = (Uuid::now_v7(), tmp.path().join(name));
            let config = node_config(&root, &qemu, index);
            write_cert(
                &migration_tls_dir(&config.state_dir),
                &ca_pem,
                &ca,
                id,
                HOST,
            );
            let hv = open(&config).await;
            let node = Node {
                id,
                root,
                config,
                hv,
                index,
                cores: 2,
            };
            let disk = std::fs::File::create(node.disk()).unwrap();
            disk.set_len(DISK_BYTES).unwrap();
            nodes.push(node);
        }
        let b = nodes.pop().unwrap();
        let a = nodes.pop().unwrap();
        Self {
            tmp,
            ca,
            ca_pem,
            a,
            b,
            refresh: tokio::spawn(async {}),
            alive: Default::default(),
        }
    }

    /// 주의 VM을 켜고 손님이 쓰기 시작할 때까지 기다린다.
    async fn boot(&mut self) -> Uuid {
        let id = Uuid::now_v7();
        self.a.hv.start(&self.a.vm(id), None).await.unwrap();
        self.a.hv.gate(&self.a.vm(id), Gate::Paired).await.unwrap();
        *self.alive.lock().unwrap() = tap_name(id, 0);
        let alive = self.alive.clone();
        self.refresh = tokio::spawn(async move {
            loop {
                let tap = alive.lock().unwrap().clone();
                let _ = Nft::default()
                    .refresh(std::slice::from_ref(&tap), ALIVE)
                    .await;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        });
        self.a.moves_on(id, 5).await;
        id
    }

    async fn secondary(&self, id: Uuid) -> FtLinks {
        let seat = self.b.seat(id);
        let ports = 61000..=61019;
        self.b
            .hv
            .start_secondary(&seat, self.a.id, HOST, ports)
            .await
            .unwrap()
    }

    /// 켜고 이중화한 뒤 보조의 손님이 나아가는 것까지 본다.
    async fn protected(&mut self) -> Uuid {
        run(
            "nft",
            &[
                "add table bridge it; add chain bridge it pre { type filter hook prerouting priority 0; }",
            ],
        );
        let id = self.boot().await;
        for index in [0, 1] {
            let tap = tap_name(id, index);
            run(
                "nft",
                &[&format!(
                    "add rule bridge it pre iifname {tap} counter comment {tap}"
                )],
            );
        }
        let links = self.secondary(id).await;
        self.a
            .hv
            .protect(id, HOST, &links, &mirror(None))
            .await
            .unwrap();
        self.b.moves_on(id, 10).await;
        id
    }

    /// 보조가 이어 가고, 이어 간 순간까지 주의 손님이 쓴 것을 돌려준다.
    async fn secondary_wins(&self, id: Uuid) {
        *self.alive.lock().unwrap() = tap_name(id, 1);
        let started = Instant::now();
        self.b.hv.take_over(&self.b.vm(id)).await.unwrap();
        println!("이어받기 {:?}", started.elapsed());
    }

    async fn kill_secondary(&self, id: Uuid) {
        let _ = self.b.hv.stop(id, StopMode::Force).await;
    }
}

/// 정리할 틈 없이 죽인다.
async fn kill(node: &Node, id: Uuid) {
    let pattern = format!("{}/run", node.root.display());
    run("pkill", &["-9", "-f", &pattern]);
    let limit = Instant::now() + Duration::from_secs(20);
    // 드라이버가 끝을 알고 치우면 실행 폴더가 없어진다.
    while node.root.join("run/vm").join(id.to_string()).exists() {
        assert!(Instant::now() < limit, "죽은 QEMU가 남음");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 이 tap에서 브리지로 나온 프레임 수
fn frames(id: Uuid, index: usize) -> u64 {
    let tap = tap_name(id, index);
    let rules = run("nft", &["list", "chain", "bridge", "it", "pre"]);
    let rule = rules.lines().find(|l| l.contains(&tap)).unwrap();
    let mut words = rule.split_whitespace().skip_while(|w| *w != "packets");
    words.nth(1).unwrap().parse().unwrap()
}

fn mirror(speed: Option<u64>) -> MirrorOptions {
    MirrorOptions {
        speed,
        timeout: Duration::from_secs(60),
        stall: Duration::from_secs(20),
        progress: None,
        cancel: None,
    }
}

/// 손님과 연결 하나로 0.1초마다 번호를 주고받는다.
struct Client {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<Result<(u64, Duration), String>>,
}

impl Client {
    fn connect() -> Self {
        let addr = "10.9.0.1:7".parse().unwrap();
        let mut tcp = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(20)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let asked = stop.clone();
        let opened = Instant::now();
        let thread = std::thread::spawn(move || {
            let (mut i, mut worst) = (0u64, Duration::ZERO);
            while !asked.load(Ordering::Relaxed) {
                i += 1;
                let sent = Instant::now();
                tcp.write_all(format!("{i}\0").as_bytes())
                    .map_err(|e| format!("write {i}: {e}"))?;
                let mut buf = [0u8; 128];
                let n = tcp.read(&mut buf).map_err(|e| format!("read {i}: {e}"))?;
                let got = String::from_utf8_lossy(&buf[..n]).into_owned();
                if got.split([' ', '\0']).next() != Some(i.to_string().as_str()) {
                    return Err(format!("want {i}, got {got:?}"));
                }
                let took = sent.elapsed();
                if took > Duration::from_millis(500) {
                    println!(
                        "늦은 답 {i}: {took:?}, 연결한 지 {:?}에 보냄",
                        sent - opened
                    );
                }
                worst = worst.max(took);
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok((i, worst))
        });
        Self { stop, thread }
    }

    /// 주고받은 수와 가장 오래 걸린 답
    fn finish(self) -> (u64, Duration) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap().expect("연결이 끊김")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn protects_a_running_vm() {
    let mut p = Pair::new().await;
    let id = p.boot().await;
    let before = p.a.parts(id).await;
    let client = Client::connect();

    let links = p.secondary(id).await;
    let started = Instant::now();
    p.a.hv
        .protect(id, HOST, &links, &mirror(None))
        .await
        .unwrap();
    println!("이중화까지 {:?}", started.elapsed());

    let (a0, b0) = (
        p.a.hv.progress(id).await.unwrap(),
        p.b.hv.progress(id).await.unwrap(),
    );
    assert!(a0.colo && b0.colo, "{a0:?} {b0:?}");
    // 보조의 손님도 스스로 나아간다.
    p.a.moves_on(id, 25).await;
    p.b.moves_on(id, 10).await;
    let b1 = p.b.hv.progress(id).await.unwrap();
    assert!(b1.colo && b1.vcpu_ns > b0.vcpu_ns, "{b0:?} {b1:?}");
    println!("주 {:?}, 보조 {:?}", p.a.count(id), p.b.count(id));

    let (n, worst) = client.finish();
    println!("연결 하나로 {n}번, 가장 오래 걸린 답 {worst:?}");
    // 견주기가 되고 있으면 답이 체크포인트(2초)를 기다리지 않는다.
    let quick = Client::connect();
    tokio::time::sleep(Duration::from_secs(6)).await;
    let (n, worst) = quick.finish();
    println!("이중화된 뒤 6초에 {n}번, 가장 오래 걸린 답 {worst:?}");
    println!("{}", p.a.monitor(id, "info migrate").await);

    // 짝으로 도는 동안은 QEMU가 다시 돌리므로 멈추지 않는다.
    let refused = p.a.hv.pause(id).await.unwrap_err().to_string();
    assert!(refused.contains("fault tolerance"), "{refused}");

    let (boot, last) = p.a.count(id);
    // 일부러 풀면 주만 그대로 이어 간다.
    p.a.hv.unprotect(id).await.unwrap();
    p.kill_secondary(id).await;
    p.a.moves_on(id, 5).await;
    // 풀기 전에 손님이 쓴 것은 두 디스크에 다 있다.
    assert_eq!(p.a.missing(&boot, last), Vec::<u64>::new());
    assert_eq!(p.b.missing(&boot, last), Vec::<u64>::new());
    assert_eq!(p.a.parts(id).await, before);
    p.a.hv.unprotect(id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_start_leaves_a_plain_vm() {
    let mut p = Pair::new().await;
    let id = p.boot().await;
    let before = p.a.parts(id).await;
    let client = Client::connect();
    // 주의 QEMU에 이것이 보이면 보조를 죽인다.
    for (step, line, seen) in [
        ("quorum", "info version", "11."),
        ("mirror", "info block-jobs", "mirror"),
        ("filter", "info network", "ft-m0"),
        ("memory", "info migrate", "active"),
        ("switch", "info migrate", "colo"),
    ] {
        let links = p.secondary(id).await;
        if step == "quorum" {
            p.kill_secondary(id).await;
        }
        let slow = (step == "mirror").then_some(4 << 20);
        let options = mirror(slow);
        let protect = p.a.hv.protect(id, HOST, &links, &options);
        let kill = async {
            let limit = Instant::now() + Duration::from_secs(60);
            while !p.a.monitor(id, line).await.contains(seen) {
                assert!(Instant::now() < limit, "{step}: {seen}가 보이지 않음");
                tokio::time::sleep(Duration::from_millis(3)).await;
            }
            p.kill_secondary(id).await;
        };
        let (started, ()) = tokio::join!(protect, kill);
        println!("{step}: {started:?}");
        // 바꾸는 순간에 죽으면 이미 짝이 되었을 수 있다. 그때는 관리자가 잃은 것을 알고 푼다.
        if step == "switch" {
            p.a.hv.unprotect(id).await.unwrap();
        } else {
            started.unwrap_err();
        }
        p.a.moves_on(id, 5).await;
        assert_eq!(p.a.parts(id).await, before, "{step}");
    }
    let (n, worst) = client.finish();
    println!("연결 하나로 {n}번, 가장 오래 걸린 답 {worst:?}");
    p.a.hv.pause(id).await.unwrap();
    let (boot, last) = p.a.count(id);
    assert_eq!(p.a.missing(&boot, last), Vec::<u64>::new());
}

/// `port`에 `tls`의 인증서로 붙어 통로가 1초 동안 열려 있는지
fn stays_open(port: u16, tls: &Path) -> bool {
    let tls = tls.display();
    let connect = format!(
        "sleep 3 | timeout 1 openssl s_client -quiet -connect {HOST}:{port} -CAfile {tls}/ca-cert.pem \
         -cert {tls}/client-cert.pem -key {tls}/client-key.pem -verify_return_error >/dev/null 2>&1"
    );
    // 열려 있으면 timeout이 끊는다(124).
    let status = Command::new("bash")
        .args(["-c", &format!("{connect}; exit ${{PIPESTATUS[1]}}")])
        .status()
        .unwrap();
    status.code() == Some(124)
}

fn reads_disk(port: u16, tls: &Path) -> bool {
    let creds = format!(
        "tls-creds-x509,id=t,dir={},endpoint=client,verify-peer=yes",
        tls.display()
    );
    let image = format!(
        "driver=nbd,server.type=inet,server.host={HOST},server.port={port},export=disk0,tls-creds=t"
    );
    let args = ["info", "--object", &creds, "--image-opts", &image];
    Command::new("qemu-img")
        .args(args)
        .output()
        .unwrap()
        .status
        .success()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_peer_certificate_is_refused() {
    let mut p = Pair::new().await;
    let id = p.boot().await;
    let links = p.secondary(id).await;
    // 같은 클러스터의 다른 노드
    let other = p.tmp.path().join("other");
    write_cert(&other, &p.ca_pem, &p.ca, Uuid::now_v7(), HOST);
    let own = migration_tls_dir(&p.a.root.join("state"));
    let streams = [links.mirror[0], links.compare[0], links.migrate];
    for port in streams {
        assert!(!stays_open(port, &other), "{links:?} {port}");
    }
    assert!(!reads_disk(links.nbd, &other));
    // 짝으로 적힌 노드는 붙는다.
    assert!(reads_disk(links.nbd, &own));
    for port in streams {
        assert!(stays_open(port, &own), "{links:?} {port}");
    }
    p.kill_secondary(id).await;

    // 주가 다른 노드의 인증서를 쓰면 이중화가 시작되지 않고 VM은 그대로 돈다.
    let links = p.secondary(id).await;
    write_cert(&own, &p.ca_pem, &p.ca, Uuid::now_v7(), HOST);
    p.a.hv
        .protect(id, HOST, &links, &mirror(None))
        .await
        .unwrap_err();
    p.a.moves_on(id, 5).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_room_for_the_overlay_refuses_before_touching_the_vm() {
    let p = Pair::new().await;
    let id = Uuid::now_v7();
    let state = p.b.root.join("state/vm");
    let dir = state.display().to_string();
    run("mount", &["-t", "tmpfs", "-o", "size=64m", "tmpfs", &dir]);
    let ports = 61000..=61019;
    let refused =
        p.b.hv
            .start_secondary(&p.b.seat(id), p.a.id, HOST, ports)
            .await;
    let running = p.b.hv.inspect(id).await.unwrap();
    let left = run("find", &[&dir, "-type", "f"]);
    run("umount", &[&dir]);
    let why = refused.unwrap_err().to_string();
    assert!(why.contains("not enough space"), "{why}");
    assert!(running.is_none());
    assert_eq!(left, "");
    let taps = run("ip", &["-br", "link"]);
    assert!(!taps.contains(&tap_name(id, 1)), "{taps}");
}

#[tokio::test(flavor = "multi_thread")]
async fn primary_killed() {
    let mut p = Pair::new().await;
    let id = p.protected().await;
    let client = Client::connect();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (boot, last) = p.a.count(id);
    kill(&p.a, id).await;
    p.secondary_wins(id).await;
    p.b.moves_on(id, 10).await;
    assert_eq!(p.b.count(id).0, boot);
    let merged = Instant::now();
    p.b.hv.merge(id).await.unwrap();
    println!("합치기 {:?}", merged.elapsed());
    p.b.moves_on(id, 10).await;
    let (n, worst) = client.finish();
    println!("연결 하나로 {n}번, 가장 오래 걸린 답 {worst:?}");
    assert!(worst < Duration::from_secs(2), "{worst:?}");
    p.b.hv.discard_overlays(id).unwrap();

    // 이긴 쪽은 이제 보통 VM이라 멈출 수 있고, 디스크 하나에 다 있다.
    p.b.hv.pause(id).await.unwrap();
    let (_, now) = p.b.count(id);
    assert!(now > last);
    assert_eq!(p.b.missing(&boot, now), Vec::<u64>::new());
    let parts = p.b.parts(id).await;
    let left: Vec<&str> = parts.lines().filter(|l| l.contains("ft-")).collect();
    // 살아 있는 연결의 순번을 고치는 필터만 남는다.
    assert!(left.iter().all(|l| l.contains("ft-rew")), "{left:#?}");
    p.b.hv.resume(id).await.unwrap();

    // 이긴 쪽을 주로 다시 이중화하고 또 죽인다.
    p.b.hv.merge(id).await.unwrap();
    let vm = p.a.vm(id);
    let ports = 61000..=61019;
    let links =
        p.a.hv
            .start_secondary(&p.a.seat(id), p.b.id, HOST, ports)
            .await
            .unwrap();
    p.b.hv
        .protect(id, HOST, &links, &mirror(None))
        .await
        .unwrap();
    p.a.moves_on(id, 10).await;
    let client = Client::connect();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let killed = Instant::now();
    kill(&p.b, id).await;
    *p.alive.lock().unwrap() = tap_name(id, 0);
    p.a.hv.take_over(&vm).await.unwrap();
    println!("두 번째 이어받기 {:?}", killed.elapsed());
    p.a.hv.merge(id).await.unwrap();
    p.a.moves_on(id, 10).await;
    let (n, worst) = client.finish();
    println!("연결 하나로 {n}번, 가장 오래 걸린 답 {worst:?}");
    assert!(worst < Duration::from_secs(2), "{worst:?}");
    p.a.hv.pause(id).await.unwrap();
    let (again, now) = p.a.count(id);
    assert_eq!(again, boot);
    assert_eq!(p.a.missing(&boot, now), Vec::<u64>::new());
}

/// 상태를 두는 디스크에 자리가 얼마 없으면 손님을 멈춘 뒤에 합치기 시작하고, 끝나면 이어 돌린다. 넉넉하면 도는 채로 합친다.
#[tokio::test(flavor = "multi_thread")]
async fn a_filling_disk_holds_the_guest_while_merging() {
    for short in [false, true] {
        let mut p = Pair::new().await;
        let state = p.b.root.join("state/vm").display().to_string();
        std::fs::create_dir_all(&state).unwrap();
        run("mount", &["-t", "tmpfs", "-o", "size=4g", "tmpfs", &state]);
        let id = p.protected().await;
        kill(&p.a, id).await;
        p.secondary_wins(id).await;
        p.b.moves_on(id, 5).await;
        if short {
            run("mount", &["-o", "remount,size=900m", &state]);
        }
        let log = p.tmp.path().join("colo.log");
        let text = |from: usize| {
            let all = std::fs::read(&log).unwrap();
            String::from_utf8_lossy(&all[from..]).into_owned()
        };
        let from = text(0).len();
        p.b.hv.merge(id).await.unwrap();
        let since = text(from);
        let job = since
            .find("job_state_transition")
            .expect("합치기 작업이 없음");
        let held = since.find("(paused)").expect("멈춘 적이 없음");
        assert_eq!(held < job, short, "{since}");
        p.b.moves_on(id, 10).await;
        p.b.hv.discard_overlays(id).unwrap();
        p.b.hv.pause(id).await.unwrap();
        let (boot, now) = p.b.count(id);
        assert_eq!(p.b.missing(&boot, now), Vec::<u64>::new());
        p.b.hv.stop(id, StopMode::Force).await.unwrap();
        run("umount", &["-l", &state]);
        let _ = Command::new("nft")
            .args(["delete", "table", "bridge", "it"])
            .status();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn secondary_killed() {
    let mut p = Pair::new().await;
    let id = p.protected().await;
    let client = Client::connect();
    tokio::time::sleep(Duration::from_secs(3)).await;
    kill(&p.b, id).await;
    p.a.hv.gate(&p.a.vm(id), Gate::Closed).await.unwrap();
    p.a.hv.take_over(&p.a.vm(id)).await.unwrap();
    p.a.moves_on(id, 10).await;
    let (n, worst) = client.finish();
    println!("연결 하나로 {n}번, 가장 오래 걸린 답 {worst:?}");
    p.a.hv.pause(id).await.unwrap();
    let (boot, now) = p.a.count(id);
    assert_eq!(p.a.missing(&boot, now), Vec::<u64>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn black_hole() {
    let mut p = Pair::new().await;
    let id = p.protected().await;
    let client = Client::connect();
    tokio::time::sleep(Duration::from_secs(3)).await;
    // 두 QEMU 사이만 끊는다. 둘 다 살아 있고 서로 끊긴 줄 모른다.
    run(
        "nft",
        &[
            "add table inet hole; add chain inet hole out { type filter hook output priority 0; }; \
                  add rule inet hole out tcp dport 61000-61019 drop; add rule inet hole out tcp sport 61000-61019 drop",
        ],
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    p.a.hv.gate(&p.a.vm(id), Gate::Closed).await.unwrap();
    let before = frames(id, 0);
    p.secondary_wins(id).await;
    p.b.hv.merge(id).await.unwrap();
    p.b.moves_on(id, 25).await;
    assert_eq!(frames(id, 0), before, "진 쪽이 밖으로 말함");
    assert!(p.a.hv.inspect(id).await.unwrap().is_some());
    let (n, worst) = client.finish();
    println!("연결 하나로 {n}번, 가장 오래 걸린 답 {worst:?}");
    p.b.hv.pause(id).await.unwrap();
    let (boot, now) = p.b.count(id);
    assert_eq!(p.b.missing(&boot, now), Vec::<u64>::new());
    // 진 쪽은 답이 없는 상대에 묶여 있어도 죽는다.
    p.a.hv.stop(id, StopMode::Force).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_while_merging() {
    for delay in [0, 2, 10, 40, 1500] {
        let mut p = Pair::new().await;
        let id = p.protected().await;
        kill(&p.a, id).await;
        p.secondary_wins(id).await;
        let hv = &p.b.hv;
        let merged = tokio::time::timeout(Duration::from_millis(delay), async {
            hv.merge(id).await.unwrap()
        });
        let merged = merged.await.is_ok();
        let (boot, last) = p.b.count(id);
        kill(&p.b, id).await;
        // 다 합치고 표시까지 지운 뒤 짝의 흔적을 치우던 중일 수도 있다.
        let taken = vm_state_dir(&p.b.root.join("state"), id).join("ft/taken");
        let unmerged = taken.exists();
        println!("{delay}ms: 돌아옴 {merged}, 남음 {unmerged}, 손님 {last}");
        assert!(unmerged || delay > 0);
        assert!(!(merged && unmerged));
        let vm = p.b.vm(id);
        if unmerged {
            let refused = hv.start(&vm, None).await.unwrap_err().to_string();
            assert!(refused.contains("ft_unmerged"), "{refused}");
            assert!(hv.discard_overlays(id).is_err());
        }
        hv.merge_offline(&vm).await.unwrap();
        hv.merge_offline(&vm).await.unwrap();
        assert_eq!(p.b.missing(&boot, last), Vec::<u64>::new());
        hv.discard_overlays(id).unwrap();
        hv.start(&vm, None).await.unwrap();
        hv.stop(id, StopMode::Force).await.unwrap();
        let _ = Command::new("nft")
            .args(["delete", "table", "bridge", "it"])
            .status();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_overlay_does_not_boot() {
    let mut p = Pair::new().await;
    let id = p.protected().await;
    kill(&p.a, id).await;
    p.secondary_wins(id).await;
    p.b.moves_on(id, 3).await;
    kill(&p.b, id).await;
    let disk = std::fs::read(p.b.disk()).unwrap();
    let ft = vm_state_dir(&p.b.root.join("state"), id).join("ft");
    let vm = p.b.vm(id);
    for name in [
        "disk0-hidden.qcow2",
        "disk0-active.qcow2",
        "disk0-top.qcow2",
    ] {
        let path = ft.join(name);
        let whole = std::fs::read(&path).unwrap();
        std::fs::write(&path, &whole[..whole.len().min(1000)]).unwrap();
        let why = p.b.hv.merge_offline(&vm).await.unwrap_err().to_string();
        assert!(why.contains("ft_unmerged") && why.contains(name), "{why}");
        std::fs::remove_file(&path).unwrap();
        p.b.hv.merge_offline(&vm).await.unwrap_err();
        p.b.hv.start(&vm, None).await.unwrap_err();
        assert!(std::fs::read(p.b.disk()).unwrap() == disk, "디스크가 바뀜");
        std::fs::write(&path, &whole).unwrap();
        // 가둔 QEMU가 고친 머리말: 데이터를 이 노드의 다른 파일에 쓰게 하거나, 아래 이미지로 읽게 한다.
        let bait = p.b.root.join("bait");
        std::fs::write(&bait, vec![7; 1 << 20]).unwrap();
        let hostile = format!("data_file={},size={DISK_BYTES}", bait.display());
        run(
            "qemu-img",
            &[
                "create",
                "-q",
                "-f",
                "qcow2",
                "-o",
                &hostile,
                path.to_str().unwrap(),
            ],
        );
        std::fs::write(&bait, vec![7; 1 << 20]).unwrap();
        let why = p.b.hv.merge_offline(&vm).await.unwrap_err().to_string();
        assert!(
            why.contains("ft_unmerged") && why.contains("external"),
            "{why}"
        );
        assert!(std::fs::read(&bait).unwrap() == vec![7; 1 << 20]);
        assert!(std::fs::read(p.b.disk()).unwrap() == disk, "디스크가 바뀜");
        std::fs::write(&path, whole).unwrap();
        // 없는 파일을 가리키므로, 열려고 하면 합치기가 실패한다.
        let backing = [
            "rebase", "-q", "-u", "-f", "qcow2", "-F", "raw", "-b", "/none",
        ];
        run(
            "qemu-img",
            &[&backing[..], &[path.to_str().unwrap()]].concat(),
        );
    }
    p.b.hv.merge_offline(&vm).await.unwrap();
    // 폴더를 잃은 것은 합친 것이 아니다.
    std::fs::remove_dir_all(&ft).unwrap();
    let why = p.b.hv.merge_offline(&vm).await.unwrap_err().to_string();
    assert!(why.contains("ft_unmerged") && why.contains("gone"), "{why}");
}

/// 두 데몬이 차례로 다시 떠도 두 손님은 그대로 짝으로 돌고, 다시 뜬 쪽이 자리를 알아 그대로 이어 갈 수 있다.
#[tokio::test(flavor = "multi_thread")]
async fn restarting_either_daemon_keeps_both_guests() {
    let mut p = Pair::new().await;
    let id = p.protected().await;
    let client = Client::connect();
    let pid = async |n: &Node| n.hv.inspect(id).await.unwrap().unwrap().pid;
    let before = (pid(&p.a).await, pid(&p.b).await);
    let quiet = frames(id, 1);

    p.a.restart().await;
    // reconciler가 다시 붙을 때 하는 일이다.
    p.a.hv.start(&p.a.vm(id), None).await.unwrap();
    p.b.restart().await;
    assert_eq!(p.b.hv.seats(), [p.b.seat(id)]);
    assert!(p.a.hv.seats().is_empty());

    assert_eq!((pid(&p.a).await, pid(&p.b).await), before);
    p.a.moves_on(id, 15).await;
    p.b.moves_on(id, 15).await;
    for node in [&p.a, &p.b] {
        let now = node.hv.progress(id).await.unwrap();
        assert!(now.colo && !now.left, "{now:?}");
    }
    // 체크포인트 도중에 물어도 멈춘 VM으로 보이지 않는다.
    for _ in 0..200 {
        let now = p.a.hv.inspect(id).await.unwrap().unwrap().status;
        assert_eq!(now, RuntimeStatus::Running);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(frames(id, 1), quiet, "다시 뜬 보조가 말함");

    kill(&p.a, id).await;
    p.secondary_wins(id).await;
    p.b.hv.merge(id).await.unwrap();
    p.b.moves_on(id, 10).await;
    let (n, worst) = client.finish();
    println!("연결 하나로 {n}번, 가장 오래 걸린 답 {worst:?}");
    p.b.hv.discard_overlays(id).unwrap();
    assert!(p.b.hv.seats().is_empty());
    p.b.hv.pause(id).await.unwrap();
    let (boot, now) = p.b.count(id);
    assert_eq!(p.b.missing(&boot, now), Vec::<u64>::new());
}

/// 두 노드 실물(`tools/ft-real.py`)의 인증서를 `FT_REAL_DIR/{0,1}`에 만든다.
#[test]
#[ignore = "tools/ft-real.py"]
fn real_certs() {
    let dir = PathBuf::from(std::env::var("FT_REAL_DIR").unwrap());
    let (ca_pem, ca) = authority();
    for index in [0, 1] {
        let to = dir.join(index.to_string());
        write_cert(&to, &ca_pem, &ca, real_node(index), &real_host(index));
    }
}

fn real_node(index: usize) -> Uuid {
    Uuid::from_u128(1 + index as u128)
}

fn real_host(index: usize) -> String {
    format!("10.9.1.{}", index + 1)
}

/// 두 노드 실물의 한쪽. 표준 입력의 한 줄이 일 하나이고, 답은 `= `로 시작하는 한 줄이다. 언제 무엇을 할지는 스크립트가 정한다.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "tools/ft-real.py"]
async fn real_agent() {
    let root = PathBuf::from(std::env::var("FT_REAL_DIR").unwrap());
    let index: usize = std::env::var("FT_REAL_NODE").unwrap().parse().unwrap();
    let cores = std::env::var("FT_REAL_CORES").unwrap().parse().unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let config = node_config(&root, &guest_qemu(&root), index);
    let tls = migration_tls_dir(&config.state_dir);
    std::fs::create_dir_all(tls.parent().unwrap()).unwrap();
    let certs = std::env::var("FT_REAL_CERTS").unwrap();
    run("cp", &["-r", &certs, tls.to_str().unwrap()]);
    let node = Node {
        id: real_node(index),
        hv: open(&config).await,
        root,
        config,
        index,
        cores,
    };
    let id: Uuid = std::env::var("FT_REAL_VM").unwrap().parse().unwrap();
    let vm = node.vm(id);
    let tap = tap_name(id, index);
    std::fs::File::create(node.disk())
        .unwrap()
        .set_len(DISK_BYTES)
        .unwrap();
    let peer = 1 - index;
    let alive = Arc::new(AtomicBool::new(false));
    let refresh = (alive.clone(), tap.clone());
    tokio::spawn(async move {
        loop {
            if refresh.0.load(Ordering::Relaxed) {
                let _ = Nft::default()
                    .refresh(std::slice::from_ref(&refresh.1), ALIVE)
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });
    run(
        "nft",
        &[&format!(
            "add table bridge it; add chain bridge it pre {{ type filter hook prerouting priority 0; }}; \
             add rule bridge it pre iifname {tap} counter comment {tap}"
        )],
    );
    println!("= ready");
    let mut client = None;
    for line in std::io::stdin().lines() {
        let line = line.unwrap();
        let words: Vec<&str> = line.split(' ').collect();
        let at = Instant::now();
        let said: Result<String, DriverError> = match words[..] {
            ["boot"] => {
                alive.store(true, Ordering::Relaxed);
                node.hv.start(&vm, None).await.unwrap();
                let paired = node.hv.gate(&vm, Gate::Paired).await;
                paired.map(|()| String::new())
            }
            ["secondary"] => {
                let ports = 61000..=61019;
                let seat = node.seat(id);
                let started = node
                    .hv
                    .start_secondary(&seat, real_node(peer), &real_host(index), ports)
                    .await;
                started.map(|l| format!("{} {} {} {}", l.migrate, l.nbd, l.mirror[0], l.compare[0]))
            }
            ["protect", ref ports @ ..] => {
                let p: Vec<u16> = ports.iter().map(|p| p.parse().unwrap()).collect();
                let links = FtLinks {
                    migrate: p[0],
                    nbd: p[1],
                    mirror: vec![p[2]],
                    compare: vec![p[3]],
                };
                let (host, opts) = (real_host(peer), mirror(None));
                let done = node.hv.protect(id, &host, &links, &opts).await;
                done.map(|()| String::new())
            }
            ["close"] => {
                alive.store(false, Ordering::Relaxed);
                node.hv
                    .gate(&vm, Gate::Closed)
                    .await
                    .map(|()| String::new())
            }
            ["take_over"] => {
                alive.store(true, Ordering::Relaxed);
                node.hv.take_over(&vm).await.map(|()| String::new())
            }
            ["merge"] => node.hv.merge(id).await.map(|()| String::new()),
            ["left"] => node.hv.has_left(id).map(|l| l.to_string()),
            ["progress"] => node
                .hv
                .progress(id)
                .await
                .map(|p| format!("{} {} {}", p.colo, p.left, p.vcpu_ns)),
            ["status"] => node.hv.inspect(id).await.map(|s| format!("{s:?}")),
            ["count"] => {
                let (boot, n) = node.count(id);
                Ok(format!("{boot} {n}"))
            }
            ["frames"] => Ok(frames(id, index).to_string()),
            // 두 QEMU 사이의 망만 끊는다. 손님의 망은 그대로다.
            ["link", state] => {
                run("ip", &["link", "set", "ftl0", state]);
                Ok(String::new())
            }
            ["monitor", ..] => {
                let text = node.monitor(id, &line["monitor ".len()..]).await;
                Ok(text.replace(['\r', '\n'], " | "))
            }
            ["pause"] => node.hv.pause(id).await.map(|()| String::new()),
            ["missing", boot, n] => {
                let missing = node.missing(boot, n.parse().unwrap());
                Ok(format!(
                    "{} {:?}",
                    missing.len(),
                    missing.iter().take(5).collect::<Vec<_>>()
                ))
            }
            ["kill"] => {
                kill(&node, id).await;
                Ok(String::new())
            }
            ["stop"] => {
                alive.store(false, Ordering::Relaxed);
                node.hv
                    .stop(id, StopMode::Kill)
                    .await
                    .map(|()| String::new())
            }
            ["client"] => {
                client = Some(Client::connect());
                Ok(String::new())
            }
            ["finish"] => {
                let (n, worst) = client.take().unwrap().finish();
                Ok(format!("{n} {}", worst.as_millis()))
            }
            ["reboot"] => {
                // 손님이 안에서 다시 켠다. 답은 없다.
                let addr = "10.9.0.1:7".parse().unwrap();
                let mut tcp =
                    std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
                tcp.write_all(b"reboot\0").unwrap();
                std::thread::sleep(Duration::from_millis(500));
                Ok(String::new())
            }
            _ => panic!("모르는 일 {line:?}"),
        };
        match said {
            Ok(text) => println!("= {} {text}", at.elapsed().as_millis()),
            Err(e) => println!("! {e}"),
        }
    }
    let _ = node.hv.stop(id, StopMode::Kill).await;
}
