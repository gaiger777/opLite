//! 노드의 USB 에이전트(계획 187 §2·§4). 두 자리를 함께 맡는다.
//!
//! - VM의 노드: 켜진 VM의 `spec.usb`마다 QEMU의 `usb-redir`와 장치 노드의 중계를 잇고, 끊기면 다시 잇고, 모습을 `VmStatus.usb`에
//!   쓴다.
//! - 장치의 노드([`UsbDesk`]): 다른 노드의 요청을 자기가 읽은 VM 기록으로 확인해 중계를 열고, 쓰는 VM이 없는 중계를 끈다.
//!
//! 실시간 마이그레이션 동안([`UsbMove`]) 원본은 이 VM의 USB를 건드리지 않고, 대상은 받는 QEMU에 같은 자리를 달고 중계에 다음
//! 연결로 걸어 둔다([`UsbAgent::receive`]).

use std::collections::{HashMap, HashSet};
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_driver::usb_relay::{Reply, Request};
use orbivisor_driver::{DriverError, Hypervisor, SwitchoverHook};
use orbivisor_peer::Peers;
use orbivisor_peer::usb::{UsbDesk, UsbLink, UsbOpen, UsbSwitch};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::usb::{UsbDevice, UsbState, VmUsb, VmUsbStatus};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use tokio::net::UnixStream;
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

/// 맞추는 간격
const TICK: Duration = Duration::from_secs(3);
/// 다른 노드의 장치를 여는 상한(그 노드가 중계를 띄우는 시간까지)
const OPEN_MAX: Duration = Duration::from_secs(12);
/// 전환 때 장치의 흐름을 멈추는 상한. 게스트가 멈춰 있으므로 짧게 둔다. 넘으면 장치가 게스트에서 한 번 다시 붙을 수 있다.
const HOLD_MAX: Duration = Duration::from_secs(1);

/// 이 노드에 꽂힌 장치의 중계를 다루는 손
#[async_trait::async_trait]
pub trait UsbHost: Send + Sync {
    /// `want`의 중계를 켜고(돌고 있으면 그대로) 꽂힌 포트를 준다.
    async fn start(&self, want: &VmUsb) -> Result<String, String>;
    async fn stop(&self, port: &str);
    /// 중계가 있는 포트
    fn relays(&self) -> Vec<String>;
    async fn ask(
        &self,
        port: &str,
        request: Request,
        client: Option<OwnedFd>,
    ) -> Result<Reply, String>;
}

pub struct UsbAgent {
    cluster: Arc<Cluster>,
    hv: Arc<dyn Hypervisor>,
    peers: Arc<Peers>,
    host: Arc<dyn UsbHost>,
    me: Uuid,
    /// 다른 노드의 장치를 잇는 연결. 잠근 동안 그 VM들의 USB를 바꾼다.
    links: tokio::sync::Mutex<HashMap<(Uuid, u8), Link>>,
    /// 옮기는 중인 VM
    moving: Mutex<HashSet<Uuid>>,
}

struct Link {
    want: VmUsb,
    link: UsbLink,
}

/// 옮기는 중인 VM의 USB. 버리면 에이전트가 다시 맡는다.
pub struct UsbMove {
    agent: Arc<UsbAgent>,
    vm: Uuid,
    slots: Vec<u8>,
    wants: Vec<(u8, VmUsb)>,
}

fn owner(vm: Uuid, slot: u8) -> String {
    format!("{vm}/{slot}")
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl UsbAgent {
    pub fn new(
        cluster: Arc<Cluster>,
        hv: Arc<dyn Hypervisor>,
        peers: Arc<Peers>,
        host: Arc<dyn UsbHost>,
    ) -> Arc<Self> {
        let me = cluster.id().0;
        Arc::new(Self {
            cluster,
            hv,
            peers,
            host,
            me,
            links: Default::default(),
            moving: Default::default(),
        })
    }

    pub async fn run(self: Arc<Self>, mut stop: oneshot::Receiver<()>) {
        loop {
            tokio::select! {
                _ = &mut stop => return,
                () = self.tick() => {}
            }
            tokio::select! {
                _ = &mut stop => return,
                () = tokio::time::sleep(TICK) => {}
            }
        }
    }

    pub async fn tick(&self) {
        let vms = match self.cluster.list::<VmSpec>() {
            Ok((_, vms)) => vms,
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the VMs to connect USB devices");
                return;
            }
        };
        for vm in vms.iter().filter(|v| self.runs_here(v)) {
            self.sync(vm).await;
        }
        // 떠난 VM의 연결은 양쪽이 닫힌 뒤에 버린다: 먼저 버리면 QEMU가 마지막에 보낸 것이 장치에 닿지 않는다.
        self.links.lock().await.retain(|_, l| !l.link.is_closed());
        self.stop_unused(&vms).await;
    }

    fn runs_here(&self, vm: &Vm) -> bool {
        vm.spec.node == Some(self.me)
            && vm.status.phase == VmPhase::Running
            && vm.status.migration.is_none()
            && vm.spec.container.is_none()
            && !(vm.spec.usb.is_empty() && vm.status.usb.is_empty())
    }

    /// 켜진 VM 하나의 자리를 스펙에 맞추고 모습을 쓴다.
    async fn sync(&self, vm: &Vm) {
        let mut links = self.links.lock().await;
        if self.moving.lock().unwrap().contains(&vm.id) {
            return;
        }
        let present = match self.hv.usb_slots(vm.id).await {
            Ok(p) => p,
            Err(e) => {
                tracing::debug!(vm = %vm.name, error = %e, "cannot read the USB devices of the VM");
                return;
            }
        };
        let mut status = Vec::new();
        for (slot, want) in (0u8..).zip(&vm.spec.usb) {
            let s = self
                .connect(&mut links, vm.id, slot, want, present.contains(&slot))
                .await;
            if let Some(why) = &s.reason
                && vm.status.usb.get(usize::from(slot)) != Some(&s)
            {
                tracing::warn!(vm = %vm.name, slot, reason = %why, "a USB device is not connected");
            }
            status.push(s);
        }
        let extra = |s: &u8| usize::from(*s) >= vm.spec.usb.len();
        for slot in present.into_iter().filter(extra) {
            links.remove(&(vm.id, slot));
            let why = match self.hv.detach_usb(vm.id, slot).await {
                Ok(true) => continue,
                Ok(false) => "the guest has not released the device".into(),
                Err(e) => text(e),
            };
            status.push(VmUsbStatus {
                state: UsbState::Waiting,
                reason: Some(why),
            });
        }
        drop(links);
        if status != vm.status.usb {
            self.write(vm.id, status).await;
        }
    }

    async fn write(&self, id: Uuid, usb: Vec<VmUsbStatus>) {
        let Ok(Some(vm)) = self.cluster.get::<VmSpec>(id) else {
            return;
        };
        if !self.runs_here(&vm) && vm.status.phase != VmPhase::Running {
            return;
        }
        let mut status = vm.status.clone();
        status.usb = usb;
        // 그새 바뀌었으면 다음 차례에 다시 쓴다.
        if let Err(e) = (self.cluster)
            .update_status_checked::<VmSpec>(id, vm.revision, &status)
            .await
        {
            tracing::debug!(vm = %vm.name, error = %e, "cannot record the USB devices of the VM");
        }
    }

    /// 자리 하나. 이어져 있으면 그대로 두고, 아니면 장치가 있을 때만 새로 잇는다.
    async fn connect(
        &self,
        links: &mut HashMap<(Uuid, u8), Link>,
        vm: Uuid,
        slot: u8,
        want: &VmUsb,
        present: bool,
    ) -> VmUsbStatus {
        let connected = VmUsbStatus {
            state: UsbState::Connected,
            reason: None,
        };
        let not = |state, why: String| VmUsbStatus {
            state,
            reason: Some(why),
        };
        let node = match self.cluster.get::<NodeSpec>(want.node) {
            Ok(n) => n,
            Err(e) => return not(UsbState::Waiting, text(e)),
        };
        let device = node.as_ref().and_then(|n| want.find(&n.status.usb));
        if present && self.linked(links, vm, slot, want, device).await {
            return connected;
        }
        links.remove(&(vm, slot));
        let Some(node) = &node else {
            return not(UsbState::Missing, "the node was removed".into());
        };
        if want.node != self.me && !node.status.online {
            return not(
                UsbState::Missing,
                format!("node {:?} is offline", node.name),
            );
        }
        let Some(device) = device else {
            let why = format!("the device is not plugged in to node {:?}", node.name);
            return not(UsbState::Missing, why);
        };
        if let Some(b) = device.blocked {
            return not(UsbState::Waiting, text(b));
        }
        let fd = match self.hv.attach_usb(vm, slot).await {
            Ok(fd) => fd,
            Err(e) => return not(UsbState::Waiting, text(e)),
        };
        match self.join(links, vm, slot, want, false, fd).await {
            Ok(()) => connected,
            Err(e) => {
                let _ = self.hv.detach_usb(vm, slot).await;
                not(UsbState::Waiting, e)
            }
        }
    }

    /// 이 자리의 연결이 `want`의 것이고 살아 있는지
    async fn linked(
        &self,
        links: &HashMap<(Uuid, u8), Link>,
        vm: Uuid,
        slot: u8,
        want: &VmUsb,
        device: Option<&UsbDevice>,
    ) -> bool {
        if want.node != self.me {
            return (links.get(&(vm, slot)))
                .is_some_and(|l| l.want == *want && !l.link.is_closed());
        }
        let Some(device) = device else { return false };
        // 데몬이 다시 떠도 이어져 있다: 중계에 묻는다.
        match self.host.ask(&device.port, Request::Status, None).await {
            Ok(r) => r.owner == Some(owner(vm, slot)),
            Err(_) => false,
        }
    }

    /// QEMU의 연결 `fd`를 장치에 잇는다.
    async fn join(
        &self,
        links: &mut HashMap<(Uuid, u8), Link>,
        vm: Uuid,
        slot: u8,
        want: &VmUsb,
        next: bool,
        fd: OwnedFd,
    ) -> Result<(), String> {
        if want.node == self.me {
            return self.open_here(vm, slot, want, next, fd).await;
        }
        let addr = self.addr(want.node)?;
        let qemu = std::os::unix::net::UnixStream::from(fd);
        qemu.set_nonblocking(true).map_err(text)?;
        let qemu = UnixStream::from_std(qemu).map_err(text)?;
        let open = UsbOpen { vm, slot, next };
        let open = self.peers.usb_open(NodeId(want.node), &addr, &open, qemu);
        let link = timeout(OPEN_MAX, open)
            .await
            .map_err(|_| "the node of the device does not answer")?
            .map_err(|e| e.message().to_string())?;
        let want = want.clone();
        links.insert((vm, slot), Link { want, link });
        Ok(())
    }

    async fn open_here(
        &self,
        vm: Uuid,
        slot: u8,
        want: &VmUsb,
        next: bool,
        fd: OwnedFd,
    ) -> Result<(), String> {
        let port = self.host.start(want).await?;
        let owner = owner(vm, slot);
        let attach = Request::Attach { next, owner };
        self.host.ask(&port, attach, Some(fd)).await.map(drop)
    }

    fn addr(&self, node: Uuid) -> Result<String, String> {
        let members = self.cluster.members();
        let addr = members.addr(NodeId(node)).map(str::to_string);
        addr.ok_or_else(|| "the node of the device is not a member".into())
    }

    /// 이 노드의 장치를 쓰는 켜진 VM이 없는 중계를 끈다(장치는 노드의 드라이버로 돌아간다).
    async fn stop_unused(&self, vms: &[Vm]) {
        let relays = self.host.relays();
        if relays.is_empty() {
            return;
        }
        let Ok(Some(node)) = self.cluster.get::<NodeSpec>(self.me) else {
            return;
        };
        let wanted: Vec<Option<&UsbDevice>> = (vms.iter())
            .filter(|v| v.spec.power == PowerState::Running)
            .flat_map(|v| &v.spec.usb)
            .filter(|u| u.node == self.me)
            .map(|u| u.find(&node.status.usb))
            .collect();
        for port in relays {
            // 목록에서 못 찾은 장치는 막 꽂은 것일 수 있어 그동안은 아무것도 끄지 않는다.
            let used = |d: &Option<&UsbDevice>| d.is_none_or(|d| d.port == port);
            if !wanted.iter().any(used) {
                self.host.stop(&port).await;
            }
        }
    }

    /// 실시간 마이그레이션의 원본: 끝날 때까지 이 VM의 USB를 그대로 둔다.
    pub async fn begin_move(self: &Arc<Self>, id: Uuid) -> Result<UsbMove, String> {
        let _links = self.links.lock().await;
        let vm = self.cluster.get::<VmSpec>(id).map_err(text)?;
        let vm = vm.ok_or("VM was deleted")?;
        let slots = match self.hv.usb_slots(id).await {
            Ok(s) => s,
            Err(DriverError::NotRunning(_)) => Vec::new(),
            Err(e) => return Err(format!("cannot read the USB devices of the VM: {e}")),
        };
        let wants = (0u8..).zip(vm.spec.usb);
        let wants = wants.filter(|(s, _)| slots.contains(s)).collect();
        self.moving.lock().unwrap().insert(id);
        Ok(UsbMove {
            agent: self.clone(),
            vm: id,
            slots,
            wants,
        })
    }

    /// 실시간 마이그레이션의 대상: 받는 QEMU에 원본과 같은 자리를 달고, 장치에 다음 연결로 걸어 둔다. 장치에 닿지 못하면 자리만
    /// 달아 두고, 확정된 뒤 에이전트가 새로 잇는다.
    pub async fn receive(&self, vm: &Vm, slots: &[u8]) -> Result<(), String> {
        let mut links = self.links.lock().await;
        for &slot in slots {
            let fd = (self.hv.attach_usb(vm.id, slot).await)
                .map_err(|e| format!("cannot add the USB device in slot {slot}: {e}"))?;
            let Some(want) = vm.spec.usb.get(usize::from(slot)) else {
                continue;
            };
            if let Err(e) = self.join(&mut links, vm.id, slot, want, true, fd).await {
                tracing::warn!(vm = %vm.name, slot, error = %e, "cannot reach the USB device; it will reconnect after the migration");
            }
        }
        Ok(())
    }

    /// 전환 직전에 장치 → 원본을 멈추고 원본 QEMU가 다 읽기를 기다리거나(`hold`), 멈춤을 푼다.
    async fn switch(&self, vm: Uuid, slot: u8, want: &VmUsb, hold: bool) -> Result<(), String> {
        if want.node == self.me {
            return self.switch_here(want, hold).await.map(drop);
        }
        let (node, addr) = (NodeId(want.node), self.addr(want.node)?);
        let req = UsbSwitch { vm, slot, hold };
        let sent = (self.peers.usb_switch(node, &addr, &req, HOLD_MAX).await)
            .map_err(|e| e.message().to_string())?;
        if !hold {
            return Ok(());
        }
        let links = self.links.lock().await;
        let link = links
            .get(&(vm, slot))
            .ok_or("the device is not connected")?;
        match link.link.settled(sent, HOLD_MAX).await {
            true => Ok(()),
            false => Err("the VM does not read from the USB device".into()),
        }
    }

    async fn switch_here(&self, want: &VmUsb, hold: bool) -> Result<u64, String> {
        let node = self.cluster.get::<NodeSpec>(self.me).map_err(text)?;
        let node = node.ok_or("this node has no record")?;
        let device = want.find(&node.status.usb);
        let port = &device.ok_or("the device is not plugged in")?.port;
        let request = if hold {
            Request::Hold
        } else {
            Request::Release
        };
        self.host.ask(port, request, None).await.map(|r| r.sent)
    }

    /// 이 노드의 장치를 쓰게 할지: 요청의 VM 기록에 이 노드의 장치가 적혀 있고, 부른 노드가 그 VM을 돌리거나(`next`면 받는) 노드다.
    fn permitted(&self, node: Uuid, id: Uuid, slot: u8, next: bool) -> Result<VmUsb, String> {
        let vm = self.cluster.get::<VmSpec>(id).map_err(text)?;
        let vm = vm.filter(|v| v.spec.power == PowerState::Running);
        let vm = vm.ok_or("the VM is not running")?;
        let holder = if next {
            vm.status.migration.as_ref().map(|m| m.node)
        } else {
            vm.spec.node
        };
        if holder != Some(node) {
            return Err("the VM is not on this node".into());
        }
        let want = vm.spec.usb.get(usize::from(slot));
        let want = want.filter(|u| u.node == self.me);
        want.cloned()
            .ok_or_else(|| "the VM does not use this device".into())
    }
}

#[async_trait::async_trait]
impl UsbDesk for UsbAgent {
    async fn open(&self, node: Uuid, req: &UsbOpen) -> Result<UnixStream, String> {
        let want = self.permitted(node, req.vm, req.slot, req.next)?;
        let (near, far) = std::os::unix::net::UnixStream::pair().map_err(text)?;
        self.open_here(req.vm, req.slot, &want, req.next, far.into())
            .await?;
        near.set_nonblocking(true).map_err(text)?;
        UnixStream::from_std(near).map_err(text)
    }

    async fn switch(&self, node: Uuid, req: &UsbSwitch) -> Result<u64, String> {
        let want = self.permitted(node, req.vm, req.slot, false)?;
        self.switch_here(&want, req.hold).await
    }
}

impl UsbMove {
    /// 원본 QEMU에 붙은 자리(대상도 같은 자리를 달아야 한다)
    pub fn slots(&self) -> Vec<u8> {
        self.slots.clone()
    }

    /// 전환 직전에 부를 것. 이어진 장치가 없으면 없다.
    pub fn hook(&self) -> Option<SwitchoverHook> {
        if self.wants.is_empty() {
            return None;
        }
        let (agent, vm, wants) = (self.agent.clone(), self.vm, self.wants.clone());
        Some(SwitchoverHook(Arc::new(move || {
            let (agent, wants) = (agent.clone(), wants.clone());
            Box::pin(async move {
                let all = wants.iter().map(|(slot, want)| {
                    let hold = timeout(HOLD_MAX, agent.switch(vm, *slot, want, true));
                    async move {
                        let r = hold.await.unwrap_or_else(|_| Err("timed out".into()));
                        if let Err(e) = r {
                            tracing::warn!(%vm, slot, error = %e, "cannot pause the USB device; it may reconnect in the guest");
                        }
                    }
                });
                futures_util::future::join_all(all).await;
            })
        })))
    }

    /// 마이그레이션이 실패했다: 멈춘 흐름을 다시 잇는다. 닿지 않으면 중계가 스스로 푼다.
    pub async fn release(&self) {
        for (slot, want) in &self.wants {
            let _ = timeout(HOLD_MAX, self.agent.switch(self.vm, *slot, want, false)).await;
        }
    }
}

impl Drop for UsbMove {
    fn drop(&mut self) {
        self.agent.moving.lock().unwrap().remove(&self.vm);
    }
}

/// 진짜 노드: systemd 유닛([`orbivisor_driver::usb_unit`])
pub struct UnitUsbHost {
    /// 중계로 뜰 실행 파일(이 데몬)
    pub daemon: std::path::PathBuf,
}

#[async_trait::async_trait]
impl UsbHost for UnitUsbHost {
    async fn start(&self, want: &VmUsb) -> Result<String, String> {
        orbivisor_driver::usb_unit::start(&self.daemon, want).await
    }

    async fn stop(&self, port: &str) {
        orbivisor_driver::usb_unit::stop(port).await;
    }

    fn relays(&self) -> Vec<String> {
        orbivisor_driver::usb_unit::list()
    }

    async fn ask(
        &self,
        port: &str,
        request: Request,
        client: Option<OwnedFd>,
    ) -> Result<Reply, String> {
        let control = orbivisor_driver::usb_unit::control(port);
        (orbivisor_driver::usb_relay::ask(&control, request, client).await).map_err(text)
    }
}
