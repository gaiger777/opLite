//! 진짜 QEMU 둘을 이중화하는 시험(계획 177). `cargo test -p orbivisor-driver --features ft-it --test qemu_ft`
//! 두 하이퍼바이저가 한 호스트의 두 노드를 흉내 낸다. 디스크, tap, 실행 폴더는 저마다 따로다.
//! 손님은 0.2초마다 `디스크에 쓰고 CNT n`을 콘솔에 적으며, 7번 포트로 받은 것을 돌려준다.
#![cfg(all(feature = "ft-it", target_os = "linux"))]

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use orbivisor_driver::ft_gate::FtGate;
use orbivisor_driver::qemu::ft::FtLinks;
use orbivisor_driver::{
    DriverError, HostNet, Hypervisor, IpRoute, MirrorOptions, Nft, Overlay, OverlayChanges,
    QemuConfig, QemuHypervisor, StopMode, Tap, migration_tls_dir, vm_state_dir,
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
    hv: QemuHypervisor,
    index: usize,
}

impl Node {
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
        free_page_reporting: false,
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
    }
}

/// 커널을 바로 켜는 인자를 붙이는 FT용 QEMU. 판을 묻는 실행은 그대로 넘긴다.
fn guest_qemu(dir: &Path) -> PathBuf {
    let guest = std::env::var("ORBIVISOR_TEST_FT_GUEST").expect("ORBIVISOR_TEST_FT_GUEST");
    let path = dir.join("qemu-ft");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*-qmp*) exec {QEMU} \"$@\" -kernel {guest}/Image -initrd {guest}/i2.gz \
         -append 'console=ttyAMA0 quiet rdinit=/init role=server';;\nesac\nexec {QEMU} \"$@\"\n"
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

struct Pair {
    tmp: tempfile::TempDir,
    ca: Issuer<'static, KeyPair>,
    ca_pem: String,
    a: Node,
    b: Node,
    /// 연 tap의 ARP를 살려 두는 일. 데몬의 심장 박동이 할 일이다.
    refresh: tokio::task::JoinHandle<()>,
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
fn write_cert(dir: &Path, ca_pem: &str, ca: &Issuer<'static, KeyPair>, node: Uuid) {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec![HOST.to_string()]).unwrap();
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
        run("ip", &["addr", "add", "10.9.0.2/24", "dev", BRIDGE]);
        run("ip", &["link", "set", BRIDGE, "up"]);
        let (ca_pem, ca) = authority();
        let qemu = guest_qemu(tmp.path());
        let mut nodes = Vec::new();
        for (index, name) in ["a", "b"].iter().enumerate() {
            let (id, root) = (Uuid::now_v7(), tmp.path().join(name));
            let mut host = HostProfile::debian(Arch::native(), Accel::Tcg);
            host.ft_qemu = Some(qemu.clone());
            host.qemu_binary = qemu.clone();
            let config = QemuConfig {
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
            };
            write_cert(&migration_tls_dir(&config.state_dir), &ca_pem, &ca, id);
            let hv = QemuHypervisor::new(config)
                .await
                .unwrap()
                .with_emulated_ft(true)
                .with_ft_gate(Arc::new(Nft::default()));
            let node = Node {
                id,
                root,
                hv,
                index,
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
        }
    }

    /// 주의 VM을 켜고 손님이 쓰기 시작할 때까지 기다린다.
    async fn boot(&mut self) -> Uuid {
        let id = Uuid::now_v7();
        self.a.hv.start(&self.a.vm(id), None).await.unwrap();
        let tap = tap_name(id, 0);
        self.refresh = tokio::spawn(async move {
            loop {
                let _ = Nft::default().refresh(std::slice::from_ref(&tap)).await;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        });
        self.a.moves_on(id, 5).await;
        id
    }

    async fn secondary(&self, id: Uuid) -> FtLinks {
        let vm = self.b.vm(id);
        let ports = 61000..=61019;
        self.b
            .hv
            .start_secondary(&vm, self.a.id, HOST, ports)
            .await
            .unwrap()
    }

    async fn kill_secondary(&self, id: Uuid) {
        let _ = self.b.hv.stop(id, StopMode::Force).await;
    }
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
                worst = worst.max(sent.elapsed());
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
    write_cert(&other, &p.ca_pem, &p.ca, Uuid::now_v7());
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
    write_cert(&own, &p.ca_pem, &p.ca, Uuid::now_v7());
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
            .start_secondary(&p.b.vm(id), p.a.id, HOST, ports)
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
