//! 데몬 쪽: 컨테이너를 켜고 끄고 바꾼다. 도는 컨테이너의 상태는 모두 `<run_dir>/ct/<id>`와 cgroup에 있어, 데몬이 다시 떠도 이어서 다룬다.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_types::numa::CpuSet;
use orbivisor_types::runtime::{DiskKind, NicBackend, RuntimeNic, RuntimePinning, VmRuntimeSpec};
use orbivisor_types::vm::RunningHardware;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::config::{CPU_PERIOD, Launch, cpu_quota};
use super::ended::Ended;
use super::ids::UidRanges;
use super::unit::{self, CONSOLE_SOCKET, LAUNCH_FILE, MONITOR_PID_FILE, PID_FILE};
use super::{RootfsRequest, build, nic, rootfs};
use crate::error::DriverError;
use crate::hypervisor::{
    ActualState, AddOutcome, DiskCounters, EventKind, GuestFreeze, HypervisorEvent, Quiesced,
    RuntimeStatus, StopMode, VcpuChange,
};
use crate::net::{HostNet, Tap};
use crate::qemu::{Liveness, liveness, vm_log, vm_state_dir, wait_until};

const HARDWARE_FILE: &str = "hardware.json";
const PINNING_FILE: &str = "pinning.json";
/// 루트를 얼린 동안 두는 표시. 얼린 채 데몬이 죽으면 다음 데몬이 녹인다.
const FROZEN_MARK: &str = "fsfrozen";
/// 지킴이가 끝났는지 보는 간격
const WATCH_EVERY: Duration = Duration::from_millis(500);
/// 강제로 죽인 뒤 사라지기를 기다리는 한도
const KILL_TIMEOUT: Duration = Duration::from_secs(20);
/// 데몬이 없는 동안 끝난 것을 알리기까지. 그 전에 reconciler가 듣기 시작한다.
#[cfg(not(test))]
const REPORT_AFTER: Duration = Duration::from_secs(5);
#[cfg(test)]
const REPORT_AFTER: Duration = Duration::from_millis(500);
const FREEZE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct ContainerConfig {
    /// 휘발성 디렉터리(`/run/orbivisor`)
    pub run_dir: PathBuf,
    /// 콘솔 기록을 두는 곳(`/var/lib/orbivisor`). VM과 같은 자리다.
    pub state_dir: PathBuf,
    pub net: Option<Arc<dyn HostNet>>,
    pub cluster_tag: Option<String>,
    pub sys: PathBuf,
    pub proc: PathBuf,
    pub crun: PathBuf,
    /// lxcfs가 마운트되는 디렉터리
    pub lxcfs: PathBuf,
}

/// systemd에 시키는 것. 시험이 바꾼다.
#[async_trait]
pub(crate) trait Units: Send + Sync {
    async fn start(&self, dir: &Path, id: Uuid) -> Result<(), DriverError>;
    async fn signal(&self, id: Uuid, signal: &str, all: bool) -> Result<(), DriverError>;
    async fn build_rootfs(&self, volume: Uuid, req: &RootfsRequest) -> Result<(), DriverError>;
}

struct Systemd {
    /// 지킴이를 띄울 `orbivisord`
    exe: PathBuf,
}

#[async_trait]
impl Units for Systemd {
    async fn start(&self, dir: &Path, id: Uuid) -> Result<(), DriverError> {
        unit::start(&self.exe, dir, id).await
    }

    async fn signal(&self, id: Uuid, signal: &str, all: bool) -> Result<(), DriverError> {
        unit::signal(id, signal, all).await
    }

    async fn build_rootfs(&self, volume: Uuid, req: &RootfsRequest) -> Result<(), DriverError> {
        build::build_rootfs(&self.exe, volume, req).await
    }
}

/// 이 노드의 시스템 컨테이너들. VM과 같은 이름의 호출을 받는다([`crate::SplitHypervisor`]가 나눠 보낸다).
pub struct ContainerHypervisor {
    inner: Arc<Inner>,
}

struct Inner {
    config: ContainerConfig,
    units: Arc<dyn Units>,
    events: broadcast::Sender<HypervisorEvent>,
    /// 도는 컨테이너마다 끝나기를 기다렸다가 치우는 일
    watchers: Mutex<HashMap<Uuid, JoinHandle<()>>>,
    /// 우리가 강제로 죽인 것(끝난 까닭이 남지 않는다)
    killed: Mutex<HashSet<Uuid>>,
    /// `pause`로 멈추고 아직 `resume`을 부르지 않은 것
    pausing: Mutex<HashSet<Uuid>>,
    /// UID 범위와 SELinux 범주를 고르고 적는 동안
    allocating: Mutex<()>,
    /// 데몬이 없는 동안 스스로 꺼졌고 아직 알리지 않은 컨테이너
    unreported: Mutex<HashSet<Uuid>>,
}

/// 버리면 감시도 멈춘다. 다음 드라이버가 끝난 까닭을 읽기 전에 치우지 않게.
impl Drop for ContainerHypervisor {
    fn drop(&mut self) {
        for (_, watcher) in self.inner.watchers.lock().unwrap().drain() {
            watcher.abort();
        }
    }
}

impl ContainerHypervisor {
    /// `exe`는 지킴이로 띄울 `orbivisord`다. 앞 데몬이 켠 컨테이너를 이어받는다.
    pub async fn new(config: ContainerConfig, exe: PathBuf) -> Result<Self, DriverError> {
        // 앞 데몬이 만들던 루트는 Task와 함께 버려진다.
        build::stop_unfinished().await;
        Self::with_units(config, Arc::new(Systemd { exe })).await
    }

    pub async fn build_rootfs(&self, volume: Uuid, req: &RootfsRequest) -> Result<(), DriverError> {
        self.inner.units.build_rootfs(volume, req).await
    }

    pub(crate) async fn with_units(
        config: ContainerConfig,
        units: Arc<dyn Units>,
    ) -> Result<Self, DriverError> {
        std::fs::create_dir_all(config.run_dir.join("ct"))?;
        let inner = Arc::new(Inner {
            config,
            units,
            events: broadcast::channel(64).0,
            watchers: Mutex::default(),
            killed: Mutex::default(),
            pausing: Mutex::default(),
            allocating: Mutex::default(),
            unreported: Mutex::default(),
        });
        for id in inner.ids()? {
            match inner.liveness(id) {
                // 데몬이 없는 동안 스스로 껐다. 알리기 전에 치우면 죽은 것과 가리지 못해 다시 켜진다.
                Liveness::Dead if Ended::read(&inner.dir(id)) == Some(Ended::Halt) => {
                    inner.unreported.lock().unwrap().insert(id);
                    Inner::watch(&inner, id);
                }
                Liveness::Dead => inner.clean(id).await,
                _ => {
                    if inner.dir(id).join(FROZEN_MARK).exists()
                        && let Err(e) = inner.thaw(id)
                    {
                        tracing::error!(%id, error = %e, "cannot thaw the file system of the container");
                    }
                    Inner::watch(&inner, id);
                }
            }
        }
        Ok(Self { inner })
    }

    /// `id`가 이 노드에서 켠 컨테이너인지. 끝나고 치우면 아니다.
    pub fn has(&self, id: Uuid) -> bool {
        self.inner.dir(id).exists()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HypervisorEvent> {
        self.inner.events.subscribe()
    }

    pub async fn start(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        let (inner, id) = (&self.inner, vm.id);
        match inner.liveness(id) {
            Liveness::Alive(_) => return Ok(()),
            Liveness::Unknown => {
                return Err(DriverError::StartFailed(
                    "cannot tell whether the container is already running".into(),
                ));
            }
            Liveness::Dead => {}
        }
        // 앞 실행을 다 치운 뒤에 켠다.
        let last = inner.watchers.lock().unwrap().remove(&id);
        if let Some(last) = last {
            let _ = last.await;
        }
        inner.clean(id).await;
        let root = match vm.disks.first() {
            Some(d) if d.kind != DiskKind::Rbd && vm.disks.len() == 1 => d.path.clone(),
            _ => {
                return Err(DriverError::InvalidSpec(
                    "a container has exactly one disk, on a pool that gives a file or a block device"
                        .into(),
                ));
            }
        };
        if !rootfs::finished(&root)? {
            return Err(DriverError::InvalidSpec(
                "rootfs is not finished; create the container again".into(),
            ));
        }
        let state = vm_state_dir(&inner.config.state_dir, id);
        std::fs::create_dir_all(&state)?;
        vm_log::rotate(&state, "serial.log")?;
        let dir = inner.dir(id);
        create_dir(&dir)?;
        let launched = async {
            inner.launch(vm, root, state.join("serial.log"))?;
            inner.units.start(&dir, id).await
        };
        if let Err(e) = launched.await {
            inner.clean(id).await;
            return Err(e);
        }
        inner.killed.lock().unwrap().remove(&id);
        inner.pausing.lock().unwrap().remove(&id);
        Inner::watch(inner, id);
        inner.send(id, EventKind::Started);
        Ok(())
    }

    pub async fn stop(&self, id: Uuid, mode: StopMode) -> Result<(), DriverError> {
        let inner = &self.inner;
        if inner.liveness(id) == Liveness::Dead {
            return Ok(());
        }
        if matches!(mode, StopMode::Acpi | StopMode::Agent) {
            return inner.units.signal(id, "TERM", false).await;
        }
        inner.killed.lock().unwrap().insert(id);
        inner.units.signal(id, "KILL", true).await?;
        let last = inner.watchers.lock().unwrap().remove(&id);
        if let Some(mut last) = last
            && tokio::time::timeout(KILL_TIMEOUT, &mut last).await.is_err()
        {
            inner.watchers.lock().unwrap().insert(id, last);
            return Err(DriverError::Timeout("the container to end"));
        }
        Ok(())
    }

    pub fn inspect(&self, id: Uuid) -> Option<ActualState> {
        let status = match self.inner.liveness(id) {
            Liveness::Dead if self.inner.unreported.lock().unwrap().contains(&id) => {
                RuntimeStatus::Busy("reporting its end")
            }
            Liveness::Dead => return None,
            Liveness::Unknown => RuntimeStatus::Other("unknown".into()),
            Liveness::Alive(_) if self.inner.paused(id) => RuntimeStatus::Paused,
            Liveness::Alive(_) => RuntimeStatus::Running,
        };
        let pid = match self.inner.liveness(id) {
            Liveness::Alive(pid) => pid,
            _ => 0,
        };
        Some(ActualState { id, pid, status })
    }

    pub fn list(&self) -> Result<Vec<ActualState>, DriverError> {
        let ids = self.inner.ids()?;
        Ok(ids.into_iter().filter_map(|id| self.inspect(id)).collect())
    }

    pub fn console_endpoint(&self, id: Uuid) -> Result<PathBuf, DriverError> {
        self.inner.monitor(id)?;
        Ok(self.inner.dir(id).join(CONSOLE_SOCKET))
    }

    /// 안의 모든 프로세스를 멈춘다(cgroup freezer).
    pub async fn pause(&self, id: Uuid) -> Result<(), DriverError> {
        let cgroup = self.inner.cgroup(id)?;
        self.inner.pausing.lock().unwrap().insert(id);
        std::fs::write(cgroup.join("cgroup.freeze"), "1")?;
        let events = cgroup.join("cgroup.events");
        let frozen =
            || std::fs::read_to_string(&events).is_ok_and(|t| t.lines().any(|l| l == "frozen 1"));
        if !wait_until(FREEZE_TIMEOUT, frozen).await {
            self.resume(id)?;
            return Err(DriverError::Timeout("the container to pause"));
        }
        Ok(())
    }

    pub fn resume(&self, id: Uuid) -> Result<(), DriverError> {
        std::fs::write(self.inner.cgroup(id)?.join("cgroup.freeze"), "0")?;
        self.inner.pausing.lock().unwrap().remove(&id);
        Ok(())
    }

    /// 앞 데몬이 멈춘 채 두고 간 컨테이너를 이어서 돌린다. 지금 멈춰 둔 것은 그대로 둔다.
    pub fn resume_left_stopped(&self, id: Uuid) -> Result<bool, DriverError> {
        if self.inner.monitor(id).is_err() {
            return Ok(false);
        }
        if !self.inner.pausing.lock().unwrap().contains(&id) {
            self.resume(id)?;
        }
        Ok(true)
    }

    pub fn set_vcpus(&self, id: Uuid, to: u16) -> Result<VcpuChange, DriverError> {
        let quota = cpu_quota(to.into());
        let cgroup = self.inner.cgroup(id)?;
        std::fs::write(cgroup.join("cpu.max"), format!("{quota} {CPU_PERIOD}"))?;
        self.inner.change(id, |l| l.vcpus = to)?;
        Ok(VcpuChange {
            reached: to,
            refused: false,
        })
    }

    /// 켤 때의 메모리에 `plugged_mib`를 더한 크기로 바꾼다. 안에서 쓰는 것이 새 크기에 들어가지 않으면 그대로 두고 지금 크기를 돌려준다
    /// (줄이면 커널이 안의 프로그램을 죽인다).
    pub fn set_memory(&self, id: Uuid, plugged_mib: u32) -> Result<u32, DriverError> {
        let cgroup = self.inner.cgroup(id)?;
        let launch = self.inner.read_launch(id)?;
        let total = launch.spec.memory_mib + plugged_mib;
        let bytes = u64::from(total) << 20;
        if total < launch.memory_mib && in_use(&cgroup)? > bytes / 10 * 9 {
            return Ok(launch.memory_mib - launch.spec.memory_mib);
        }
        std::fs::write(cgroup.join("memory.max"), bytes.to_string())?;
        self.inner.change(id, |l| l.memory_mib = total)?;
        Ok(plugged_mib)
    }

    /// 루트 디스크의 누적 I/O. 커널은 지연 시간을 세지 않는다.
    pub fn disk_stats(&self, id: Uuid) -> Result<DiskCounters, DriverError> {
        let monitor = self.inner.monitor(id)?;
        let mounts = self.inner.config.proc.join(format!("{monitor}/mountinfo"));
        let root = self.inner.dir(id).join("root");
        let device = rootfs::mounted(&std::fs::read_to_string(mounts)?, &root);
        let stats = std::fs::read_to_string(self.inner.cgroup(id)?.join("io.stat"))?;
        Ok(device
            .map(|(d, _)| io_counters(&stats, &d))
            .unwrap_or_default())
    }

    /// 늘린 볼륨에 맞춰 루트 파일 시스템을 늘린다.
    pub async fn grow_root(&self, id: Uuid) -> Result<(), DriverError> {
        let monitor = self.inner.monitor(id)?;
        let mounts = self.inner.config.proc.join(format!("{monitor}/mountinfo"));
        let mounts = std::fs::read_to_string(mounts)?;
        let (_, source) = rootfs::mounted(&mounts, &self.inner.dir(id).join("root"))
            .ok_or(DriverError::NotRunning(id))?;
        rootfs::grow(&source, Some(monitor)).await
    }

    /// 루트 파일 시스템을 얼린다. 노드가 마운트를 쥐고 있어 안의 도움이 필요 없다.
    pub async fn freeze_guest(&self, id: Uuid) -> Result<Box<dyn GuestFreeze>, DriverError> {
        let inner = self.inner.clone();
        inner.monitor(id)?;
        let frozen = tokio::task::spawn_blocking(move || {
            let result = inner.freeze(id);
            Frozen {
                inner,
                id,
                result: Some(result.map_err(|e| e.to_string())),
            }
        });
        Ok(Box::new(frozen.await.map_err(std::io::Error::other)?))
    }

    pub async fn add_nic(&self, id: Uuid, nic: &RuntimeNic) -> Result<AddOutcome, DriverError> {
        self.inner.monitor(id)?;
        let tap = self.tap(id, nic)?;
        let there = self.inner.config.sys.join("class/net").join(&tap.ifname);
        let launch = self.inner.read_launch(id)?;
        if there.exists() && launch.spec.nics.iter().any(|n| same_nic(n, &tap.ifname)) {
            return Ok(AddOutcome::AlreadyPresent);
        }
        let net = self.net()?;
        net.create_tap(&tap).await?;
        let init = std::fs::read_to_string(self.inner.dir(id).join(PID_FILE))?;
        let init = init.trim().parse().map_err(std::io::Error::other)?;
        if let Err(e) = nic::plug(&tap, init) {
            let _ = net.delete_tap(&tap.ifname).await;
            return Err(e.into());
        }
        self.keep_nic(id, &tap.ifname, Some(nic))?;
        Ok(AddOutcome::Added)
    }

    pub async fn remove_nic(&self, id: Uuid, index: usize) -> Result<bool, DriverError> {
        self.inner.monitor(id)?;
        let ifname = orbivisor_types::network::tap_name(id, index);
        self.net()?.delete_tap(&ifname).await?;
        self.keep_nic(id, &ifname, None)?;
        Ok(true)
    }

    pub async fn set_nic_qos(&self, id: Uuid, nic: &RuntimeNic) -> Result<(), DriverError> {
        self.inner.monitor(id)?;
        let tap = self.tap(id, nic)?;
        // SDN 포트의 속도 제한은 OVN이 한다.
        if tap.ovn.is_none() {
            self.net()?
                .set_tap_qos(&tap.ifname, tap.qos.as_ref())
                .await?;
        }
        self.keep_nic(id, &tap.ifname, Some(nic))
    }

    pub async fn relink_nic(
        &self,
        id: Uuid,
        from: &RuntimeNic,
        to: &RuntimeNic,
        timeout: Duration,
    ) -> Result<(), DriverError> {
        self.inner.monitor(id)?;
        let (from, tap) = (self.tap(id, from)?, self.tap(id, to)?);
        let net = self.net()?;
        let moved = async {
            net.relink_tap(&from, &tap).await?;
            match tap.ovn {
                Some(_) => net.wait_ovn_installed(&tap.ifname, timeout).await,
                None => Ok(()),
            }
        };
        if let Err(e) = moved.await {
            if let Err(back) = net.relink_tap(&tap, &from).await {
                tracing::error!(%id, nic = %tap.ifname, error = %back, "cannot move the NIC back to its bridge");
            }
            return Err(e);
        }
        self.keep_nic(id, &tap.ifname, Some(to))
    }

    pub fn save_hardware(&self, id: Uuid, hw: &RunningHardware) -> Result<(), DriverError> {
        self.inner.monitor(id)?;
        write_json(&self.inner.dir(id).join(HARDWARE_FILE), hw)
    }

    pub fn saved_hardware(&self, id: Uuid) -> Option<RunningHardware> {
        read_json(&self.inner.dir(id).join(HARDWARE_FILE)).ok()
    }

    /// 쓸 CPU를 바꾼다. 이미 맞으면 0이다.
    pub fn repin(&self, id: Uuid, pin: &RuntimePinning) -> Result<usize, DriverError> {
        let want = container_cpus(pin);
        let file = self.inner.cgroup(id)?.join("cpuset.cpus");
        write_json(&self.inner.dir(id).join(PINNING_FILE), pin)?;
        let now = std::fs::read_to_string(&file)?;
        if now.trim().parse::<CpuSet>().is_ok_and(|now| now == want) {
            return Ok(0);
        }
        std::fs::write(&file, want.to_string())?;
        self.inner.change(id, |l| l.cpus = Some(want))?;
        Ok(1)
    }

    pub fn saved_pinning(&self, id: Uuid) -> Option<RuntimePinning> {
        read_json(&self.inner.dir(id).join(PINNING_FILE)).ok()
    }

    pub fn forget_pinning(&self, id: Uuid) {
        let _ = std::fs::remove_file(self.inner.dir(id).join(PINNING_FILE));
    }

    fn net(&self) -> Result<&Arc<dyn HostNet>, DriverError> {
        self.inner.config.net.as_ref().ok_or_else(|| {
            DriverError::InvalidSpec("bridge networks are not supported on this node".into())
        })
    }

    /// 이 컨테이너의 이름을 가진 veth만
    fn tap(&self, id: Uuid, nic: &RuntimeNic) -> Result<Tap, DriverError> {
        let prefix = orbivisor_types::network::tap_prefix(id);
        nic::veth(id, nic)
            .filter(|t| t.ifname.starts_with(&prefix))
            .ok_or_else(|| {
                DriverError::InvalidSpec("the NIC does not belong to this container".into())
            })
    }

    /// 안에서 다시 켤 때 지킴이가 만들 NIC 목록에서 `ifname`을 `nic`으로 바꾸거나 뺀다.
    fn keep_nic(
        &self,
        id: Uuid,
        ifname: &str,
        nic: Option<&RuntimeNic>,
    ) -> Result<(), DriverError> {
        self.inner.change(id, |l| {
            l.spec.nics.retain(|n| !same_nic(n, ifname));
            l.spec.nics.extend(nic.cloned());
        })
    }
}

impl Inner {
    fn dir(&self, id: Uuid) -> PathBuf {
        self.config.run_dir.join("ct").join(id.to_string())
    }

    fn ids(&self) -> Result<Vec<Uuid>, DriverError> {
        let mut ids = Vec::new();
        for entry in std::fs::read_dir(self.config.run_dir.join("ct"))? {
            ids.extend(
                entry?
                    .file_name()
                    .to_str()
                    .and_then(|n| n.parse::<Uuid>().ok()),
            );
        }
        Ok(ids)
    }

    fn liveness(&self, id: Uuid) -> Liveness {
        liveness(&self.dir(id).join(MONITOR_PID_FILE))
    }

    /// 도는 컨테이너의 지킴이
    fn monitor(&self, id: Uuid) -> Result<u32, DriverError> {
        match self.liveness(id) {
            Liveness::Alive(pid) => Ok(pid),
            _ => Err(DriverError::NotRunning(id)),
        }
    }

    /// 컨테이너의 cgroup. 지킴이는 그 옆의 `mon`에 있다.
    fn cgroup(&self, id: Uuid) -> Result<PathBuf, DriverError> {
        let monitor = self.monitor(id)?;
        let text = std::fs::read_to_string(self.config.proc.join(format!("{monitor}/cgroup")))?;
        let service = text
            .lines()
            .find_map(|l| l.strip_prefix("0::/")?.strip_suffix("/mon"))
            .ok_or(DriverError::NotRunning(id))?;
        Ok(self.config.sys.join("fs/cgroup").join(service).join("ct"))
    }

    fn paused(&self, id: Uuid) -> bool {
        self.cgroup(id)
            .and_then(|c| Ok(std::fs::read_to_string(c.join("cgroup.freeze"))?))
            .is_ok_and(|v| v.trim() == "1")
    }

    fn read_launch(&self, id: Uuid) -> Result<Launch, DriverError> {
        read_json(&self.dir(id).join(LAUNCH_FILE))
    }

    fn change(&self, id: Uuid, change: impl FnOnce(&mut Launch)) -> Result<(), DriverError> {
        let mut launch = self.read_launch(id)?;
        change(&mut launch);
        write_json(&self.dir(id).join(LAUNCH_FILE), &launch)
    }

    /// 이 노드의 다른 컨테이너와 겹치지 않는 UID 범위와 SELinux 범주를 골라 설정을 적는다.
    fn launch(&self, vm: &VmRuntimeSpec, root: PathBuf, log: PathBuf) -> Result<(), DriverError> {
        let _allocating = self.allocating.lock().unwrap();
        let others: Vec<Launch> = self
            .ids()?
            .into_iter()
            .filter(|&id| id != vm.id)
            .filter_map(|id| self.read_launch(id).ok())
            .collect();
        let used: BTreeSet<u32> = others.iter().map(|l| l.uid_base).collect();
        let taken: HashSet<_> = others.iter().filter_map(|l| l.categories).collect();
        let config = &self.config;
        let selinux = config.sys.join("fs/selinux/enforce").exists();
        let cpus = vm.pinning.as_ref().map(container_cpus);
        if let Some(pin) = &vm.pinning {
            write_json(&self.dir(vm.id).join(PINNING_FILE), pin)?;
        }
        let launch = Launch {
            vcpus: u16::try_from(vm.cpu.vcpus()).unwrap_or(u16::MAX),
            memory_mib: vm.memory_mib,
            uid_base: UidRanges::of_host().allocate(&used).ok_or_else(|| {
                DriverError::StartFailed("this node has no free user ID range".into())
            })?,
            categories: selinux.then(|| crate::selinux::categories(vm.id, &taken)),
            cpus,
            root,
            log,
            cluster_tag: config.cluster_tag.clone(),
            crun: config.crun.clone(),
            lxcfs: Some(config.lxcfs.clone()).filter(|d| d.join("proc/meminfo").exists()),
            spec: vm.clone(),
        };
        write_json(&self.dir(vm.id).join(LAUNCH_FILE), &launch)
    }

    /// `id`가 끝나기를 기다렸다가 치우고 알린다.
    fn watch(inner: &Arc<Self>, id: Uuid) {
        let this = inner.clone();
        let task = tokio::spawn(async move {
            while this.liveness(id) != Liveness::Dead {
                tokio::time::sleep(WATCH_EVERY).await;
            }
            if this.unreported.lock().unwrap().contains(&id) {
                tokio::time::sleep(REPORT_AFTER).await;
            }
            let ended = Ended::read(&this.dir(id));
            this.clean(id).await;
            this.unreported.lock().unwrap().remove(&id);
            let killed = this.killed.lock().unwrap().remove(&id);
            this.pausing.lock().unwrap().remove(&id);
            let kind = match ended {
                Some(Ended::Halt | Ended::Reboot) => EventKind::Stopped {
                    guest_initiated: true,
                },
                _ if killed => EventKind::Stopped {
                    guest_initiated: false,
                },
                _ => EventKind::Crashed,
            };
            tracing::info!(%id, ?ended, ?kind, "container ended");
            this.send(id, kind);
        });
        inner.watchers.lock().unwrap().insert(id, task);
    }

    fn send(&self, id: Uuid, kind: EventKind) {
        let _ = self.events.send(HypervisorEvent { id, kind });
    }

    /// 끝난 컨테이너가 남긴 NIC와 디렉터리를 지운다. NIC를 지우지 못하면 디렉터리를 남겨 다음에 다시 한다.
    async fn clean(&self, id: Uuid) {
        let dir = self.dir(id);
        if !dir.exists() {
            return;
        }
        if let Some(net) = &self.config.net
            && let Err(e) = net.delete_vm_taps(id).await
        {
            tracing::error!(%id, error = %e, "cannot delete the network devices of the container");
            return;
        }
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            tracing::error!(%id, error = %e, "cannot remove the runtime directory of the container");
        }
    }

    /// 지킴이의 이름공간에 마운트된 루트. 컨테이너가 바꿀 수 없는 길이다.
    fn mounted_root(&self, id: Uuid) -> Result<PathBuf, DriverError> {
        let dir = self.dir(id);
        let dir = dir.strip_prefix("/").unwrap_or(&dir);
        let monitor = self.monitor(id)?;
        Ok(self
            .config
            .proc
            .join(format!("{monitor}/root"))
            .join(dir)
            .join("root"))
    }

    fn freeze(&self, id: Uuid) -> Result<(), DriverError> {
        let root = std::fs::File::open(self.mounted_root(id)?)?;
        std::fs::write(self.dir(id).join(FROZEN_MARK), "")?;
        if let Err(e) = set_frozen(&root, true) {
            let _ = std::fs::remove_file(self.dir(id).join(FROZEN_MARK));
            return Err(e.into());
        }
        Ok(())
    }

    fn thaw(&self, id: Uuid) -> Result<(), DriverError> {
        set_frozen(&std::fs::File::open(self.mounted_root(id)?)?, false)?;
        let _ = std::fs::remove_file(self.dir(id).join(FROZEN_MARK));
        Ok(())
    }
}

/// 얼린 루트. 버리면 녹인다.
struct Frozen {
    inner: Arc<Inner>,
    id: Uuid,
    /// 얼린 결과. 녹이면 None이다.
    result: Option<Result<(), String>>,
}

#[async_trait]
impl GuestFreeze for Frozen {
    async fn thaw(mut self: Box<Self>) -> Quiesced {
        match self.result.take() {
            Some(Ok(())) => match self.inner.thaw(self.id) {
                Ok(()) => Quiesced::Yes,
                Err(e) => {
                    tracing::error!(id = %self.id, error = %e, "cannot thaw the file system of the container");
                    Quiesced::NotThawed
                }
            },
            Some(Err(e)) => Quiesced::Skipped(e),
            None => Quiesced::No,
        }
    }
}

impl Drop for Frozen {
    fn drop(&mut self) {
        if matches!(self.result, Some(Ok(())))
            && let Err(e) = self.inner.thaw(self.id)
        {
            tracing::error!(id = %self.id, error = %e, "cannot thaw the file system of the container");
        }
    }
}

/// 파일 시스템 전체의 쓰기를 멈추거나(`FIFREEZE`) 다시 푼다(`FITHAW`).
#[cfg(target_os = "linux")]
fn set_frozen(root: &std::fs::File, frozen: bool) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    const FIFREEZE: libc::c_ulong = 0xc004_5877;
    const FITHAW: libc::c_ulong = 0xc004_5878;
    let request = if frozen { FIFREEZE } else { FITHAW };
    // SAFETY: 열린 fd에 인자를 쓰지 않는 ioctl을 부른다.
    match unsafe { libc::ioctl(root.as_raw_fd(), request as _, 0) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

#[cfg(not(target_os = "linux"))]
fn set_frozen(_root: &std::fs::File, _frozen: bool) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// 고정 `pin`에서 컨테이너가 쓸 CPU: vCPU 자리들의 CPU, 자리별 고정이 없으면 공유 집합
fn container_cpus(pin: &RuntimePinning) -> CpuSet {
    match pin.vcpus.split_first() {
        Some((first, rest)) => rest.iter().fold(first.clone(), |all, s| all.union(s)),
        None => pin.emulator.clone(),
    }
}

fn same_nic(nic: &RuntimeNic, name: &str) -> bool {
    matches!(&nic.backend, NicBackend::Tap { ifname, .. } if ifname == name)
}

/// 커널이 곧바로 되찾을 수 없는 메모리(바이트): 전체에서 파일 캐시를 뺀 것
fn in_use(cgroup: &Path) -> std::io::Result<u64> {
    let current = std::fs::read_to_string(cgroup.join("memory.current"))?;
    let stat = std::fs::read_to_string(cgroup.join("memory.stat"))?;
    let cached: u64 = stat
        .lines()
        .filter_map(|l| {
            l.strip_prefix("active_file ")
                .or_else(|| l.strip_prefix("inactive_file "))
        })
        .filter_map(|n| n.parse::<u64>().ok())
        .sum();
    Ok(current
        .trim()
        .parse()
        .unwrap_or(0_u64)
        .saturating_sub(cached))
}

/// `io.stat`에서 장치 `device`의 줄
fn io_counters(stats: &str, device: &str) -> DiskCounters {
    let mut out = DiskCounters::default();
    let line = stats
        .lines()
        .find_map(|l| l.strip_prefix(device)?.strip_prefix(' '));
    for (key, value) in line
        .into_iter()
        .flat_map(|l| l.split(' '))
        .filter_map(|p| p.split_once('='))
    {
        let value = value.parse().unwrap_or(0);
        match key {
            "rbytes" => out.rd_bytes = value,
            "wbytes" => out.wr_bytes = value,
            "rios" => out.rd_operations = value,
            "wios" => out.wr_operations = value,
            _ => {}
        }
    }
    out
}

/// 컨테이너의 첫 프로세스가 노드의 권한 없는 사용자로 그 아래 루트까지 지나간다. 목록은 못 본다.
fn create_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o711)
        .create(dir)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, DriverError> {
    Ok(serde_json::from_slice(&std::fs::read(path)?).map_err(std::io::Error::other)?)
}

/// root만 읽게 쓴다. 읽는 쪽이 반쯤 쓴 것을 보지 않게 새 이름으로 쓴 뒤 바꾼다.
fn write_json(path: &Path, value: &impl Serialize) -> Result<(), DriverError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&serde_json::to_vec(value).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::process::Child;

    use super::*;

    /// 지킴이 대신 잠금만 쥐는 프로세스를 띄운다.
    #[derive(Default)]
    pub(crate) struct FakeUnits {
        running: tokio::sync::Mutex<HashMap<Uuid, (PathBuf, Child)>>,
        started: Mutex<Vec<Uuid>>,
        /// 켜기가 이 까닭으로 실패한다.
        pub(crate) fail: Option<&'static str>,
    }

    impl FakeUnits {
        pub(crate) fn started(&self) -> Vec<Uuid> {
            self.started.lock().unwrap().clone()
        }
    }

    const HOLD: &str = "import fcntl, sys, time
f = open(sys.argv[1], 'w')
fcntl.lockf(f, fcntl.LOCK_EX)
print('locked', flush=True)
time.sleep(60)
";

    #[async_trait]
    impl Units for FakeUnits {
        async fn start(&self, dir: &Path, id: Uuid) -> Result<(), DriverError> {
            self.started.lock().unwrap().push(id);
            if let Some(why) = self.fail {
                return Err(DriverError::StartFailed(why.into()));
            }
            let mut child = tokio::process::Command::new("python3")
                .args(["-c", HOLD])
                .arg(dir.join(MONITOR_PID_FILE))
                .stdout(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()?;
            let mut line = String::new();
            BufReader::new(child.stdout.take().unwrap())
                .read_line(&mut line)
                .await?;
            assert_eq!(line.trim(), "locked");
            self.running.lock().await.insert(id, (dir.into(), child));
            Ok(())
        }

        async fn signal(&self, id: Uuid, signal: &str, all: bool) -> Result<(), DriverError> {
            let (dir, mut child) = self.running.lock().await.remove(&id).unwrap();
            match (signal, all) {
                ("TERM", false) => Ended::Halt.write(&dir)?,
                ("KILL", true) => {}
                other => panic!("{other:?}"),
            }
            child.kill().await?;
            Ok(())
        }

        async fn build_rootfs(&self, _: Uuid, _: &RootfsRequest) -> Result<(), DriverError> {
            unreachable!("covered by tests/container.rs")
        }
    }

    pub(crate) async fn fake(dir: &Path, units: Arc<FakeUnits>) -> ContainerHypervisor {
        let config = ContainerConfig {
            run_dir: dir.join("run"),
            state_dir: dir.join("state"),
            net: None,
            cluster_tag: None,
            sys: dir.join("sys"),
            proc: dir.join("proc"),
            crun: "crun".into(),
            lxcfs: dir.join("lxcfs"),
        };
        ContainerHypervisor::with_units(config, units)
            .await
            .unwrap()
    }

    /// 이름표가 `label`인 ext4 볼륨의 앞부분
    pub(crate) fn root(dir: &Path, label: &str) -> PathBuf {
        let mut image = vec![0u8; 4096];
        image[1024 + 0x38..][..2].copy_from_slice(&[0x53, 0xef]);
        image[1024 + 0x78..][..label.len()].copy_from_slice(label.as_bytes());
        let path = dir.join(format!("root-{label}.raw"));
        std::fs::write(&path, image).unwrap();
        path
    }

    fn spec(root: &Path) -> VmRuntimeSpec {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::now_v7(), "name": "c", "cpu": { "cores": 2 }, "memory_mib": 256,
            "firmware": "uefi", "machine": "virt", "nics": [], "container": {},
            "disks": [{ "path": root, "format": "raw", "bus": "virtio-blk", "boot_order": null }],
        }))
        .unwrap()
    }

    /// 지킴이의 cgroup을 흉내 낸다.
    fn cgroup(dir: &Path, hv: &ContainerHypervisor, id: Uuid, files: &[(&str, &str)]) -> PathBuf {
        let pid = hv.inspect(id).unwrap().pid;
        let proc = dir.join(format!("proc/{pid}"));
        std::fs::create_dir_all(&proc).unwrap();
        std::fs::write(proc.join("cgroup"), "0::/system.slice/x.service/mon\n").unwrap();
        let cgroup = dir.join("sys/fs/cgroup/system.slice/x.service/ct");
        std::fs::create_dir_all(&cgroup).unwrap();
        for (name, text) in files {
            std::fs::write(cgroup.join(name), text).unwrap();
        }
        cgroup
    }

    #[tokio::test]
    async fn only_a_finished_root_starts() {
        let dir = tempfile::tempdir().unwrap();
        let units = Arc::new(FakeUnits::default());
        let hv = fake(dir.path(), units.clone()).await;
        let empty = dir.path().join("empty.raw");
        std::fs::write(&empty, "").unwrap();
        for bad in [root(dir.path(), ""), root(dir.path(), "opl-rootfs2"), empty] {
            let e = hv.start(&spec(&bad)).await.unwrap_err();
            assert!(e.to_string().contains("rootfs is not finished"), "{e}");
        }
        assert!(units.started().is_empty());
        assert!(hv.list().unwrap().is_empty());
    }

    #[tokio::test]
    async fn starting_twice_is_starting_once() {
        let dir = tempfile::tempdir().unwrap();
        let units = Arc::new(FakeUnits::default());
        let hv = fake(dir.path(), units.clone()).await;
        let vm = spec(&root(dir.path(), "opl-rootfs"));
        hv.start(&vm).await.unwrap();
        hv.start(&vm).await.unwrap();
        assert_eq!(units.started(), [vm.id]);
        // 데몬이 다시 떠도 이어서 다루고, 강제로 끈 것은 죽은 것으로 보지 않는다.
        drop(hv);
        let next = fake(dir.path(), units.clone()).await;
        let mut events = next.subscribe();
        assert_eq!(next.list().unwrap().len(), 1);
        next.stop(vm.id, StopMode::Force).await.unwrap();
        assert!(next.inspect(vm.id).is_none() && !next.has(vm.id));
        let stopped = EventKind::Stopped {
            guest_initiated: false,
        };
        assert_eq!(events.recv().await.unwrap().kind, stopped);
        next.stop(vm.id, StopMode::Force).await.unwrap();
        // 켤 때마다 앞 기록을 `.1`로 남긴다.
        next.start(&vm).await.unwrap();
        assert_eq!(units.started(), [vm.id, vm.id]);
    }

    /// 버린 드라이버는 끝난 컨테이너를 건드리지 않는다(다음 드라이버의 몫이다).
    #[tokio::test]
    async fn a_dropped_driver_stops_watching() {
        let dir = tempfile::tempdir().unwrap();
        let units = Arc::new(FakeUnits::default());
        let hv = fake(dir.path(), units.clone()).await;
        let vm = spec(&root(dir.path(), "opl-rootfs"));
        hv.start(&vm).await.unwrap();
        let runtime = hv.inner.dir(vm.id);
        drop(hv);
        units.signal(vm.id, "TERM", false).await.unwrap();
        tokio::time::sleep(WATCH_EVERY * 3).await;
        assert_eq!(Ended::read(&runtime), Some(Ended::Halt));
    }

    /// 데몬이 없는 동안 스스로 껐으면 다음 데몬이 그 까닭을 알린다. 알리기 전에는 없는 것으로 보이지 않아 다시 켜지지 않는다.
    #[tokio::test]
    async fn a_halt_without_a_daemon_is_still_reported() {
        let dir = tempfile::tempdir().unwrap();
        let units = Arc::new(FakeUnits::default());
        let hv = fake(dir.path(), units.clone()).await;
        let vm = spec(&root(dir.path(), "opl-rootfs"));
        hv.start(&vm).await.unwrap();
        drop(hv);
        units.signal(vm.id, "TERM", false).await.unwrap();
        let next = fake(dir.path(), units.clone()).await;
        let status = next.inspect(vm.id).map(|s| s.status);
        assert!(matches!(status, Some(RuntimeStatus::Busy(_))), "{status:?}");
        let mut events = next.subscribe();
        let event = tokio::time::timeout(REPORT_AFTER * 2, events.recv()).await;
        let halted = EventKind::Stopped {
            guest_initiated: true,
        };
        assert_eq!(event.unwrap().unwrap().kind, halted);
        assert!(next.inspect(vm.id).is_none() && !next.has(vm.id));
    }

    #[tokio::test]
    async fn a_failed_start_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let units = Arc::new(FakeUnits {
            fail: Some("no bridge"),
            ..Default::default()
        });
        let hv = fake(dir.path(), units).await;
        let vm = spec(&root(dir.path(), "opl-rootfs"));
        let e = hv.start(&vm).await.unwrap_err();
        assert!(e.to_string().contains("no bridge"));
        assert!(!hv.has(vm.id));
    }

    /// 같은 노드의 컨테이너끼리 UID를 나눠 쓰지 않는다.
    #[tokio::test]
    async fn containers_on_a_node_share_no_ids() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sys/fs/selinux")).unwrap();
        std::fs::write(dir.path().join("sys/fs/selinux/enforce"), "1").unwrap();
        let hv = fake(dir.path(), Arc::default()).await;
        let root = root(dir.path(), "opl-rootfs");
        let mut seen = Vec::new();
        for _ in 0..3 {
            let vm = spec(&root);
            hv.start(&vm).await.unwrap();
            let launch = hv.inner.read_launch(vm.id).unwrap();
            assert!(launch.categories.is_some());
            seen.push((launch.uid_base, launch.categories));
        }
        for (i, a) in seen.iter().enumerate() {
            for b in &seen[i + 1..] {
                assert!(a.0.abs_diff(b.0) >= 65536 && a.1 != b.1);
            }
        }
    }

    #[tokio::test]
    async fn cpu_and_memory_change_while_running() {
        let dir = tempfile::tempdir().unwrap();
        let hv = fake(dir.path(), Arc::default()).await;
        let vm = spec(&root(dir.path(), "opl-rootfs"));
        hv.start(&vm).await.unwrap();
        let mib = |n: u64| (n << 20).to_string();
        let group = cgroup(
            dir.path(),
            &hv,
            vm.id,
            &[
                ("memory.current", &mib(500)),
                (
                    "memory.stat",
                    &format!("anon 1\ninactive_file {}\n", mib(200)),
                ),
                ("cpuset.cpus", "0-3\n"),
            ],
        );
        let read = |name: &str| std::fs::read_to_string(group.join(name)).unwrap();
        assert_eq!(hv.set_vcpus(vm.id, 3).unwrap().reached, 3);
        assert_eq!(read("cpu.max"), "300000 100000");
        assert_eq!(hv.set_memory(vm.id, 256).unwrap(), 256);
        assert_eq!(read("memory.max"), mib(512));
        // 300MiB를 쓰고 있어 256MiB로는 줄지 않는다.
        assert_eq!(hv.set_memory(vm.id, 0).unwrap(), 256);
        assert_eq!(read("memory.max"), mib(512));
        assert_eq!(hv.set_memory(vm.id, 128).unwrap(), 128);
        let pin = RuntimePinning {
            emulator: "0-1".parse().unwrap(),
            vcpus: vec!["2".parse().unwrap(), "3".parse().unwrap()],
            slots_per_socket: 2,
            scope: None,
        };
        assert_eq!(hv.repin(vm.id, &pin).unwrap(), 1);
        assert_eq!(read("cpuset.cpus"), "2-3");
        assert_eq!(hv.repin(vm.id, &pin).unwrap(), 0);
        // 안에서 다시 켜도 그대로다.
        let launch = hv.inner.read_launch(vm.id).unwrap();
        assert_eq!((launch.vcpus, launch.memory_mib), (3, 384));
        assert_eq!(launch.cpus, Some("2-3".parse().unwrap()));
        assert_eq!(launch.spec.memory_mib, 256);
    }

    #[tokio::test]
    async fn disk_counters_are_those_of_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let hv = fake(dir.path(), Arc::default()).await;
        let vm = spec(&root(dir.path(), "opl-rootfs"));
        hv.start(&vm).await.unwrap();
        let stats = "7:1 rbytes=9 wbytes=9 rios=9 wios=9 dbytes=0 dios=0\n7:10 rbytes=1 wbytes=2 rios=3 wios=4 dbytes=0 dios=0\n";
        cgroup(dir.path(), &hv, vm.id, &[("io.stat", stats)]);
        let pid = hv.inspect(vm.id).unwrap().pid;
        let mounted = hv.inner.dir(vm.id).join("root");
        let mounts = format!(
            "20 1 7:1 / / rw - ext4 /dev/loop1 rw\n30 20 7:10 / {} rw,nodev - ext4 /dev/loop10 rw\n",
            mounted.display()
        );
        std::fs::write(dir.path().join(format!("proc/{pid}/mountinfo")), mounts).unwrap();
        let got = hv.disk_stats(vm.id).unwrap();
        assert_eq!((got.rd_bytes, got.wr_bytes), (1, 2));
        assert_eq!((got.rd_operations, got.wr_operations), (3, 4));
    }
}
