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
use orbivisor_driver::usb_relay::{QemuEnd, Reply, Request, handover};
use orbivisor_driver::{DriverError, Hypervisor, SwitchoverHook, UsbEnds};
use orbivisor_peer::Peers;
use orbivisor_peer::usb::{UsbDesk, UsbLink, UsbOpen, UsbStep, UsbSwitch};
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
/// 전환 때 장치의 흐름을 넘겨주는 상한. 게스트가 멈춰 있으므로 짧게 둔다. 넘으면 장치가 게스트에서 한 번 다시 붙는다.
const HOLD_MAX: Duration = Duration::from_secs(1);
/// 뗀 장치를 게스트가 아직 쥐고 있는 까닭
const HELD: &str = "the guest has not released the device";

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
    /// 이 데몬이 이은 자리. 잠근 동안 그 VM들의 USB를 바꾼다.
    links: tokio::sync::Mutex<Links>,
    /// 옮기는 중인 VM
    moving: Mutex<HashSet<Uuid>>,
}

/// VM과 `spec.usb`의 순번
type Seat = (Uuid, u8);
type Links = HashMap<Seat, Arc<Link>>;

struct Link {
    want: VmUsb,
    /// 장치가 다른 노드에 있으면 그 연결
    remote: Option<UsbLink>,
    /// QEMU 쪽 소켓의 사본
    end: Mutex<Option<QemuEnd>>,
}

impl Link {
    fn closed(&self) -> bool {
        self.remote.as_ref().is_some_and(UsbLink::is_closed)
    }
}

/// 옮기는 중인 VM의 USB. 버리면 에이전트가 다시 맡는다.
pub struct UsbMove {
    agent: Arc<UsbAgent>,
    vm: Uuid,
    slots: Vec<u8>,
    wants: Vec<Moving>,
}

#[derive(Clone)]
struct Moving {
    slot: u8,
    want: VmUsb,
    /// 데몬이 다시 뜬 뒤면 없다(이 노드의 장치는 그래도 이어져 있다).
    link: Option<Arc<Link>>,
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
        // 이어 준 VM은 목록이 비었어도 본다: 잇는 동안 장치를 모두 지웠을 수 있다.
        let linked: HashSet<Uuid> = self.links.lock().await.keys().map(|(vm, _)| *vm).collect();
        let used =
            |v: &Vm| !v.spec.usb.is_empty() || !v.status.usb.is_empty() || linked.contains(&v.id);
        for vm in vms.iter().filter(|v| self.runs_here(v) && used(v)) {
            self.sync(vm).await;
        }
        self.drop_links().await;
        self.stop_unused().await;
    }

    /// QEMU가 없어진 자리의 소켓 사본을 버린다(그래야 중계가 QEMU가 닫은 것을 안다). 다른 노드로 가는 연결은 양쪽이 닫힌 뒤에
    /// 버린다: 먼저 버리면 QEMU가 마지막에 보낸 것이 장치에 닿지 않는다.
    async fn drop_links(&self) {
        let mut links = self.links.lock().await;
        let mut gone = HashSet::new();
        for (vm, slot) in links.keys() {
            let there = self.hv.usb_slots(*vm).await;
            if !there.is_ok_and(|s| s.contains(slot)) {
                gone.insert((*vm, *slot));
            }
        }
        links.retain(|at, l| {
            if gone.contains(at) {
                l.end.lock().unwrap().take();
                return l.remote.is_some() && !l.closed();
            }
            !l.closed()
        });
    }

    fn runs_here(&self, vm: &Vm) -> bool {
        vm.spec.node == Some(self.me)
            && vm.status.phase == VmPhase::Running
            && vm.status.migration.is_none()
            && vm.spec.container.is_none()
    }

    /// 켜진 VM 하나의 자리를 스펙에 맞추고 모습을 쓴다.
    async fn sync(&self, vm: &Vm) {
        let mut links = self.links.lock().await;
        if self.moving.lock().unwrap().contains(&vm.id) {
            return;
        }
        // 앞 VM을 잇는 동안 바뀌었을 수 있다.
        let Ok(Some(vm)) = self.cluster.get::<VmSpec>(vm.id) else {
            return;
        };
        if !self.runs_here(&vm) {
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
                Ok(false) => HELD.into(),
                Err(e) => text(e),
            };
            status.push(VmUsbStatus {
                state: UsbState::Waiting,
                reason: Some(why),
            });
        }
        drop(links);
        if status != vm.status.usb {
            self.write(&vm, status).await;
        }
    }

    /// `of`의 목록으로 셈한 모습을 쓴다. 그새 목록이 바뀌었으면 쓰지 않는다: 순번이 다른 장치를 가리킨다.
    async fn write(&self, of: &Vm, usb: Vec<VmUsbStatus>) {
        let id = of.id;
        let Ok(Some(vm)) = self.cluster.get::<VmSpec>(id) else {
            return;
        };
        if vm.spec.node != Some(self.me)
            || vm.status.phase != VmPhase::Running
            || vm.spec.usb != of.spec.usb
        {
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
        links: &mut Links,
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
        let plugged = node.as_ref().map_or(&[][..], |n| &n.status.usb);
        if present && self.linked(links, vm, slot, want, plugged).await {
            return connected;
        }
        let device = want.find(plugged);
        links.remove(&(vm, slot));
        let unusable = match (&node, device) {
            (None, _) => Some(not(UsbState::Missing, "the node was removed".into())),
            (Some(n), _) if want.node != self.me && !n.status.online => {
                Some(not(UsbState::Missing, "the node is offline".into()))
            }
            (_, None) => Some(not(
                UsbState::Missing,
                "the device is not plugged in".into(),
            )),
            (_, Some(d)) => d.blocked.map(|b| not(UsbState::Waiting, text(b))),
        };
        if let Some(status) = unusable {
            // 목록에서 앞 장치를 지워 이 자리로 당겨졌으면 지운 장치가 아직 게스트에 있다.
            if !present {
                return status;
            }
            return match self.hv.detach_usb(vm, slot).await {
                Ok(true) => status,
                Ok(false) => not(UsbState::Waiting, HELD.into()),
                Err(e) => not(UsbState::Waiting, text(e)),
            };
        }
        let ends = match self.hv.attach_usb(vm, slot).await {
            Ok(e) => e,
            Err(e) => return not(UsbState::Waiting, text(e)),
        };
        match self.join(links, vm, slot, want, false, ends).await {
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
        links: &Links,
        vm: Uuid,
        slot: u8,
        want: &VmUsb,
        plugged: &[UsbDevice],
    ) -> bool {
        if want.node != self.me {
            return (links.get(&(vm, slot))).is_some_and(|l| l.want == *want && !l.closed());
        }
        // 데몬이 다시 떠도 이어져 있다: 중계에 묻는다. 같은 장치를 하나 더 꽂았어도 쓰던 것은 이 자리의 것이다.
        for device in plugged.iter().filter(|d| want.matches(d)) {
            let r = self.host.ask(&device.port, Request::Status, None).await;
            if r.is_ok_and(|r| r.owner == Some(owner(vm, slot))) {
                return true;
            }
        }
        false
    }

    /// QEMU의 연결을 장치에 잇는다.
    async fn join(
        &self,
        links: &mut Links,
        vm: Uuid,
        slot: u8,
        want: &VmUsb,
        next: bool,
        ends: UsbEnds,
    ) -> Result<(), String> {
        let remote = if want.node == self.me {
            self.open_here(vm, slot, want, next, ends.relay).await?;
            None
        } else {
            Some(self.open_there(vm, slot, want, next, ends.relay).await?)
        };
        let link = Link {
            want: want.clone(),
            remote,
            end: Mutex::new(Some(QemuEnd::new(ends.qemu))),
        };
        links.insert((vm, slot), Arc::new(link));
        Ok(())
    }

    async fn open_there(
        &self,
        vm: Uuid,
        slot: u8,
        want: &VmUsb,
        next: bool,
        fd: OwnedFd,
    ) -> Result<UsbLink, String> {
        let addr = self.addr(want.node)?;
        let qemu = std::os::unix::net::UnixStream::from(fd);
        qemu.set_nonblocking(true).map_err(text)?;
        let qemu = UnixStream::from_std(qemu).map_err(text)?;
        let open = UsbOpen { vm, slot, next };
        let open = self.peers.usb_open(NodeId(want.node), &addr, &open, qemu);
        timeout(OPEN_MAX, open)
            .await
            .map_err(|_| "the node of the device does not answer")?
            .map_err(|e| e.message().to_string())
    }

    async fn open_here(
        &self,
        vm: Uuid,
        slot: u8,
        want: &VmUsb,
        next: bool,
        fd: OwnedFd,
    ) -> Result<(), String> {
        self.first_claim(vm, slot, want)?;
        let port = self.host.start(want).await?;
        let owner = owner(vm, slot);
        let attach = Request::Attach { next, owner };
        self.host.ask(&port, attach, Some(fd)).await.map(drop)
    }

    /// 켜진 두 VM이 같은 장치를 일련번호와 포트로 달리 가리킬 수 있다(옮겨 꽂았을 때). 번갈아 빼앗지 않게 늘 같은 하나만 준다.
    fn first_claim(&self, vm: Uuid, slot: u8, want: &VmUsb) -> Result<(), String> {
        let node = self.cluster.get::<NodeSpec>(self.me).map_err(text)?;
        let node = node.ok_or("this node has no record")?;
        let device = want.find(&node.status.usb);
        let device = device.ok_or("the device is not plugged in")?;
        let first = (self.wanted_here()?.into_iter())
            .filter(|(_, u)| u.find(&node.status.usb) == Some(device))
            .map(|(at, _)| at)
            .min();
        match first {
            Some(at) if at != (vm, slot) => Err("another VM uses this device".into()),
            _ => Ok(()),
        }
    }

    /// 켜진 VM이 쓰는 이 노드의 장치
    fn wanted_here(&self) -> Result<Vec<(Seat, VmUsb)>, String> {
        let (_, vms) = self.cluster.list::<VmSpec>().map_err(text)?;
        let on = vms
            .into_iter()
            .filter(|v| v.spec.power == PowerState::Running);
        let all = on.flat_map(|v| {
            let slots = (0u8..).zip(v.spec.usb);
            slots.map(move |(slot, u)| ((v.id, slot), u))
        });
        Ok(all.filter(|(_, u)| u.node == self.me).collect())
    }

    fn addr(&self, node: Uuid) -> Result<String, String> {
        let members = self.cluster.members();
        let addr = members.addr(NodeId(node)).map(str::to_string);
        addr.ok_or_else(|| "the node of the device is not a member".into())
    }

    /// 이 노드의 장치를 쓰는 켜진 VM이 없는 중계를 끈다(장치는 노드의 드라이버로 돌아간다).
    async fn stop_unused(&self) {
        for port in self.host.relays() {
            // 다른 노드가 막 열었을 수 있어 중계마다 새로 읽는다.
            let Ok(Some(node)) = self.cluster.get::<NodeSpec>(self.me) else {
                return;
            };
            let Ok(wanted) = self.wanted_here() else {
                return;
            };
            let plugged = |u: &VmUsb| u.find(&node.status.usb).is_some_and(|d| d.port == port);
            if wanted.iter().any(|(_, u)| plugged(u)) {
                continue;
            }
            // 막 꽂은 장치는 아직 목록에 없다: 이어 준 자리를 그 VM이 아직 쓰면 둔다.
            let user = self.host.ask(&port, Request::Status, None).await;
            let user = user.ok().and_then(|r| r.owner);
            if !(wanted.iter()).any(|((vm, slot), _)| user == Some(owner(*vm, *slot))) {
                self.host.stop(&port).await;
            }
        }
    }

    /// 실시간 마이그레이션의 원본: 끝날 때까지 이 VM의 USB를 그대로 둔다.
    pub async fn begin_move(self: &Arc<Self>, id: Uuid) -> Result<UsbMove, String> {
        let links = self.links.lock().await;
        let vm = self.cluster.get::<VmSpec>(id).map_err(text)?;
        let vm = vm.ok_or("VM was deleted")?;
        let slots = match self.hv.usb_slots(id).await {
            Ok(s) => s,
            Err(DriverError::NotRunning(_)) => Vec::new(),
            Err(e) => return Err(format!("cannot read the USB devices of the VM: {e}")),
        };
        let wants = (0u8..).zip(vm.spec.usb);
        let wants = wants.filter(|(s, _)| slots.contains(s));
        let wants = wants.map(|(slot, want)| Moving {
            slot,
            want,
            link: links.get(&(id, slot)).cloned(),
        });
        let wants = wants.collect();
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
            let ends = (self.hv.attach_usb(vm.id, slot).await)
                .map_err(|e| format!("cannot add the USB device in slot {slot}: {e}"))?;
            let Some(want) = vm.spec.usb.get(usize::from(slot)) else {
                continue;
            };
            if let Err(e) = self.join(&mut links, vm.id, slot, want, true, ends).await {
                tracing::warn!(vm = %vm.name, slot, error = %e, "cannot reach the USB device; it will reconnect after the migration");
            }
        }
        Ok(())
    }

    /// 전환 직전, 게스트가 멈춘 때: 장치 → 원본을 멈추고, 원본 QEMU가 읽지 않은 것을 되찾아 중계에 돌려준다. 하나라도 되지 않으면
    /// 중계가 이 흐름을 대상에 잇지 않으므로 장치가 게스트에서 새로 붙는다.
    async fn hand_over(&self, vm: Uuid, m: &Moving) -> Result<(), String> {
        let remote = m.link.as_ref().and_then(|l| l.remote.as_ref());
        if remote.is_none() && m.want.node != self.me {
            return Err("the device is not connected".into());
        }
        let held = self.step(vm, m, UsbStep::Hold).await?;
        let end = (m.link.as_ref()).and_then(|l| l.end.lock().unwrap().take());
        let arrived = || remote.is_none_or(|r| r.given() == held.sent);
        let Some(mut end) = end else {
            // 데몬이 다시 떴다: 남은 것이 없을 때만 잇는다.
            while !arrived() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            if remote.map_or(held.unread, |r| !r.all_read()) {
                return Err("the VM has not read everything from the device".into());
            }
            return self.step(vm, m, UsbStep::Handover(vec![])).await.map(drop);
        };
        let tail = end.take_back(arrived).await.map_err(text)?;
        self.step(vm, m, UsbStep::Handover(tail)).await?;
        end.returned();
        // 이동이 실패하면 다음 이동에 또 쓴다. 확정되면 `UsbMove::finish`가 버린다.
        if let Some(l) = &m.link {
            *l.end.lock().unwrap() = Some(end);
        }
        Ok(())
    }

    /// 장치의 노드에 한 걸음을 시킨다.
    async fn step(&self, vm: Uuid, m: &Moving, step: UsbStep) -> Result<Reply, String> {
        if m.want.node == self.me {
            return self.step_here(&m.want, step).await;
        }
        let (node, addr) = (NodeId(m.want.node), self.addr(m.want.node)?);
        let slot = m.slot;
        let req = UsbSwitch { vm, slot, step };
        let sent = self.peers.usb_switch(node, &addr, &req, HOLD_MAX).await;
        Ok(Reply {
            sent: sent.map_err(|e| e.message().to_string())?,
            ..Reply::default()
        })
    }

    async fn step_here(&self, want: &VmUsb, step: UsbStep) -> Result<Reply, String> {
        let node = self.cluster.get::<NodeSpec>(self.me).map_err(text)?;
        let node = node.ok_or("this node has no record")?;
        let device = want.find(&node.status.usb);
        let port = &device.ok_or("the device is not plugged in")?.port;
        let (request, fd) = match step {
            UsbStep::Hold => (Request::Hold, None),
            UsbStep::Release => (Request::Release, None),
            UsbStep::Handover(tail) => {
                let (request, fd) = handover(tail).map_err(text)?;
                (request, Some(fd))
            }
        };
        self.host.ask(port, request, fd).await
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
        let reply = self.step_here(&want, req.step.clone()).await?;
        Ok(reply.sent)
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
                let all = wants.iter().map(|m| {
                    let all = timeout(HOLD_MAX, agent.hand_over(vm, m));
                    async move {
                        let r = all.await.unwrap_or_else(|_| Err("timed out".into()));
                        if let Err(e) = r {
                            tracing::warn!(%vm, slot = m.slot, error = %e, "cannot hand over the USB device; it reconnects in the guest");
                        }
                    }
                });
                futures_util::future::join_all(all).await;
            })
        })))
    }

    /// VM이 떠났다: 소켓 사본을 버려, 원본 QEMU가 끝나면 중계가 대상으로 바꾸게 한다.
    pub fn finish(&self) {
        for link in self.wants.iter().filter_map(|m| m.link.as_ref()) {
            link.end.lock().unwrap().take();
        }
    }

    /// 마이그레이션이 실패했다: 멈춘 흐름을 다시 잇는다. 닿지 않으면 중계가 스스로 푼다.
    pub async fn release(&self) {
        for m in &self.wants {
            let _ = timeout(HOLD_MAX, self.agent.step(self.vm, m, UsbStep::Release)).await;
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
