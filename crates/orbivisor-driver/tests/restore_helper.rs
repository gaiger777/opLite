//! 실제 도우미 이미지로 파일 복원 도우미 VM을 띄우는 시험(계획 69 설계 §14, 스테이지 4 탐침).
//! `ORBIVISOR_RESTORE_IMAGE_DIR=<이미지 디렉터리> ORBIVISOR_RESTORE_FIXTURES=<고정물> cargo test -p orbivisor-driver --features restore-it
//! --test restore_helper -- --nocapture --test-threads 1` (탐침 값은 "PROBE" 줄). 이미지는 `packaging/restore-image/build.sh`,
//! 고정물은 `crates/orbivisor-restore/tests/fixtures/make-disks.sh`(LVM은 root). 고르는 것: `ORBIVISOR_RESTORE_QEMU`·
//! `ORBIVISOR_RESTORE_QEMU_IMG`(바이너리), `ORBIVISOR_RESTORE_ACCEL=tcg`(가속 강제), `ORBIVISOR_RESTORE_BIG_MIB`(흘리기 크기, 기본 256 —
//! 이미지는 고정물 디렉터리에 `big-<MiB>.img`로 남겨 다시 쓴다. mke2fs가 없는 macOS는 Linux에서 만든 것을 옮겨 쓴다).
//! 권한 내림(`-run-with user=nobody`)·sandbox는 Linux에서 root로 돌릴 때만 본다(`ORBIVISOR_RESTORE_SCOPE=1`이면 systemd scope도).
//! - 고정물: 탐지 결과, 파일마다 SHA-256(NBD 원본 ext4·qcow2 원본 나머지), 더러운 ext4 저널이 덮개 위에서 재생됨, 같은 UUID
//!   XFS 둘(`nouuid`), MBR 논리·GPT, LUKS는 "not supported", LVM 선형·씬, 있으면 XFS 더러운 로그(`xfs-dirty.img`)
//! - 에이전트 넣기(계획 96-8): 고정물 디렉터리의 `linux-*.qcow2`(실제 배포판 이미지 — make-disks.sh는 만들지 않는다)에
//!   `ORBIVISOR_RESTORE_TOOLS_ISO`의 에이전트를 `qemu-nbd` 쓰기로 넣고 읽기 전용 도우미로 다시 읽음
//! - 흘리기 MB/s, 덮개 한도, QEMU `kill -9`, opld가 다시 뜬 것처럼 남은 것 치우기
#![cfg(feature = "restore-it")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use orbivisor_driver::file_restore::{
    CheckedImage, HelperConfig, HelperLaunch, HelperPaths, HelperSource, RestoreHelper, StreamItem,
    check_image, stop_helper,
};
use orbivisor_driver::{Hypervisor, QemuConfig, QemuHypervisor};
use orbivisor_qemu::{Accel, HostProfile, LiveRestoreSource};
use orbivisor_restore::agent::fs::path_of;
use orbivisor_restore::proto::{Reply, Volume};
use orbivisor_store::nbd::NbdServer;
use orbivisor_store::nbd::export::MemoryExport;
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).map(PathBuf::from)
}

fn short_tempdir() -> tempfile::TempDir {
    // macOS 유닉스 소켓 경로 한도
    tempfile::Builder::new()
        .prefix("p69")
        .tempdir_in("/tmp")
        .unwrap()
}

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    hv: QemuHypervisor,
    config: QemuConfig,
    image: CheckedImage,
    fixtures: PathBuf,
    qemu_img: PathBuf,
}

fn host() -> HostProfile {
    let share = orbivisor_types::legacy::env("QEMU_SHARE")
        .unwrap_or_else(|| "/opt/homebrew/share/qemu".into());
    let mut host = HostProfile::native(Path::new(&share));
    if let Some(q) = env_path("ORBIVISOR_RESTORE_QEMU") {
        host.qemu_binary = q;
    }
    if std::env::var("ORBIVISOR_RESTORE_ACCEL").as_deref() == Ok("tcg") {
        host.accel = Accel::Tcg;
    }
    host
}

async fn env() -> Option<Env> {
    let (Some(images), Some(fixtures)) = (
        env_path("ORBIVISOR_RESTORE_IMAGE_DIR"),
        env_path("ORBIVISOR_RESTORE_FIXTURES"),
    ) else {
        eprintln!("skipping: set ORBIVISOR_RESTORE_IMAGE_DIR and ORBIVISOR_RESTORE_FIXTURES");
        return None;
    };
    let host = host();
    let image = check_image(&images, host.arch, orbivisor_types::version::BUILD).unwrap();
    let dir = short_tempdir();
    let root = dir.path().to_path_buf();
    let config = QemuConfig {
        host,
        run_dir: root.join("run"),
        state_dir: root.join("state"),
        net: None,
        // `ORBIVISOR_RESTORE_SCOPE=1`(Linux root·systemd): `orbivisor-fr-<id>.scope`로 감싼다
        systemd_scope: std::env::var_os("ORBIVISOR_RESTORE_SCOPE").is_some(),
        sandbox: false,
        user: Default::default(),
        mcs: Default::default(),
        core_sched: false,
        swtpm: Default::default(),
        confidential: Default::default(),
    };
    let hv = QemuHypervisor::new(config.clone()).await.unwrap();
    let qemu_img = env_path("ORBIVISOR_RESTORE_QEMU_IMG").unwrap_or_else(|| "qemu-img".into());
    Some(Env {
        _dir: dir,
        root,
        hv,
        config,
        image,
        fixtures,
        qemu_img,
    })
}

impl Env {
    fn helper_config(&self) -> HelperConfig {
        HelperConfig {
            qemu_img: self.qemu_img.clone(),
            ..HelperConfig::default()
        }
    }

    /// 고정물 날 이미지를 qcow2 백업처럼(옛 풀 백업 원본) 바꾼다
    fn qcow2(&self, name: &str) -> Option<HelperSource> {
        let raw = self.fixtures.join(name);
        if !raw.exists() {
            eprintln!("no fixture {name}");
            return None;
        }
        let out = self.root.join(format!("{name}.qcow2"));
        if !out.exists() {
            let st = std::process::Command::new(&self.qemu_img)
                .args(["convert", "-q", "-f", "raw", "-O", "qcow2"])
                .arg(&raw)
                .arg(&out)
                .status()
                .unwrap();
            assert!(st.success());
        }
        Some(HelperSource {
            source: LiveRestoreSource::Qcow2 { chain: vec![out] },
            size: std::fs::metadata(&raw).unwrap().len(),
            key: None,
        })
    }

    async fn start(&self, id: Uuid, disks: Vec<HelperSource>, cfg: &HelperConfig) -> RestoreHelper {
        let launch = HelperLaunch {
            id,
            image: self.image.clone(),
            disks,
            writable: false,
        };
        let started = Instant::now();
        let helper = Box::pin(self.hv.start_restore_helper(cfg, &launch))
            .await
            .unwrap();
        println!(
            "PROBE boot: accel={} disks={} start→hello {:.2}s (returned after {:.2}s), kernel {}",
            self.config.host.accel.as_str(),
            launch.disks.len(),
            helper.boot_time.as_secs_f64(),
            started.elapsed().as_secs_f64(),
            helper.hello.kernel
        );
        helper
    }
}

/// opld NBD 서버처럼 날 이미지 하나를 `disk0`으로 내보낸다(저장소 백업 길)
async fn serve_nbd(socket: &Path, raw: &Path) -> tokio::sync::oneshot::Sender<()> {
    let mut server = NbdServer::new();
    server.add(
        "disk0",
        Arc::new(MemoryExport::new(
            std::fs::read(raw).unwrap(),
            BTreeMap::new(),
        )),
    );
    let _ = std::fs::remove_file(socket);
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(Arc::new(server).serve(listener, async {
        let _ = rx.await;
    }));
    tx
}

async fn read_file(h: &RestoreHelper, volume: &str, path: &str) -> Vec<u8> {
    let (size, mut s) = h
        .client
        .read(volume, path_of(path))
        .await
        .unwrap_or_else(|e| panic!("read {volume}:{path}: {e}"));
    let mut out = Vec::with_capacity(size as usize);
    while let Some(item) = s.next().await.unwrap() {
        match item {
            StreamItem::Data(d) => out.extend(d),
            StreamItem::Reply(r) => panic!("{r:?}"),
        }
    }
    assert_eq!(out.len() as u64, size);
    out
}

fn sha(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

/// `expected.sha256`(`<해시>  <상대 경로>`)
fn expected(fixtures: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(fixtures.join("expected.sha256"))
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(h, p)| (h.to_string(), p.to_string()))
        .collect()
}

async fn check_tree(h: &RestoreHelper, volume: &str, files: &[(String, String)], skip: &[&str]) {
    let note = h.client.mount(volume).await.unwrap();
    for (hash, path) in files {
        if skip.iter().any(|s| path.contains(s)) {
            continue;
        }
        let data = read_file(h, volume, path).await;
        assert_eq!(&sha(&data), hash, "{volume}:{path} (mount note {note:?})");
    }
}

fn find<'a>(vols: &'a [Volume], id: &str) -> &'a Volume {
    vols.iter()
        .find(|v| v.id == id)
        .unwrap_or_else(|| panic!("no volume {id}: {vols:#?}"))
}

#[cfg(target_os = "linux")]
fn proc_status(pid: u32, key: &str) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix(key).map(|v| v.trim().to_string()))
}

/// 고정물 디스크를 모두 붙여 탐지·마운트·읽기를 견준다. root면 권한 내림·sandbox도 본다.
#[tokio::test(flavor = "multi_thread")]
async fn fixtures_are_browsed_through_the_helper() {
    let Some(env) = env().await else { return };
    let files = expected(&env.fixtures);
    let id = Uuid::now_v7();
    let paths = HelperPaths::new(&env.config.run_dir, &env.config.state_dir, id);
    paths.prepare().unwrap();
    // disk0: NBD(저장소 백업 길), 나머지: qcow2
    let stop_nbd = serve_nbd(&paths.nbd_socket(), &env.fixtures.join("ext4.img")).await;
    let mut disks = vec![HelperSource {
        source: LiveRestoreSource::Nbd {
            socket: paths.nbd_socket(),
            export: "disk0".into(),
        },
        size: std::fs::metadata(env.fixtures.join("ext4.img"))
            .unwrap()
            .len(),
        key: None,
    }];
    let mut names = vec!["ext4.img(nbd)".to_string()];
    for name in [
        "ext4-dirty.img",
        "xfs.img",
        "xfs.img",
        "mbr.img",
        "gpt.img",
        "luks.img",
        "lvm.img",
        "xfs-dirty.img",
        "vfat.img",
        "exfat.img",
        "btrfs.img",
        "ntfs.img",
    ] {
        if let Some(d) = env.qcow2(name) {
            disks.push(d);
            names.push(name.to_string());
        }
    }
    let disk_of = |name: &str| names.iter().position(|n| n == name);
    let cfg = env.helper_config();
    let h = env.start(id, disks, &cfg).await;
    let t = Instant::now();
    let vols = h.client.probe().await.unwrap();
    println!(
        "PROBE probe: {:.2}s, {} volumes",
        t.elapsed().as_secs_f64(),
        vols.len()
    );
    for v in &vols {
        println!(
            "PROBE volume {:<22} disk{:<2} {:?} fs={:?} label={:?} mountable={} note={:?} ({})",
            v.id,
            v.disk,
            v.kind,
            v.fs,
            v.label,
            v.mountable,
            v.note,
            names.get(v.disk as usize).map_or("?", String::as_str)
        );
    }

    if env.config.systemd_scope {
        let out = std::process::Command::new("systemctl")
            .args([
                "show",
                "-p",
                "MemoryMax,TasksMax,CPUQuotaPerSecUSec,ActiveState",
            ])
            .arg(format!("orbivisor-fr-{id}.scope"))
            .output()
            .unwrap();
        let show = String::from_utf8_lossy(&out.stdout).replace('\n', " ");
        println!("PROBE scope: {show}");
        assert!(show.contains("ActiveState=active"), "{show}");
    }
    #[cfg(target_os = "linux")]
    if rustix::process::geteuid().is_root() {
        let pid = h.pid.unwrap();
        let uid = proc_status(pid, "Uid:").unwrap();
        println!(
            "PROBE privileges: Uid {uid}, Seccomp {:?}",
            proc_status(pid, "Seccomp:")
        );
        assert!(
            !uid.starts_with("0\t") && !uid.starts_with("0 "),
            "QEMU still runs as root: {uid}"
        );
    }

    // ext4 over NBD: 나무 전체
    let t = Instant::now();
    check_tree(&h, "disk0", &files, &[]).await;
    println!(
        "PROBE ext4(nbd) tree read: {:.2}s",
        t.elapsed().as_secs_f64()
    );
    let (root, _) = h.client.list("disk0", vec![], None, 1000).await.unwrap();
    let root: Vec<String> = root.iter().map(|e| e.name.lossy()).collect();
    for want in [
        "hello.txt",
        "dir",
        "link",
        "한글-이름.txt",
        "big.bin",
        "empty",
    ] {
        assert!(root.iter().any(|n| n == want), "{want} in {root:?}");
    }
    let link = h.client.stat("disk0", path_of("link")).await.unwrap();
    assert_eq!(link.link_target.unwrap().as_bytes(), b"hello.txt");
    let mut walk = h
        .client
        .walk("disk0", vec![path_of("dir")], false)
        .await
        .unwrap();
    let mut items = Vec::new();
    while let Some(i) = walk.next().await.unwrap() {
        if let StreamItem::Reply(Reply::Item(i)) = i {
            items.push(orbivisor_restore::proto::display_path(&i.path));
        }
    }
    assert_eq!(items, ["/dir", "/dir/nested", "/dir/nested/deep.txt"]);

    // 더러운 저널: 덮개 위에서 재생된다
    if let Some(i) = disk_of("ext4-dirty.img") {
        let vol = format!("disk{i}");
        let note = h.client.mount(&vol).await.unwrap();
        let hello = read_file(&h, &vol, "hello.txt").await;
        println!(
            "PROBE ext4-dirty: note={note:?} hello starts {:?}",
            String::from_utf8_lossy(&hello[..hello.len().min(17)])
        );
        assert!(
            hello.starts_with(b"journal replayed"),
            "journal not replayed (note {note:?})"
        );
        assert_eq!(note, None);
    }
    // 같은 UUID XFS 둘(nouuid)
    let xfs: Vec<usize> = names
        .iter()
        .enumerate()
        .filter(|(_, n)| *n == "xfs.img")
        .map(|(i, _)| i)
        .collect();
    for i in &xfs {
        check_tree(&h, &format!("disk{i}"), &files, &[]).await;
    }
    if xfs.len() == 2 {
        println!("PROBE xfs: two filesystems with the same UUID both mounted (nouuid)");
    }
    if let Some(i) = disk_of("xfs-dirty.img") {
        let vol = format!("disk{i}");
        let note = h.client.mount(&vol).await.unwrap();
        let replayed = read_file(&h, &vol, "replay.txt").await;
        println!(
            "PROBE xfs-dirty: note={note:?} replay.txt={:?}",
            String::from_utf8_lossy(&replayed)
        );
        assert_eq!(replayed, b"replayed\n");
    }
    if let Some(i) = disk_of("mbr.img") {
        check_tree(&h, &format!("disk{i}p1"), &files, &[]).await;
        assert_eq!(
            find(&vols, &format!("disk{i}p5")).fs.as_deref(),
            Some("vfat")
        );
        let hello = read_file(&h, &format!("disk{i}p5"), "hello.txt").await;
        assert_eq!(hello, b"hello from orbivisor\n");
    }
    if let Some(i) = disk_of("gpt.img") {
        check_tree(&h, &format!("disk{i}p1"), &files, &[]).await;
        let esp = find(&vols, &format!("disk{i}p2"));
        assert_eq!(esp.fs.as_deref(), Some("vfat"));
    }
    if let Some(i) = disk_of("luks.img") {
        let v = find(&vols, &format!("disk{i}"));
        assert!(!v.mountable);
        assert!(v.note.as_deref().unwrap_or("").contains("LUKS"), "{v:?}");
    }
    if disk_of("lvm.img").is_some() {
        check_tree(&h, "lvm/oplfixvg/lin", &files, &[]).await;
        check_tree(&h, "lvm/oplfixvg/thin", &files, &[]).await;
        println!("PROBE lvm: linear and thin LVs read");
    }
    if let Some(i) = disk_of("vfat.img") {
        let hello = read_file(&h, &format!("disk{i}"), "hello.txt").await;
        assert_eq!(hello, b"hello from orbivisor\n");
    }
    if let Some(i) = disk_of("btrfs.img") {
        check_tree(&h, &format!("disk{i}"), &files, &[]).await;
    }
    let overlay: u64 = (0..names.len())
        .filter_map(|i| std::fs::metadata(paths.overlay(i)).ok())
        .map(|m| m.len())
        .sum();
    println!("PROBE overlays after browsing: {} KiB", overlay >> 10);

    let pid = h.pid.unwrap();
    let t = Instant::now();
    stop_helper(h).await;
    println!("PROBE stop: {:.2}s", t.elapsed().as_secs_f64());
    let _ = stop_nbd.send(());
    assert!(!paths.run.exists() && !paths.state.exists());
    if env.config.systemd_scope {
        let out = std::process::Command::new("systemctl")
            .args(["is-active", &format!("orbivisor-fr-{id}.scope")])
            .output()
            .unwrap();
        assert!(!out.status.success(), "the scope is still there");
    }
    assert!(
        rustix::process::test_kill_process(rustix::process::Pid::from_raw(pid as i32).unwrap())
            .is_err()
    );
}

/// 큰 파일 하나를 흘려 받는 속도(§4 탐침)
#[tokio::test(flavor = "multi_thread")]
async fn streaming_throughput() {
    let Some(env) = env().await else { return };
    let mib: u64 = std::env::var("ORBIVISOR_RESTORE_BIG_MIB")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(256);
    // 자리마다 다른 내용(압축·0 건너뛰기에 속지 않게)
    let mut data = vec![0u8; (mib << 20) as usize];
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    for chunk in data.chunks_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        chunk.copy_from_slice(&x.to_le_bytes()[..chunk.len()]);
    }
    let want = sha(&data);
    // 만든 이미지는 고정물 디렉터리에 둔다(mke2fs가 없는 macOS는 Linux에서 만든 것을 옮겨 쓴다).
    let img = env.fixtures.join(format!("big-{mib}.img"));
    if !img.exists() {
        let mke2fs = [
            "mke2fs",
            "/opt/homebrew/opt/e2fsprogs/sbin/mke2fs",
            "/usr/sbin/mke2fs",
        ]
        .into_iter()
        .find(|p| std::process::Command::new(p).arg("-V").output().is_ok());
        let Some(mke2fs) = mke2fs else {
            eprintln!("skipping: no mke2fs and no {}", img.display());
            return;
        };
        let tree = env.root.join("big-tree");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("big.bin"), &data).unwrap();
        let st = std::process::Command::new(mke2fs)
            .args(["-q", "-F", "-t", "ext4", "-d"])
            .arg(&tree)
            .arg(&img)
            .arg(format!("{}M", mib + mib / 8 + 32))
            .status()
            .unwrap();
        assert!(st.success());
        std::fs::remove_dir_all(&tree).unwrap();
    }
    drop(data);
    let out = env.root.join("big.qcow2");
    let st = std::process::Command::new(&env.qemu_img)
        .args(["convert", "-q", "-f", "raw", "-O", "qcow2"])
        .arg(&img)
        .arg(&out)
        .status()
        .unwrap();
    assert!(st.success());
    let size = std::fs::metadata(&img).unwrap().len();
    let h = env
        .start(
            Uuid::now_v7(),
            vec![HelperSource {
                source: LiveRestoreSource::Qcow2 { chain: vec![out] },
                size,
                key: None,
            }],
            &env.helper_config(),
        )
        .await;
    h.client.probe().await.unwrap();
    h.client.mount("disk0").await.unwrap();
    let t = Instant::now();
    let (n, mut s) = h.client.read("disk0", path_of("big.bin")).await.unwrap();
    // 받는 동안은 해시하지 않는다(디버그 빌드의 SHA-256이 재는 값을 끌어내리지 않게).
    let mut chunks = Vec::new();
    let mut got = 0u64;
    while let Some(StreamItem::Data(d)) = s.next().await.unwrap() {
        got += d.len() as u64;
        chunks.push(d);
    }
    let secs = t.elapsed().as_secs_f64();
    assert_eq!(got, n);
    let mut hasher = Sha256::new();
    for c in &chunks {
        hasher.update(c);
    }
    assert_eq!(hex::encode(hasher.finalize()), want);
    println!(
        "PROBE stream: {mib} MiB in {secs:.2}s = {:.0} MB/s (accel {})",
        (n as f64 / 1e6) / secs,
        env.config.host.accel.as_str()
    );
    stop_helper(h).await;
}

/// 덮개 한도를 넘으면 지킴이가 세션을 닫고, QEMU가 `kill -9`로 죽으면 세션이 끝나 치워진다.
#[tokio::test(flavor = "multi_thread")]
async fn guard_and_kill_end_the_session() {
    let Some(env) = env().await else { return };
    // 깨끗한 ext4(부팅 중 저널 재생 없음)로 띄운다. 빈 덮개(머리 몇백 KiB)도 부팅 지킴이(2초마다)가 재므로 한도는 부팅이
    // 닿지 못할 8 MiB로 두고, 띄운 뒤 덮개 파일을 한도 너머로 늘려(qcow2는 끝 뒤를 읽지 않음) 지킴이가 닫는지 본다.
    let Some(disk) = env.qcow2("ext4.img") else {
        return;
    };
    let limited = HelperConfig {
        overlay_max: 8 << 20,
        ..env.helper_config()
    };
    let id = Uuid::now_v7();
    let h = env.start(id, vec![disk.clone()], &limited).await;
    let paths = HelperPaths::new(&env.config.run_dir, &env.config.state_dir, id);
    let ov = std::fs::OpenOptions::new()
        .write(true)
        .open(paths.overlay(0))
        .unwrap();
    assert!(ov.metadata().unwrap().len() < 8 << 20);
    ov.set_len(9 << 20).unwrap();
    drop(ov);
    let reason = tokio::time::timeout(Duration::from_secs(30), h.ended())
        .await
        .unwrap();
    assert!(
        reason.contains("the disk overlays grew past 8 MiB"),
        "{reason}"
    );
    let err = h.client.probe().await.unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("the file restore session is closed: {reason}")
    );
    println!("PROBE overlay guard: {reason} / {err}");
    stop_helper(h).await;
    assert!(!paths.run.exists() && !paths.state.exists());

    let id = Uuid::now_v7();
    let h = env
        .start(id, vec![disk.clone()], &env.helper_config())
        .await;
    let pid = h.pid.unwrap();
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(pid as i32).unwrap(),
        rustix::process::Signal::KILL,
    )
    .unwrap();
    let reason = tokio::time::timeout(Duration::from_secs(10), h.ended())
        .await
        .unwrap();
    println!("PROBE kill -9: {reason}");
    assert!(reason.contains("exited"), "{reason}");
    assert!(h.client.closed_reason().is_some());
    stop_helper(h).await;
    let paths = HelperPaths::new(&env.config.run_dir, &env.config.state_dir, id);
    assert!(!paths.run.exists() && !paths.state.exists());

    // opld가 죽은 것처럼 도우미를 버려 두고, 새 드라이버의 치우기가 QEMU·파일을 지운다.
    let id = Uuid::now_v7();
    let h = env.start(id, vec![disk], &env.helper_config()).await;
    let pid = h.pid.unwrap();
    std::mem::forget(h);
    let again = QemuHypervisor::new(env.config.clone()).await.unwrap();
    assert_eq!(again.sweep_restore_helpers().await, 1);
    let paths = HelperPaths::new(&env.config.run_dir, &env.config.state_dir, id);
    assert!(!paths.run.exists() && !paths.state.exists());
    let gone = (0..250).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        opl_driver_cmdline_gone(pid)
    });
    assert!(gone, "QEMU {pid} still runs");
}

/// pid가 끝났거나 좀비(이 시험 프로세스의 자식이라 아직 거두지 않음)
fn opl_driver_cmdline_gone(pid: u32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    stat.trim().is_empty() || stat.trim().starts_with('Z')
}

/// 계획 96-8: 실제 배포판 이미지(덮개 파일 — 이미지는 그대로 둔다)에 두 번 넣고, 새 읽기 전용 도우미로 읽어 견준다.
#[tokio::test(flavor = "multi_thread")]
async fn the_agent_is_injected_into_real_images() {
    use orbivisor_driver::{DirStorage, Storage, VolumeSource};
    use orbivisor_restore::proto::InjectFile;
    use orbivisor_types::runtime::ImageFormat;

    let Some(e) = env().await else { return };
    let Some(iso) = env_path("ORBIVISOR_RESTORE_TOOLS_ISO") else {
        eprintln!("skipping: set ORBIVISOR_RESTORE_TOOLS_ISO");
        return;
    };
    let files = orbivisor_driver::guest_tools::inject_files(
        &mut std::fs::File::open(iso).unwrap(),
        e.config.host.arch,
    )
    .unwrap();
    let agent = &files
        .iter()
        .find(|(f, _)| *f == InjectFile::Agent)
        .unwrap()
        .1;
    let storage = DirStorage::new(&e.qemu_img, "/nonexistent");
    let mut cfg = e.helper_config();
    cfg.client.reply_timeout = Duration::from_secs(300);
    let mut images: Vec<PathBuf> = std::fs::read_dir(&e.fixtures)
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("linux-") && name.ends_with(".qcow2")
        })
        .collect();
    images.sort();
    for image in images {
        let name = image.file_name().unwrap().to_string_lossy().into_owned();
        let disk = e.root.join(&name);
        let made = std::process::Command::new(&e.qemu_img)
            .args(["create", "-q", "-f", "qcow2", "-F", "qcow2", "-b"])
            .args([&image, &disk])
            .status()
            .unwrap();
        assert!(made.success());
        let info = std::process::Command::new(&e.qemu_img)
            .args(["info", "--output=json"])
            .arg(&disk)
            .output()
            .unwrap();
        let info: serde_json::Value = serde_json::from_slice(&info.stdout).unwrap();
        let size = info["virtual-size"].as_u64().unwrap();
        let mut volume = String::new();
        for round in 0..2 {
            let started = Instant::now();
            let src = VolumeSource {
                key: None,
                path: disk.clone(),
                format: ImageFormat::Qcow2,
                snapshot: None,
                size_bytes: size,
                rbd: None,
            };
            let target = storage
                .open_target(Path::new("qemu-nbd"), &src, &e.root.join("w.sock"))
                .await
                .unwrap();
            let launch = HelperLaunch {
                id: Uuid::now_v7(),
                image: e.image.clone(),
                disks: vec![HelperSource {
                    source: LiveRestoreSource::Nbd {
                        socket: target.socket.clone(),
                        export: target.export.clone(),
                    },
                    size,
                    key: None,
                }],
                writable: true,
            };
            let h = Box::pin(e.hv.start_restore_helper(&cfg, &launch))
                .await
                .unwrap();
            h.client.probe().await.unwrap();
            let done = h.client.inject(&files).await;
            println!(
                "PROBE inject {name} round {round}: {done:?} in {:?}",
                started.elapsed()
            );
            volume = done.unwrap().volume;
            stop_helper(h).await;
            target.close().await;
        }
        let source = HelperSource {
            source: LiveRestoreSource::Qcow2 {
                chain: vec![disk.clone(), image],
            },
            size,
            key: None,
        };
        let h = e.start(Uuid::now_v7(), vec![source], &cfg).await;
        h.client.probe().await.unwrap();
        h.client.mount(&volume).await.unwrap();
        let mut found = false;
        // Btrfs는 하위 볼륨이 루트다.
        // Fedora 42부터 `/usr/local/sbin`은 `bin`을 가리키는 링크다.
        let paths = ["", "root/", "@/", "@rootfs/"]
            .iter()
            .flat_map(|top| ["sbin", "bin"].map(|d| format!("{top}usr/local/{d}/orbivisor-agent")));
        for path in paths {
            if h.client.read(&volume, path_of(&path)).await.is_ok() {
                assert_eq!(&read_file(&h, &volume, &path).await, agent, "{name}");
                found = true;
                break;
            }
        }
        assert!(found, "{name}: no agent on {volume}");
        stop_helper(h).await;
    }
}

/// 손님이 고친 루트가 도우미를 밖으로 이끌지 못한다. 고정물 `guest-root.img`(ext4)의 `etc`는 `/usr/evil`로 가는 절대 링크이고
/// `usr/evil/hosts`는 파이프다: 그 링크는 도우미가 아니라 그 루트의 `/usr/evil`이다. `locked-root.img`는 고칠 파일과 그 디렉터리에
/// `chattr +i`를, `etc/hosts`에 `+a`를 걸었다: 그래도 고친다.
#[tokio::test]
async fn a_guest_root_cannot_lead_the_helper_outside() {
    use orbivisor_driver::{DirStorage, Storage, VolumeSource};
    use orbivisor_types::runtime::ImageFormat;
    let Some(e) = env().await else { return };
    for (name, etc, hosts) in [
        ("guest-root.img", "usr/evil", "127.0.1.1 copy\n"),
        ("locked-root.img", "etc", "10.0.0.9 db\n127.0.1.1 copy\n"),
    ] {
        let fixture = e.fixtures.join(name);
        if !fixture.exists() {
            eprintln!("no fixture {name}");
            continue;
        }
        let disk = e.root.join(name);
        std::fs::copy(&fixture, &disk).unwrap();
        let size = std::fs::metadata(&disk).unwrap().len();
        let src = VolumeSource {
            key: None,
            path: disk.clone(),
            format: ImageFormat::Raw,
            snapshot: None,
            size_bytes: size,
            rbd: None,
        };
        let storage = DirStorage::new(&e.qemu_img, "/nonexistent");
        let target = storage
            .open_target(
                Path::new("qemu-nbd"),
                &src,
                &e.root.join(format!("{etc}.sock").replace('/', "-")),
            )
            .await
            .unwrap();
        let launch = HelperLaunch {
            id: Uuid::now_v7(),
            image: e.image.clone(),
            disks: vec![HelperSource {
                source: LiveRestoreSource::Nbd {
                    socket: target.socket.clone(),
                    export: target.export.clone(),
                },
                size,
                key: None,
            }],
            writable: true,
        };
        let h = Box::pin(e.hv.start_restore_helper(&e.helper_config(), &launch))
            .await
            .unwrap();
        let settings = orbivisor_restore::personalise::Settings {
            hostname: "copy".into(),
            ssh_keys: Vec::new(),
            password_hash: None,
            networks: Vec::new(),
            fresh: false,
            own_kernel: true,
        };
        let done = h.client.personalise(settings).await;
        stop_helper(h).await;
        target.close().await;
        done.unwrap();

        let source = e.qcow2(disk.to_str().unwrap()).unwrap();
        let h = e
            .start(Uuid::now_v7(), vec![source], &e.helper_config())
            .await;
        let volume = h.client.probe().await.unwrap()[0].id.clone();
        h.client.mount(&volume).await.unwrap();
        let read = async |file: &str| read_file(&h, &volume, &format!("{etc}/{file}")).await;
        assert_eq!(read("hostname").await, b"copy\n", "{name}");
        assert_eq!(read("hosts").await, hosts.as_bytes(), "{name}");
        stop_helper(h).await;
    }
}

/// 고정물 `container-root.img`(Ubuntu 루트, ext4)를 자기 커널로 켠다: 직렬 콘솔에 로그인이 보이고, 데몬이 다시 떠도 살아 있고, 정상 종료한다.
#[tokio::test]
async fn a_container_starts_with_its_own_kernel() {
    use orbivisor_driver::{RuntimeStatus, StopMode};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(e) = env().await else { return };
    let fixture = e.fixtures.join("container-root.img");
    if !fixture.exists() {
        eprintln!("no fixture container-root.img");
        return;
    }
    let disk = e.root.join("root.raw");
    std::fs::copy(&fixture, &disk).unwrap();
    let images = env_path("ORBIVISOR_RESTORE_IMAGE_DIR").unwrap();
    let id = Uuid::now_v7();
    let machine = match e.config.host.arch {
        orbivisor_types::vm::Arch::Aarch64 => "virt",
        orbivisor_types::vm::Arch::X86_64 => "q35",
    };
    let vm: orbivisor_types::runtime::VmRuntimeSpec = serde_json::from_value(serde_json::json!({
        "id": id, "name": "ct", "cpu": { "cores": 2 }, "memory_mib": 512, "firmware": "uefi", "machine": machine,
        "disks": [{ "path": disk, "format": "raw", "bus": "virtio-blk", "discard": true }],
        "nics": [{ "mac": "52:54:00:00:00:01", "model": "virtio", "queues": 1, "backend": { "kind": "user" } }], "guest_agent": false, "free_page_reporting": true,
        "container": { "isolation": "vm" },
    }))
    .unwrap();
    let hv = QemuHypervisor::new(e.config.clone()).await.unwrap();
    let hv = hv.with_images(images.clone(), true);
    let started = Instant::now();
    hv.start(&vm, None).await.unwrap();
    let mut console = tokio::net::UnixStream::connect(hv.console_endpoint(id).await.unwrap())
        .await
        .unwrap();
    let mut seen = String::new();
    let mut buf = [0; 4096];
    while !seen.contains("login: ") {
        let read = tokio::time::timeout(Duration::from_secs(90), console.read(&mut buf)).await;
        let n = read.unwrap_or_else(|_| panic!("{seen}")).unwrap();
        assert!(n > 0, "{seen}");
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    println!("PROBE container: login after {:.2?}", started.elapsed());
    drop((console, hv));

    let hv = QemuHypervisor::new(e.config.clone()).await.unwrap();
    let state = async || hv.inspect(id).await.unwrap().map(|s| s.status);
    assert_eq!(state().await, Some(RuntimeStatus::Running));
    let mut console = tokio::net::UnixStream::connect(hv.console_endpoint(id).await.unwrap())
        .await
        .unwrap();
    console.write_all(b"\x00\x00\x01\n").await.unwrap();
    let n = tokio::time::timeout(Duration::from_secs(10), console.read(&mut buf)).await;
    assert!(n.expect("the console answers after reattaching").unwrap() > 0);
    let log = e
        .root
        .join("state/vm")
        .join(id.to_string())
        .join("serial.log");
    let log = std::fs::read(log).unwrap();
    assert!(String::from_utf8_lossy(&log).contains("login: "));
    let stopping = Instant::now();
    hv.stop(id, StopMode::Acpi).await.unwrap();
    while state().await.is_some() {
        assert!(
            stopping.elapsed() < Duration::from_secs(60),
            "still running"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    println!(
        "PROBE container: powered off after {:.2?}",
        stopping.elapsed()
    );
}
