//! 실제 `crun`으로 시스템 컨테이너를 켜고 끄는 시험(계획 175). 필요한 것은 `Cargo.toml`의 `container-it`에 있다.
#![cfg(all(target_os = "linux", feature = "container-it"))]

use std::io::Read;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use orbivisor_driver::container::{self, Ended, Launch, ProbeEnv, UidRanges, unit_name};
use orbivisor_driver::selinux::Categories;
use serde_json::json;
use uuid::Uuid;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is needed"))
}

struct Container {
    id: Uuid,
    dir: tempfile::TempDir,
    exe: PathBuf,
}

impl Container {
    fn new() -> Self {
        Self::with(false)
    }

    fn with(nesting: bool) -> Self {
        let id = Uuid::now_v7();
        let dir = tempfile::Builder::new().tempdir_in("/run").unwrap();
        let spec = json!({
            "id": id, "name": "it", "cpu": { "cores": 1 }, "memory_mib": 512, "firmware": "uefi",
            "machine": "virt", "disks": [], "container": { "nesting": nesting },
            "nics": [{ "mac": "52:54:00:aa:bb:01", "model": "virtio", "backend": {
                "kind": "tap", "ifname": orbivisor_types::network::tap_name(id, 0),
                "bridge": env("ORBIVISOR_TEST_BRIDGE"), "vlan": null } }],
        });
        let selinux = Path::new("/sys/fs/selinux/enforce").exists();
        let launch = Launch {
            spec: serde_json::from_value(spec).unwrap(),
            vcpus: 1,
            memory_mib: 512,
            log: dir.path().join("serial.log"),
            uid_base: UidRanges::of_host().allocate(&Default::default()).unwrap(),
            categories: selinux.then_some(Categories(100, 200)),
            cpus: None,
            root: env("ORBIVISOR_TEST_ROOTFS").into(),
            cluster_tag: None,
            crun: "crun".into(),
            lxcfs: None,
        };
        let bytes = serde_json::to_vec(&launch).unwrap();
        std::fs::write(dir.path().join("container.json"), bytes).unwrap();
        Self {
            id,
            dir,
            exe: env("ORBIVISOR_TEST_DAEMON").into(),
        }
    }

    async fn start(&self) {
        container::start(&self.exe, self.dir.path(), self.id)
            .await
            .unwrap();
    }

    fn pid(&self) -> u32 {
        let text = std::fs::read_to_string(self.dir.path().join("pid")).unwrap();
        text.trim().parse().unwrap()
    }

    /// 안에서 명령을 돌려 출력을 돌려준다.
    fn exec(&self, args: &[&str]) -> String {
        let out = Command::new("crun")
            .arg("--root")
            .arg(self.dir.path().join("crun"))
            .args(["exec", &self.id.to_string()])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn booted(&self) {
        until("systemd to finish starting", || {
            self.exec(&["systemctl", "is-system-running"]) == "running"
        });
    }

    fn active(&self) -> bool {
        Command::new("systemctl")
            .args(["is-active", "--quiet", &unit_name(self.id)])
            .status()
            .unwrap()
            .success()
    }

    fn ended(&self) -> Ended {
        until("the service to end", || !self.active());
        assert!(!self.device().exists(), "the NIC is left behind");
        Ended::read(self.dir.path()).expect("the reason is recorded")
    }

    fn device(&self) -> PathBuf {
        let name = orbivisor_types::network::tap_name(self.id, 0);
        Path::new("/sys/class/net").join(name)
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("systemctl")
            .args(["kill", "--signal=KILL", &unit_name(self.id)])
            .output();
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(100),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("{what}: {:.1?}", start.elapsed());
}

#[tokio::test]
async fn a_container_lives_and_ends() {
    let probe = container::probe(&ProbeEnv::new("/sys".as_ref(), "/proc".as_ref())).await;
    assert!(probe.ready, "{:?}", probe.reason);
    let ct = Container::new();
    ct.start().await;
    assert!(ct.device().exists());
    ct.booted();
    assert!(ct.exec(&["ip", "-o", "link"]).contains("52:54:00:aa:bb:01"));
    assert_eq!(ct.exec(&["cat", "/sys/fs/cgroup/memory.max"]), "536870912");
    // 노드에서는 권한 없는 사용자다.
    let status = std::fs::read_to_string(format!("/proc/{}/status", ct.pid())).unwrap();
    assert!(status.contains("Uid:\t1"), "{status}");
    // 루트의 마운트는 지킴이의 이름공간에만 있다.
    let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap();
    assert!(!mounts.contains(&ct.dir.path().display().to_string()));

    let mut console = UnixStream::connect(ct.dir.path().join("console.sock")).unwrap();
    console
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut seen = Vec::new();
    until("the login prompt", || {
        let mut buf = [0; 4096];
        let n = console.read(&mut buf).unwrap_or(0);
        seen.extend(&buf[..n]);
        String::from_utf8_lossy(&seen).contains("login:")
    });

    let first = ct.pid();
    ct.exec(&["systemctl", "reboot"]);
    until("the reboot", || ct.pid() != first);
    ct.booted();
    assert!(ct.active() && ct.device().exists());
    ct.exec(&["systemctl", "poweroff"]);
    assert_eq!(ct.ended(), Ended::Halt);

    ct.start().await;
    assert_eq!(Ended::read(ct.dir.path()), None);
    Command::new("kill")
        .args(["-9", &ct.pid().to_string()])
        .status()
        .unwrap();
    assert_eq!(ct.ended(), Ended::Died { signal: Some(9) });
}

/// 노드 끄기와 같은 길: 서비스를 멈추면 안쪽 systemd가 정상으로 끈다. 막 켠 때에도.
#[tokio::test]
async fn stopping_the_service_shuts_down_cleanly() {
    for settle in [true, false] {
        let ct = Container::new();
        ct.start().await;
        if settle {
            ct.booted();
        }
        let start = Instant::now();
        let stopped = Command::new("systemctl")
            .args(["stop", &unit_name(ct.id)])
            .status();
        assert!(stopped.unwrap().success());
        eprintln!("stop (settled: {settle}): {:.1?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_secs(60));
        assert_eq!(ct.ended(), Ended::Halt);
    }
}

/// 안에서 컨테이너를 돌리는 데 드는 것(새 이름공간의 `/proc`·`/sys`)은 `nesting`을 켰을 때만 된다.
#[tokio::test]
async fn only_nesting_mounts_a_new_proc() {
    for nesting in [true, false] {
        let ct = Container::with(nesting);
        ct.start().await;
        ct.booted();
        let new = |mount: &str, options: &str| {
            let command = format!("mount -t {mount} -o {options} x /mnt && echo mounted");
            let args = ["unshare", "-Urnmpf", "sh", "-c", &command];
            ct.exec(&args) == "mounted"
        };
        assert_eq!(
            (
                new("proc", "nosuid"),
                new("sysfs", "nosuid,nodev,noexec,ro")
            ),
            (nesting, nesting),
            "nesting: {nesting}"
        );
    }
}

/// 켜지 못하면 까닭이 오류에 있고 남는 것이 없다.
#[tokio::test]
async fn a_failed_start_tells_why() {
    let ct = Container::new();
    let path = ct.dir.path().join("container.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let bridge = format!("\"bridge\":\"{}\"", env("ORBIVISOR_TEST_BRIDGE"));
    std::fs::write(&path, text.replace(&bridge, "\"bridge\":\"nobridge\"")).unwrap();
    let e = container::start(&ct.exe, ct.dir.path(), ct.id)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("nobridge"), "{e}");
    assert!(!ct.active() && !ct.device().exists());
}

/// 데몬이 하는 길 그대로: 켠 채 데몬이 다시 떠도 이어서 다루고, 도는 동안 자원·NIC·디스크를 바꾼다.
#[tokio::test]
async fn the_driver_takes_over_and_changes_a_running_container() {
    use orbivisor_driver::container::{ContainerConfig, ContainerHypervisor};
    use orbivisor_driver::hypervisor::{EventKind, Quiesced, RuntimeStatus, StopMode};
    use orbivisor_types::runtime::{RuntimeNic, VmRuntimeSpec};

    let dir = tempfile::Builder::new().tempdir_in("/run").unwrap();
    let id = Uuid::now_v7();
    let nic = |index: usize| {
        json!({ "mac": format!("52:54:00:aa:cc:0{index}"), "model": "virtio", "backend": {
            "kind": "tap", "ifname": orbivisor_types::network::tap_name(id, index),
            "bridge": env("ORBIVISOR_TEST_BRIDGE"), "vlan": null } })
    };
    let spec: VmRuntimeSpec = serde_json::from_value(json!({
        "id": id, "name": "it", "cpu": { "cores": 1 }, "memory_mib": 512, "firmware": "uefi",
        "machine": "virt", "container": {}, "nics": [nic(0)],
        "disks": [{ "path": env("ORBIVISOR_TEST_ROOTFS"), "format": "raw", "bus": "virtio-blk", "boot_order": null }],
    }))
    .unwrap();
    let daemon = || {
        let config = ContainerConfig {
            run_dir: dir.path().join("run"),
            state_dir: dir.path().join("state"),
            net: Some(std::sync::Arc::new(orbivisor_driver::IpRoute::default())),
            cluster_tag: None,
            sys: "/sys".into(),
            proc: "/proc".into(),
            crun: "crun".into(),
            lxcfs: "/var/lib/lxcfs".into(),
        };
        ContainerHypervisor::new(config, env("ORBIVISOR_TEST_DAEMON").into())
    };
    let hv = daemon().await.unwrap();
    hv.start(&spec).await.unwrap();
    drop(hv);
    let hv = daemon().await.unwrap();
    let listed = hv.list().unwrap();
    assert_eq!((listed.len(), listed[0].id), (1, id));
    assert_eq!(listed[0].status, RuntimeStatus::Running);

    let ct = |args: &[&str]| {
        let out = Command::new("crun")
            .arg("--root")
            .arg(dir.path().join(format!("run/ct/{id}/crun")))
            .args(["exec", &id.to_string()])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    until("systemd to finish starting", || {
        ct(&["systemctl", "is-system-running"]) == "running"
    });
    hv.set_vcpus(id, 2).unwrap();
    assert_eq!(ct(&["cat", "/sys/fs/cgroup/cpu.max"]), "200000 100000");
    assert_eq!(hv.set_memory(id, 256).unwrap(), 256);
    assert_eq!(ct(&["cat", "/sys/fs/cgroup/memory.max"]), "805306368");

    let second: RuntimeNic = serde_json::from_value(nic(1)).unwrap();
    let there = || ct(&["ip", "-o", "link"]).contains("eth1");
    hv.add_nic(id, &second).await.unwrap();
    assert!(there());
    hv.remove_nic(id, 1).await.unwrap();
    assert!(!there());

    ct(&["sh", "-c", "echo x > /root/w; sync"]);
    let io = hv.disk_stats(id).unwrap();
    assert!(io.wr_bytes > 0 && io.rd_bytes > 0, "{io:?}");

    let size = || ct(&["sh", "-c", "df -B1 --output=size / | tail -1"]);
    let before: u64 = size().parse().unwrap();
    let image = std::fs::File::options()
        .write(true)
        .open(env("ORBIVISOR_TEST_ROOTFS"))
        .unwrap();
    let grown = image.metadata().unwrap().len() + (256 << 20);
    image.set_len(grown).unwrap();
    hv.grow_root(id).await.unwrap();
    assert!(size().parse::<u64>().unwrap() > before);

    // 얼린 동안은 쓰지 못하고, 녹이면 이어서 쓴다.
    let frozen = hv.freeze_guest(id).await.unwrap();
    let write = "timeout 2 sh -c 'echo y > /root/f && sync /root/f'; echo $?";
    let stuck = std::thread::spawn({
        let (root, id) = (dir.path().join(format!("run/ct/{id}/crun")), id);
        move || {
            Command::new("crun")
                .arg("--root")
                .arg(root)
                .args(["exec", &id.to_string(), "sh", "-c", write])
                .status()
        }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!stuck.is_finished(), "the root is not frozen");
    assert_eq!(frozen.thaw().await, Quiesced::Yes);
    stuck.join().unwrap().unwrap();
    assert_eq!(ct(&["cat", "/root/f"]), "y");
    // 녹이지 않고 버려도, 얼린 채 데몬이 죽어도 녹는다.
    drop(hv.freeze_guest(id).await.unwrap());
    ct(&["sh", "-c", "echo z > /root/f && sync"]);
    std::mem::forget(hv.freeze_guest(id).await.unwrap());
    drop(hv);
    let hv = daemon().await.unwrap();
    ct(&["sh", "-c", "echo z > /root/f && sync"]);

    hv.pause(id).await.unwrap();
    assert_eq!(hv.inspect(id).unwrap().status, RuntimeStatus::Paused);
    // 멈춘 채 데몬이 다시 뜨면 이어서 돌린다.
    drop(hv);
    let hv = daemon().await.unwrap();
    let mut events = hv.subscribe();
    assert!(hv.resume_left_stopped(id).unwrap());
    assert_eq!(hv.inspect(id).unwrap().status, RuntimeStatus::Running);

    hv.stop(id, StopMode::Acpi).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(60), events.recv()).await;
    let clean = EventKind::Stopped {
        guest_initiated: true,
    };
    assert_eq!(ended.expect("the end").unwrap().kind, clean);
    assert!(hv.inspect(id).is_none());
    assert!(
        dir.path()
            .join(format!("state/vm/{id}/serial.log"))
            .exists()
    );

    hv.start(&spec).await.unwrap();
    hv.stop(id, StopMode::Force).await.unwrap();
    assert!(hv.list().unwrap().is_empty());
}
