//! VM NIC를 Linux 브리지에 잇는 tap 장치와 VXLAN 네트워크의 장치. iproute2(`ip`, `bridge`) 명령을
//! 부르므로 opld가 root(또는 CAP_NET_ADMIN)로 돌아야 한다. `bridge` 네트워크의 브리지는 관리자가
//! 미리 만들고, VXLAN 네트워크의 브리지(`oplv<vni>`)와 VXLAN 장치(`oplx<vni>`)는 opld가 만든다.
//! SDN(OVN) 네트워크의 tap은 `ovs-vsctl`로 OVS 통합 브리지 `br-int`에 붙이고 `external_ids:iface-id`를 논리 포트
//! 이름으로 둔다(계획 65) — ovn-controller가 그 포트를 바인딩한다.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_types::network::{
    VXLAN_PORT, is_managed_ifname, tap_prefix, vxlan_bridge, vxlan_device,
};
use orbivisor_types::node::BridgeInfo;
use orbivisor_types::port_mirror::{MirrorPlan, TapMirror};
use orbivisor_types::qos::{NicQos, TC_PREF, TcPolice, TcState, tc_commands};
use orbivisor_types::runtime::{NicBackend, RuntimeNic};
use orbivisor_types::vm::MacAddr;
use serde::Deserialize;
use uuid::Uuid;

use crate::error::DriverError;
use crate::port_mirror::{self, MirrorSync};

/// 드라이버가 만들어 브리지에 붙이는 tap 장치
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tap {
    pub ifname: String,
    pub bridge: String,
    pub vlan: Option<u16>,
    /// SDN(OVN) NIC면 OVS 포트로 붙일 때 쓰는 것(계획 65). 없으면 Linux 브리지 tap이다.
    pub ovn: Option<OvnPort>,
    /// Linux 브리지 tap의 속도 제한(계획 67 §8.2 — tc). SDN tap은 늘 None이다(OVN `QoS` 행).
    pub qos: Option<NicQos>,
    /// 큐 수(계획 139-1). 둘 이상이면 `multi_queue` tap으로 만든다.
    pub queues: u8,
    /// 컨테이너의 NIC(계획 175)면 tap 대신 veth를 만든다. 브리지·OVS·속도 제한은 tap과 같다.
    pub veth: Option<Veth>,
}

/// 컨테이너에 넣을 veth의 안쪽 끝. 노드에 만들어 두면 지킴이가 컨테이너의 네트워크 이름공간으로 옮긴다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Veth {
    pub peer: String,
    pub mac: MacAddr,
}

/// OVS 통합 브리지에 붙이는 SDN tap의 OVN 칸(`Interface.external_ids`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OvnPort {
    /// 논리 포트 이름(`iface-id`)
    pub iface_id: String,
    /// 게스트 NIC의 MAC(`attached-mac`)
    pub mac: MacAddr,
    /// VM id(`vm-uuid`)
    pub vm: Uuid,
    /// 망 MTU. tap을 이 MTU로 만든다(OVS 브리지에는 맞출 Linux 브리지 MTU가 없다).
    pub mtu: Option<u16>,
}

impl Tap {
    /// VM `vm`의 런타임 NIC가 tap이면 그 tap(SDN NIC면 OVN 칸과 함께). user NIC는 None.
    pub fn from_nic(vm: Uuid, nic: &RuntimeNic) -> Option<Self> {
        match &nic.backend {
            NicBackend::Tap {
                ifname,
                bridge,
                vlan,
                mtu,
                ovn_port,
                qos,
            } => Some(Self {
                ifname: ifname.clone(),
                bridge: bridge.clone(),
                vlan: *vlan,
                ovn: ovn_port.as_ref().map(|port| OvnPort {
                    iface_id: port.clone(),
                    mac: nic.mac,
                    vm,
                    mtu: *mtu,
                }),
                qos: *qos,
                queues: nic.queues,
                veth: None,
            }),
            NicBackend::User => None,
        }
    }
}

/// `ovs-vsctl`이 ovsdb-server·ovs-vswitchd를 기다리는 한도(초). 없으면 OVS가 멈춘 노드에서 끝없이 기다린다.
const OVS_TIMEOUT: &str = "--timeout=10";
/// `wait_ovn_installed`가 다시 보는 간격
const OVN_INSTALLED_POLL: Duration = Duration::from_millis(250);
/// OVS의 커널 데이터패스 장치. OVS 포트인 장치의 `master`다.
const OVS_MASTER: &str = "ovs-system";
/// 네트워크를 만든 직후 그 브리지가 이 노드에 생기기를 기다리는 시간
const BRIDGE_WAIT: Duration = Duration::from_secs(10);

/// 이 노드가 가져야 할 VXLAN 네트워크 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlay {
    pub vni: u32,
    pub mtu: u16,
    /// 이 노드의 underlay 주소(VXLAN 패킷을 보내는 주소)
    pub local: IpAddr,
    /// 다른 노드의 underlay 주소. BUM 패킷을 모두에게 보낸다.
    pub peers: Vec<IpAddr>,
    /// 클러스터 밖의 VTEP(계획 185). 이리로 보내는 항목은 FRR이 넣고 뺀다. 넣지도 지우지도 않는다.
    pub vteps: Vec<IpAddr>,
}

/// `sync_overlays`가 바꾼 것
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OverlayChanges {
    /// 장치를 만들거나 지우거나 다시 만들었다(브리지 목록이 바뀌었을 수 있다). FDB·MTU만 바꿨으면 false.
    pub devices_changed: bool,
}

/// 있는 tap `ifname`에 붙은 큐 하나를 연다(QEMU가 이름으로 열 때와 같은 깃발: `IFF_TAP|IFF_NO_PI`, 커널이 되면
/// `IFF_VNET_HDR` — 계획 98-4, 실험실에서 `-netdev tap,fd=`·`getfd`로 확인). `multi_queue`면 `IFF_MULTI_QUEUE`로 연다(계획
/// 139-1 — `multi_queue`로 만든 tap에 열 때마다 큐 하나가 붙는다, QEMU `fds=`와 같다). `O_CLOEXEC`로 연다.
#[cfg(target_os = "linux")]
pub fn open_tap_device(ifname: &str, multi_queue: bool) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::AsRawFd;

    let name = ifname.as_bytes();
    if name.is_empty() || name.len() >= libc::IFNAMSIZ {
        return Err(std::io::Error::other(format!("bad tap name {ifname:?}")));
    }
    let tun = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/net/tun")?;
    let fd = tun.as_raw_fd();
    let mut features: libc::c_uint = 0;
    // SAFETY: TUNGETFEATURES는 unsigned int 하나를 쓴다.
    if unsafe { libc::ioctl(fd, libc::TUNGETFEATURES, &mut features) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut flags = libc::IFF_TAP | libc::IFF_NO_PI;
    if features & libc::IFF_VNET_HDR as libc::c_uint != 0 {
        flags |= libc::IFF_VNET_HDR;
    }
    if multi_queue {
        flags |= libc::IFF_MULTI_QUEUE;
    }
    // struct ifreq: 이름(IFNAMSIZ) 뒤 short 깃발(나머지는 0)
    let mut ifr = [0u8; 40];
    ifr[..name.len()].copy_from_slice(name);
    ifr[libc::IFNAMSIZ..libc::IFNAMSIZ + 2]
        .copy_from_slice(&(flags as libc::c_short).to_ne_bytes());
    // SAFETY: TUNSETIFF는 struct ifreq(40바이트)를 읽고 쓴다.
    if unsafe { libc::ioctl(fd, libc::TUNSETIFF, ifr.as_mut_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(tun.into())
}

/// vhost-net 장치(`/dev/vhost-net`)를 읽고 쓰기로 하나 연다(계획 139-1 — tap 큐 하나에 하나, QEMU `vhostfd=`). `O_CLOEXEC`로 연다.
#[cfg(target_os = "linux")]
pub fn open_vhost_net() -> std::io::Result<std::os::fd::OwnedFd> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/vhost-net")?;
    Ok(file.into())
}

/// tap `ifname`의 큐 `queues`개에 붙일 vhost-net fd를 연다(계획 139-1). 이 호스트 네트워크가 vhost를 주지 않거나 하나라도
/// 열지 못하면 빈 목록이다(그 NIC는 vhost 없이 — 열지 못했으면 경고). VM 켜기·NIC 붙이기를 막지 않는다.
pub(crate) fn open_vhosts(
    net: &dyn HostNet,
    queues: usize,
    ifname: &str,
) -> Vec<std::os::fd::OwnedFd> {
    let mut out = Vec::with_capacity(queues);
    for _ in 0..queues {
        match net.open_vhost() {
            Ok(Some(fd)) => out.push(fd),
            Ok(None) => return Vec::new(),
            Err(e) => {
                tracing::warn!(tap = %ifname, error = %e, "the NIC runs without vhost-net (slower)");
                return Vec::new();
            }
        }
    }
    out
}

/// 호스트 네트워크 조작. 테스트에서 바꿔 끼울 수 있게 트레이트로 둔다.
#[async_trait]
pub trait HostNet: Send + Sync + std::fmt::Debug {
    /// 이 호스트의 Linux 브리지
    async fn bridges(&self) -> Result<Vec<BridgeInfo>, DriverError>;
    /// tap을 만들어 브리지에 붙이고 올린다. 같은 이름이 남아 있으면 지우고 다시 만든다.
    async fn create_tap(&self, tap: &Tap) -> Result<(), DriverError>;
    /// 만든 tap `ifname`을 큐 `queues`개만큼 열어(`/dev/net/tun`의 `TUNSETIFF`) QEMU에 넘길 fd를 돌려준다(계획 98-4 — QEMU가
    /// 이름으로 열려면 `CAP_NET_ADMIN`이 든다, 큐가 둘 이상이면 계획 139-1 `IFF_MULTI_QUEUE`). 기본(시험의 가짜)은 빈 목록:
    /// QEMU가 이름으로 연다.
    fn open_tap(
        &self,
        _ifname: &str,
        _queues: u8,
    ) -> Result<Vec<std::os::fd::OwnedFd>, DriverError> {
        Ok(Vec::new())
    }
    /// vhost-net 장치를 하나 연다(계획 139-1). None이면 이 호스트 네트워크는 vhost를 주지 않는다(기본 — 시험의 가짜·macOS).
    fn open_vhost(&self) -> Result<Option<std::os::fd::OwnedFd>, DriverError> {
        Ok(None)
    }
    /// VM의 tap을 모두 지운다. 없으면 아무것도 하지 않는다.
    async fn delete_vm_taps(&self, vm: Uuid) -> Result<(), DriverError>;
    /// tap 하나를 지운다(실행 중 뗀 NIC). 없으면 아무것도 하지 않는다.
    async fn delete_tap(&self, ifname: &str) -> Result<(), DriverError>;
    /// OVS 포트 `ifname`(SDN tap)에 ovn-controller가 흐름을 다 깔았다고(`Interface.external_ids:ovn-installed=true`)
    /// 쓸 때까지 `timeout`까지 기다린다. OVS가 없는 호스트 네트워크(시험의 가짜)는 기본으로 거절한다.
    async fn wait_ovn_installed(&self, ifname: &str, timeout: Duration) -> Result<(), DriverError> {
        let _ = timeout;
        Err(DriverError::InvalidSpec(format!(
            "{ifname}: SDN (OVN) ports are not supported on this node"
        )))
    }
    /// Linux 브리지 tap `ifname`의 속도 제한을 `qos`(None이면 없음)에 맞춘다(계획 67 §8.2 — `clsact`와 우선순위
    /// [`TC_PREF`]의 matchall police). 읽은 tc 상태에서 다른 것만 바꾸고, 남의 우선순위 필터는 건드리지 않는다. tc가 없는
    /// 호스트 네트워크(시험의 가짜)는 속도 제한이 없을 때만 된다.
    async fn set_tap_qos(&self, ifname: &str, qos: Option<&NicQos>) -> Result<(), DriverError> {
        if qos.is_some_and(NicQos::has_rate) {
            return Err(DriverError::InvalidSpec(format!(
                "{ifname}: NIC rate limits (tc) are not supported on this node"
            )));
        }
        Ok(())
    }
    /// 있는 tap(QEMU가 연 채)을 `from`의 브리지에서 `to`의 브리지로 옮긴다(계획 67 §9.4 — 옮기기 도구의 `live`): Linux 브리지
    /// → OVS `br-int`(OVN 칸·망 MTU)나 거꾸로(브리지 MTU·VLAN·tc 속도 제한). 장치를 지우지 않는다. OVS가 없는 호스트
    /// 네트워크(시험의 가짜)는 기본으로 거절한다.
    async fn relink_tap(&self, from: &Tap, to: &Tap) -> Result<(), DriverError> {
        let _ = from;
        Err(DriverError::InvalidSpec(format!(
            "{}: moving a tap between bridges is not supported on this node",
            to.ifname
        )))
    }
    /// 이 노드가 tap에 tc 속도 제한을 걸 수 있는지(`NodeStatus.qos`): `tc`가 있고 `clsact`를 만들 수 있다.
    async fn probe_qos(&self) -> bool {
        false
    }
    /// VXLAN 네트워크의 장치를 `desired`에 맞춘다. alias가 `opl:<tag>`인 관리 이름 장치만 내 것으로 보고,
    /// `desired`에 없는 내 장치는 지운다. 한 네트워크가 실패해도 나머지는 맞추고 오류를 모아 돌려준다.
    async fn sync_overlays(
        &self,
        tag: &str,
        desired: &[Overlay],
    ) -> Result<OverlayChanges, DriverError>;
    /// 포트 미러링(계획 183)의 장치와 VM tap의 필터를 `plan`에 맞춘다. 내 장치(별칭 `opl:<tag>:…`)와 미러 자리의 필터만 다룬다.
    /// 하나가 실패해도 나머지는 맞춘다. 기본(시험의 가짜)은 할 것이 없을 때만 된다.
    async fn sync_mirrors(&self, tag: &str, plan: &MirrorPlan) -> Result<MirrorSync, DriverError> {
        let _ = tag;
        if plan.devices.is_empty() && plan.taps.is_empty() {
            return Ok(MirrorSync::default());
        }
        Err(DriverError::InvalidSpec(
            "port mirroring is not supported on this node".into(),
        ))
    }
    /// 미러 장치마다 보낸 양과 버린 패킷 수(지표)
    async fn mirror_traffic(&self) -> Result<Vec<port_mirror::MirrorTraffic>, DriverError> {
        Ok(Vec::new())
    }
}

/// iproute2로 tap과 VXLAN 장치를 다룬다.
#[derive(Debug, Default)]
pub struct IpRoute {
    /// 있으면 모든 `ip`·`bridge` 명령을 이 네트워크 이름공간에서 부른다(`-n NAME`, 시험용).
    netns: Option<String>,
    /// 이 노드의 클러스터 태그. 관리 이름 브리지(`oplv…`)는 alias가 `opl:<tag>`인 것만 브리지 목록에
    /// 넣고 tap을 붙인다. 없으면(위트니스, 클러스터 전) 관리 이름 브리지를 모두 뺀다.
    tag: Option<String>,
    /// tap의 `clsact`와 필터를 바꾸는 차례. 속도 제한을 풀며 `clsact`를 지우는 일과 미러 필터를 거는 일이 겹치지 않게 한다.
    tc: tokio::sync::Mutex<()>,
}

impl IpRoute {
    pub fn in_netns(name: impl Into<String>) -> Self {
        Self {
            netns: Some(name.into()),
            ..Self::default()
        }
    }

    /// 관리 이름 브리지 가운데 이 클러스터(`tag`)의 것만 쓴다.
    pub fn with_cluster_tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = Some(tag.into());
        self
    }

    /// 명령 하나. `ip`·`bridge`는 시험 이름공간에서 부른다(`ovs-vsctl`은 이름공간이 없다 — OVS DB는 호스트에 하나다).
    async fn run(
        &self,
        program: &'static str,
        args: &[impl AsRef<str>],
    ) -> Result<String, DriverError> {
        if program == "ovs-vsctl" {
            return run(program, args).await;
        }
        run(program, &netns_args(self.netns.as_deref(), args)).await
    }

    /// tap 하나의 미러 필터를 `want`에 맞춘다.
    async fn sync_tap_mirrors(
        &self,
        tap: &str,
        want: &[TapMirror],
        clsact: bool,
    ) -> Result<(), DriverError> {
        let mut have = port_mirror::TapState {
            clsact,
            ..Default::default()
        };
        if clsact {
            let ingress = ["filter", "show", "dev", tap, "ingress"];
            let egress = ["filter", "show", "dev", tap, "egress"];
            have.ingress = port_mirror::parse_filters(&self.run("tc", &ingress).await?);
            have.egress = port_mirror::parse_filters(&self.run("tc", &egress).await?);
        }
        self.run_all(port_mirror::tap_commands(tap, want, &have))
            .await
    }

    /// 장치 `ifname`을 지운다. `ovs`면(OVS 포트) 먼저 OVS 포트를 지운다(아니면 OVS DB에 장치 없는 포트가 남는다).
    async fn delete_port_and_link(&self, ifname: &str, ovs: bool) -> Result<(), DriverError> {
        if ovs {
            self.run(
                "ovs-vsctl",
                &[OVS_TIMEOUT, "--if-exists", "del-port", ifname],
            )
            .await?;
        }
        self.delete_link(ifname).await
    }

    /// tap `tap`을 붙일 Linux 브리지의 기본 VLAN(pvid)과 MTU. 우리가 만드는 브리지는 생기기를 잠시 기다린다. 브리지가 없거나 이 클러스터
    /// 것이 아니거나 VLAN NIC인데 VLAN 인식이 아니면 오류다.
    async fn linux_bridge(&self, tap: &Tap) -> Result<(u16, Option<u32>), DriverError> {
        let deadline = tokio::time::Instant::now() + BRIDGE_WAIT;
        let (out, bridge) = loop {
            let out = self
                .run("ip", &["-j", "-d", "link", "show", "type", "bridge"])
                .await?;
            let mut bridges = parse_bridges(&out)?.into_iter();
            match bridges.find(|b| b.info.name == tap.bridge) {
                Some(bridge) => break (out, bridge),
                None if is_managed_ifname(&tap.bridge)
                    && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                None => return Err(no_bridge(&tap.bridge)),
            }
        };
        if foreign_bridges(&out, self.tag.as_deref())?.contains(&tap.bridge) {
            return Err(DriverError::InvalidSpec(format!(
                "bridge {:?} is not managed by this Orbivisor cluster",
                tap.bridge
            )));
        }
        if tap.vlan.is_some() && !bridge.info.vlan_filtering {
            return Err(DriverError::InvalidSpec(format!(
                "bridge {:?} is not VLAN-aware (vlan_filtering 1)",
                tap.bridge
            )));
        }
        Ok((bridge.default_pvid, bridge.mtu))
    }

    /// SDN tap(`ovn`)을 만들어 OVS 통합 브리지에 붙인다. 실패하면 OVS 포트와 장치를 지운다.
    async fn create_ovs_tap(&self, tap: &Tap, ovn: &OvnPort) -> Result<(), DriverError> {
        // 이전 VM 인스턴스가 남긴 같은 이름의 tap(OVS 포트는 `--may-exist`로 다시 쓴다)
        self.delete_link(&tap.ifname).await?;
        for (program, args) in ovs_tap_commands(tap, ovn, self.tag.as_deref()) {
            if let Err(e) = self.run(program, &args).await {
                let _ = self.delete_port_and_link(&tap.ifname, true).await;
                return Err(e);
            }
        }
        Ok(())
    }

    /// tap `ifname`의 tc 상태: `clsact`가 있으면 두 훅의 필터를 읽는다(우리 우선순위의 police 속도·버스트, 남의 필터).
    async fn tc_state(&self, ifname: &str) -> Result<TcState, DriverError> {
        let qdiscs = self
            .run("tc", &["-j", "qdisc", "show", "dev", ifname])
            .await?;
        let mut state = TcState {
            clsact: has_clsact(&qdiscs)?,
            ..TcState::default()
        };
        if !state.clsact {
            return Ok(state);
        }
        for hook in ["ingress", "egress"] {
            let text = self
                .run("tc", &["filter", "show", "dev", ifname, hook])
                .await?;
            let (ours, foreign) = parse_tc_filters(&text);
            state.foreign |= foreign;
            if hook == "ingress" {
                state.ingress = ours;
            } else {
                state.egress = ours;
            }
        }
        Ok(state)
    }

    async fn delete_link(&self, ifname: &str) -> Result<(), DriverError> {
        match self.run("ip", &["link", "del", "dev", ifname]).await {
            Err(DriverError::ToolFailed { stderr, .. })
                if stderr.contains("Cannot find device") =>
            {
                Ok(())
            }
            other => other.map(|_| ()),
        }
    }

    async fn run_all(&self, cmds: Vec<Command>) -> Result<(), DriverError> {
        for (program, args) in cmds {
            self.run(program, &args).await?;
        }
        Ok(())
    }

    /// VXLAN 네트워크 하나를 맞춘다. 장치를 만들었으면 true.
    async fn sync_overlay(
        &self,
        alias: &str,
        overlay: &Overlay,
        links: &[OverlayLink],
    ) -> Result<bool, DriverError> {
        let plan = device_plan(alias, overlay, links)?;
        for (i, (program, args)) in plan.cmds.iter().enumerate() {
            if let Err(e) = self.run(program, args).await {
                // 반쯤 만든 장치(alias가 없으면 다음 차례에 내 것으로 보지 못한다)를 남기지 않는다.
                // 이번에 만든 장치만 지운다.
                for name in rollback_links(&plan.cmds[..i]) {
                    let _ = self.delete_link(&name).await;
                }
                return Err(e);
            }
        }
        let (peers, skipped) = usable_peers(overlay);
        if !skipped.is_empty() {
            tracing::warn!(
                vni = overlay.vni,
                local = %overlay.local,
                ?skipped,
                "ignoring VXLAN peers of a different address family than the local underlay"
            );
        }
        let dev = vxlan_device(overlay.vni);
        let out = self
            .run("bridge", &["-j", "fdb", "show", "dev", &dev])
            .await?;
        let mut current = parse_fdb_dsts(&out)?;
        current.retain(|ip| !overlay.vteps.contains(ip));
        self.run_all(fdb_commands(&dev, &current, &peers)).await?;
        Ok(!plan.created.is_empty())
    }
}

#[async_trait]
impl HostNet for IpRoute {
    #[cfg(target_os = "linux")]
    fn open_tap(&self, ifname: &str, queues: u8) -> Result<Vec<std::os::fd::OwnedFd>, DriverError> {
        (0..queues.max(1))
            .map(|_| {
                open_tap_device(ifname, queues > 1).map_err(|e| {
                    DriverError::StartFailed(format!("could not open tap {ifname}: {e}"))
                })
            })
            .collect()
    }

    #[cfg(target_os = "linux")]
    fn open_vhost(&self) -> Result<Option<std::os::fd::OwnedFd>, DriverError> {
        open_vhost_net()
            .map(Some)
            .map_err(|e| DriverError::StartFailed(format!("could not open /dev/vhost-net: {e}")))
    }

    async fn bridges(&self) -> Result<Vec<BridgeInfo>, DriverError> {
        let out = self
            .run("ip", &["-j", "-d", "link", "show", "type", "bridge"])
            .await?;
        let foreign = foreign_bridges(&out, self.tag.as_deref())?;
        Ok(parse_bridges(&out)?
            .into_iter()
            .map(|b| b.info)
            .filter(|b| !foreign.contains(&b.name))
            .collect())
    }

    async fn create_tap(&self, tap: &Tap) -> Result<(), DriverError> {
        if let Some(ovn) = &tap.ovn {
            return self.create_ovs_tap(tap, ovn).await;
        }
        let (pvid, mtu) = self.linux_bridge(tap).await?;
        // 이전 VM 인스턴스가 남긴 같은 이름의 tap
        self.delete_link(&tap.ifname).await?;
        for (program, args) in tap_commands(tap, pvid, mtu) {
            if let Err(e) = self.run(program, &args).await {
                let _ = self.delete_link(&tap.ifname).await;
                return Err(e);
            }
        }
        // 속도 제한(계획 67 §8.2). 새 tap이라 읽을 것이 없다.
        if let Some(qos) = tap.qos.filter(NicQos::has_rate) {
            for cmd in tc_commands(&tap.ifname, Some(&qos), &TcState::default()) {
                if let Err(e) = self.run("tc", &cmd[1..]).await {
                    let _ = self.delete_link(&tap.ifname).await;
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    async fn set_tap_qos(&self, ifname: &str, qos: Option<&NicQos>) -> Result<(), DriverError> {
        let _tc = self.tc.lock().await;
        let actual = self.tc_state(ifname).await?;
        let actual = snap_burst(actual, qos);
        for cmd in tc_commands(ifname, qos, &actual) {
            self.run("tc", &cmd[1..]).await?;
        }
        Ok(())
    }

    async fn relink_tap(&self, from: &Tap, to: &Tap) -> Result<(), DriverError> {
        if from.ifname != to.ifname {
            return Err(DriverError::InvalidSpec(format!(
                "cannot move tap {:?} as {:?}",
                from.ifname, to.ifname
            )));
        }
        // Linux 브리지 쪽 속도 제한은 OVS 포트로 가기 전에 뗀다(SDN NIC는 OVN `QoS` 행).
        if to.ovn.is_some() && from.qos.is_some_and(|q| q.has_rate()) {
            self.set_tap_qos(&from.ifname, None).await?;
        }
        let bridge = match to.ovn {
            Some(_) => None,
            None => Some(self.linux_bridge(to).await?),
        };
        self.run_all(relink_commands(from, to, self.tag.as_deref(), bridge))
            .await?;
        if to.ovn.is_none()
            && let Some(qos) = to.qos.filter(NicQos::has_rate)
        {
            self.set_tap_qos(&to.ifname, Some(&qos)).await?;
        }
        Ok(())
    }

    async fn probe_qos(&self) -> bool {
        // 장치 이름은 이 탐침만 쓴다(앞서 멈춘 탐침이 남긴 것은 먼저 지운다).
        const PROBE: &str = "oplqosprobe";
        let _ = self.delete_link(PROBE).await;
        let made = self
            .run("ip", &["link", "add", PROBE, "type", "dummy"])
            .await;
        if let Err(e) = made {
            tracing::warn!(error = %e, "cannot probe tc; NIC rate limits are off on this node");
            return false;
        }
        let tc = self
            .run("tc", &["qdisc", "add", "dev", PROBE, "clsact"])
            .await;
        let _ = self.delete_link(PROBE).await;
        match tc {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!(error = %e, "cannot add a tc clsact qdisc; NIC rate limits are off on this node");
                false
            }
        }
    }

    async fn delete_vm_taps(&self, vm: Uuid) -> Result<(), DriverError> {
        let out = self.run("ip", &["-j", "link", "show"]).await?;
        let links: Vec<Link> = serde_json::from_str(&out).map_err(bad_output)?;
        let prefix = tap_prefix(vm);
        // 하나가 실패해도 나머지 tap은 지운다.
        let mut result = Ok(());
        for link in links.iter().filter(|l| l.ifname.starts_with(&prefix)) {
            if let Err(e) = self
                .delete_port_and_link(&link.ifname, link.is_ovs_port())
                .await
            {
                result = result.and(Err(e));
            }
        }
        result
    }

    async fn delete_tap(&self, ifname: &str) -> Result<(), DriverError> {
        let out = self.run("ip", &["-j", "link", "show"]).await?;
        let links: Vec<Link> = serde_json::from_str(&out).map_err(bad_output)?;
        let ovs = links.iter().any(|l| l.ifname == ifname && l.is_ovs_port());
        self.delete_port_and_link(ifname, ovs).await
    }

    async fn wait_ovn_installed(&self, ifname: &str, timeout: Duration) -> Result<(), DriverError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let out = self
                .run(
                    "ovs-vsctl",
                    &[
                        OVS_TIMEOUT,
                        "--if-exists",
                        "get",
                        "Interface",
                        ifname,
                        "external_ids:ovn-installed",
                    ],
                )
                .await?;
            if ovn_installed(&out) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(DriverError::Timeout(
                    "ovn-controller to install the port (ovn-installed)",
                ));
            }
            tokio::time::sleep(OVN_INSTALLED_POLL).await;
        }
    }

    async fn sync_overlays(
        &self,
        tag: &str,
        desired: &[Overlay],
    ) -> Result<OverlayChanges, DriverError> {
        let alias = overlay_alias(tag);
        // 목록 명령에는 `-d`를 쓰지 않는다(parse_overlay_links).
        let all = self.run("ip", &["-j", "link", "show"]).await?;
        let bridges = self
            .run("ip", &["-j", "link", "show", "type", "bridge"])
            .await?;
        let mut links = parse_overlay_links(&all, &bridges)?;
        // VXLAN 세부는 장치마다 따로 읽는다. 읽지 못한 장치의 네트워크만 이번 차례에 건너뛴다.
        let mut unreadable = BTreeMap::new();
        for link in links.iter_mut().filter(|l| l.kind.is_none()) {
            let details = self
                .run("ip", &["-d", "-o", "link", "show", "dev", &link.ifname])
                .await;
            match details {
                Ok(text) => add_vxlan_details(link, &text),
                Err(e) => {
                    unreadable.insert(link.ifname.clone(), e.to_string());
                }
            }
        }
        let mut changes = OverlayChanges::default();
        let mut errors = Vec::new();
        for overlay in desired {
            if let Some(e) = unreadable_error(overlay, &unreadable) {
                errors.push(format!("VNI {}: {e}", overlay.vni));
                continue;
            }
            match self.sync_overlay(&alias, overlay, &links).await {
                Ok(created) => changes.devices_changed |= created,
                Err(e) => errors.push(format!("VNI {}: {e}", overlay.vni)),
            }
        }
        let (stale, busy) = stale_devices(&alias, &links, desired);
        errors.extend(busy);
        for name in stale {
            match self.delete_link(&name).await {
                Ok(()) => changes.devices_changed = true,
                Err(e) => errors.push(format!("{name}: {e}")),
            }
        }
        if errors.is_empty() {
            Ok(changes)
        } else {
            Err(DriverError::Overlay(errors.join("; ")))
        }
    }

    async fn sync_mirrors(&self, tag: &str, plan: &MirrorPlan) -> Result<MirrorSync, DriverError> {
        let links = port_mirror::parse_links(&self.run("ip", &["-j", "link", "show"]).await?)?;
        let devices = port_mirror::device_plan(tag, &plan.devices, &links);
        let mut out = MirrorSync::default();
        for name in &devices.remove {
            if let Err(e) = self.delete_link(name).await {
                out.devices.insert(name.clone(), e.to_string());
            }
        }
        for name in devices.waiting {
            out.devices
                .insert(name, "the destination NIC is not on this node yet".into());
        }
        for (name, cmds) in devices.create {
            if out.devices.contains_key(&name) {
                continue;
            }
            if let Err(e) = self.run_all(cmds).await {
                // 만들다 만 장치는 별칭이 없어 다음에 지우지만, 켜진 채 남지 않게 바로 지운다.
                let _ = self.delete_link(&name).await;
                out.devices.insert(name, e.to_string());
            }
        }
        let _tc = self.tc.lock().await;
        for tap in plan.taps.keys() {
            if !links.iter().any(|l| l.ifname == *tap) {
                out.taps
                    .insert(tap.clone(), "the source NIC is not on this node yet".into());
            }
        }
        let qdiscs = self.run("tc", &["-j", "qdisc", "show"]).await?;
        let clsact = port_mirror::clsact_devices(&qdiscs)?;
        for link in &links {
            let tap = &link.ifname;
            // 두지 못한 장치로는 걸지 않는다.
            let want: Vec<_> = plan
                .taps
                .get(tap)
                .into_iter()
                .flatten()
                .filter(|m| !out.devices.contains_key(&m.to))
                .cloned()
                .collect();
            let has = clsact.contains(tap);
            if !port_mirror::is_vm_tap(tap) || (want.is_empty() && !has) {
                continue;
            }
            if let Err(e) = self.sync_tap_mirrors(tap, &want, has).await {
                out.taps.insert(tap.clone(), e.to_string());
            }
        }
        Ok(out)
    }

    async fn mirror_traffic(&self) -> Result<Vec<port_mirror::MirrorTraffic>, DriverError> {
        port_mirror::mirror_traffic(&self.run("tc", &["-s", "-j", "qdisc", "show"]).await?)
    }
}

/// 실행할 명령 하나(프로그램, 인자)
type Command = (&'static str, Vec<String>);

/// 이름공간이 있으면 인자 앞에 `-n NAME`을 붙인다(`ip`와 `bridge` 모두 받는다).
pub(crate) fn netns_args(netns: Option<&str>, a: &[impl AsRef<str>]) -> Vec<String> {
    let mut out = Vec::with_capacity(a.len() + 2);
    if let Some(ns) = netns {
        out.extend(["-n".to_string(), ns.to_string()]);
    }
    out.extend(a.iter().map(|s| s.as_ref().to_string()));
    out
}

/// 내 장치에 붙이는 alias(`opl:<클러스터 태그>`)
fn overlay_alias(tag: &str) -> String {
    format!("opl:{tag}")
}

/// 브리지 목록(`ip -j -d link show type bridge`의 출력) 가운데 관리 이름이면서 alias가 내 것
/// (`opl:<tag>`)이 아닌 브리지. 다른 클러스터의 것이나 만들다 멈춘 것이라 VM tap을 붙이지 않는다.
/// 태그가 없으면 관리 이름 브리지가 모두다.
fn foreign_bridges(json: &str, tag: Option<&str>) -> Result<BTreeSet<String>, DriverError> {
    let links: Vec<RawLink> = links_of_type(json.as_bytes()).map_err(bad_output)?;
    let mine = tag.map(overlay_alias);
    Ok(links
        .into_iter()
        .filter(|l| is_managed_ifname(&l.ifname) && (mine.is_none() || l.ifalias != mine))
        .map(|l| l.ifname)
        .collect())
}

/// `ip link show`에서 읽은 관리 이름 장치
#[derive(Debug, Clone, PartialEq, Eq)]
struct OverlayLink {
    ifname: String,
    kind: Option<String>,
    alias: Option<String>,
    mtu: u32,
    master: Option<String>,
    up: bool,
    /// VXLAN 장치의 (id, local, dstport)
    vxlan: Option<VxlanAttrs>,
    /// 이 장치를 master로 하는 장치(브리지의 포트)
    ports: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VxlanAttrs {
    id: Option<u32>,
    local: Option<IpAddr>,
    port: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct RawLink {
    ifname: String,
    #[serde(default)]
    flags: Vec<String>,
    #[serde(default)]
    mtu: u32,
    #[serde(default)]
    master: Option<String>,
    #[serde(default)]
    ifalias: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LinkName {
    ifname: String,
}

/// 관리 이름(`oplv…`·`oplx…`) 장치를 읽는다. `links`는 `ip -j link show`, `bridges`는
/// `ip -j link show type bridge`의 출력이다. Ubuntu iproute2(fan 패치)는 VXLAN 장치의 `-j -d` JSON을
/// 깨뜨리고(`"id":7fan-map ,`), 호스트 이름공간에서는 `ip -d link show`(전체나 `type vxlan`) 목록이
/// 죽기도 한다(세그폴트). 그래서 목록에는 `-d`를 쓰지 않고, 브리지가 아닌 장치의 VXLAN 속성은 장치마다
/// `ip -d -o link show dev NAME`으로 읽어 `add_vxlan_details`로 더한다. 다른 장치는 모양을 따지지 않는다.
fn parse_overlay_links(links: &str, bridges: &str) -> Result<Vec<OverlayLink>, DriverError> {
    let all: Vec<serde_json::Value> = serde_json::from_str(links).map_err(bad_output)?;
    let mut ports: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for value in &all {
        if let (Some(master), Some(ifname)) = (value["master"].as_str(), value["ifname"].as_str()) {
            ports.entry(master).or_default().push(ifname.to_string());
        }
    }
    let bridges: BTreeSet<String> = if bridges.trim().is_empty() {
        BTreeSet::new()
    } else {
        let names: Vec<LinkName> = links_of_type(bridges.as_bytes()).map_err(bad_output)?;
        names.into_iter().map(|l| l.ifname).collect()
    };
    let mut out = Vec::new();
    for value in &all {
        if !value["ifname"].as_str().is_some_and(is_managed_ifname) {
            continue;
        }
        let raw = RawLink::deserialize(value).map_err(bad_output)?;
        out.push(OverlayLink {
            up: raw.flags.iter().any(|f| f == "UP"),
            ports: ports.remove(raw.ifname.as_str()).unwrap_or_default(),
            kind: bridges.contains(&raw.ifname).then(|| "bridge".to_string()),
            ifname: raw.ifname,
            alias: raw.ifalias,
            mtu: raw.mtu,
            master: raw.master,
            vxlan: None,
        });
    }
    Ok(out)
}

/// 장치 하나의 `ip -d -o link show dev NAME` 글이 VXLAN 장치의 것이면 종류와 속성을 더한다.
fn add_vxlan_details(link: &mut OverlayLink, text: &str) {
    if let Some(attrs) = parse_vxlan_details(text) {
        link.kind = Some("vxlan".to_string());
        link.vxlan = Some(attrs);
    }
}

/// 장치 하나의 `ip -d link show dev NAME` 글(`-o`로 한 줄이든 여러 줄이든)에서 `vxlan`으로 시작하는
/// 단락의 `id N`·`local ADDR`·`dstport P`를 읽는다. 그런 단락이 없으면 VXLAN 장치가 아니다(None).
/// 단락 안의 모르는 낱말(`fan-map` 따위)은 건너뛴다.
fn parse_vxlan_details(text: &str) -> Option<VxlanAttrs> {
    // `-o`는 줄 경계를 `\`로 남긴다.
    let section: Vec<&str> = text
        .lines()
        .flat_map(|line| line.split('\\'))
        .map(|part| part.split_whitespace().collect::<Vec<_>>())
        .find(|tokens| tokens.first() == Some(&"vxlan"))?;
    let value = |key: &str| section.windows(2).find(|w| w[0] == key).map(|w| w[1]);
    Some(VxlanAttrs {
        id: value("id").and_then(|v| v.parse().ok()),
        local: value("local").and_then(|v| v.parse().ok()),
        port: value("dstport").and_then(|v| v.parse().ok()),
    })
}

/// 이 네트워크의 장치 가운데 세부를 읽지 못한 것이 있으면 그 오류. 그 네트워크는 이번 차례에 건드리지
/// 않는다(종류를 몰라 맞는 장치를 지우고 다시 만들지 않게).
fn unreadable_error(overlay: &Overlay, unreadable: &BTreeMap<String, String>) -> Option<String> {
    [vxlan_bridge(overlay.vni), vxlan_device(overlay.vni)]
        .into_iter()
        .find_map(|name| {
            let e = unreadable.get(&name)?;
            Some(format!("cannot read details of {name}: {e}"))
        })
}

/// VXLAN 네트워크 하나의 장치를 맞추는 명령
#[derive(Debug, PartialEq, Eq)]
struct DevicePlan {
    cmds: Vec<Command>,
    /// 새로 만드는(다시 만드는 것 포함) 장치
    created: Vec<String>,
}

/// 브리지 `oplv<vni>`와 VXLAN 장치 `oplx<vni>`를 바라는 모양으로 만드는 명령. 이름이 같은 장치의
/// alias가 내 것이 아니면 건드리지 않고 오류다. 다만 alias도 포트도 없고 내려가 있는 장치는 만들다 멈춘
/// 내 장치로 보고 다시 만든다(alias와 up을 한 명령으로 주므로 만들다 멈춘 장치는 늘 내려가 있다).
/// VXLAN 장치의 id·local·dstport·주인이 다르면 지우고 다시 만들고, MTU만 다르면 바꾼다.
fn device_plan(
    alias: &str,
    overlay: &Overlay,
    links: &[OverlayLink],
) -> Result<DevicePlan, DriverError> {
    let br = vxlan_bridge(overlay.vni);
    let vx = vxlan_device(overlay.vni);
    let find = |name: &str| links.iter().find(|l| l.ifname == name);
    let (br_link, vx_link) = (find(&br), find(&vx));
    let mine = |l: &OverlayLink| l.alias.as_deref() == Some(alias);
    let half_made = |l: &OverlayLink| {
        !l.up && l.alias.as_deref().is_none_or(str::is_empty) && l.ports.is_empty()
    };
    for link in [br_link, vx_link].into_iter().flatten() {
        if !mine(link) && !half_made(link) {
            return Err(DriverError::InvalidSpec(format!(
                "device {:?} exists but is not managed by this Orbivisor cluster",
                link.ifname
            )));
        }
    }
    let br_ok = br_link.is_some_and(|l| mine(l) && l.kind.as_deref() == Some("bridge"));
    let vx_ok = br_ok
        && vx_link.is_some_and(|l| {
            mine(l)
                && l.kind.as_deref() == Some("vxlan")
                && l.master.as_deref() == Some(br.as_str())
                && l.vxlan
                    == Some(VxlanAttrs {
                        id: Some(overlay.vni),
                        local: Some(overlay.local),
                        port: Some(VXLAN_PORT),
                    })
        });
    let mtu = overlay.mtu.to_string();
    let mut plan = DevicePlan {
        cmds: Vec::new(),
        created: Vec::new(),
    };
    // VXLAN 장치를 먼저 지운다(브리지의 포트다).
    if !vx_ok && vx_link.is_some() {
        plan.cmds.push(("ip", args(&["link", "del", "dev", &vx])));
    }
    if !br_ok && br_link.is_some() {
        plan.cmds.push(("ip", args(&["link", "del", "dev", &br])));
    }
    match br_link {
        Some(link) if br_ok => adjust(&mut plan.cmds, link, overlay.mtu),
        _ => {
            plan.cmds
                .push(("ip", args(&["link", "add", "name", &br, "type", "bridge"])));
            plan.cmds.push((
                "ip",
                args(&["link", "set", "dev", &br, "mtu", &mtu, "alias", alias, "up"]),
            ));
            plan.created.push(br.clone());
        }
    }
    match vx_link {
        Some(link) if vx_ok => adjust(&mut plan.cmds, link, overlay.mtu),
        _ => {
            let (vni, local, port) = (
                overlay.vni.to_string(),
                overlay.local.to_string(),
                VXLAN_PORT.to_string(),
            );
            plan.cmds.push((
                "ip",
                args(&[
                    "link", "add", "name", &vx, "type", "vxlan", "id", &vni, "local", &local,
                    "dstport", &port,
                ]),
            ));
            plan.cmds.push((
                "ip",
                args(&[
                    "link", "set", "dev", &vx, "mtu", &mtu, "master", &br, "alias", alias, "up",
                ]),
            ));
            plan.created.push(vx);
        }
    }
    Ok(plan)
}

/// 실행한 명령 `done` 가운데 `ip link add`로 만든 장치. 실패했을 때 지울 것이므로 나중에 만든 것이
/// 먼저다.
fn rollback_links(done: &[Command]) -> Vec<String> {
    done.iter()
        .rev()
        .filter_map(|(program, a)| match a.as_slice() {
            [link, add, name, ifname, ..]
                if *program == "ip" && link == "link" && add == "add" && name == "name" =>
            {
                Some(ifname.clone())
            }
            _ => None,
        })
        .collect()
}

/// 이미 맞는 장치의 MTU와 up만 고친다.
fn adjust(cmds: &mut Vec<Command>, link: &OverlayLink, mtu: u16) {
    if link.mtu != u32::from(mtu) {
        let mtu = mtu.to_string();
        cmds.push((
            "ip",
            args(&["link", "set", "dev", &link.ifname, "mtu", &mtu]),
        ));
    }
    if !link.up {
        cmds.push(("ip", args(&["link", "set", "dev", &link.ifname, "up"])));
    }
}

/// FDB에 넣을 피어(나와 주소 체계가 같고 내가 아닌 것)와 주소 체계가 달라 뺀 피어
fn usable_peers(overlay: &Overlay) -> (BTreeSet<IpAddr>, Vec<IpAddr>) {
    let (same, other): (Vec<IpAddr>, Vec<IpAddr>) = overlay
        .peers
        .iter()
        .partition(|p| p.is_ipv4() == overlay.local.is_ipv4());
    let peers = same.into_iter().filter(|p| *p != overlay.local).collect();
    (peers, other)
}

const ZERO_MAC: &str = "00:00:00:00:00:00";

#[derive(Debug, Deserialize)]
struct FdbEntry {
    #[serde(default)]
    mac: String,
    #[serde(default)]
    dst: Option<String>,
}

/// `bridge -j fdb show dev oplx…`에서 전부 0 MAC 항목의 `dst`
fn parse_fdb_dsts(json: &str) -> Result<BTreeSet<IpAddr>, DriverError> {
    if json.trim().is_empty() {
        return Ok(BTreeSet::new());
    }
    let entries: Vec<FdbEntry> =
        serde_json::from_str(json).map_err(|e| DriverError::ToolFailed {
            tool: "bridge",
            stderr: format!("unexpected JSON output: {e}"),
        })?;
    Ok(entries
        .into_iter()
        .filter(|e| e.mac == ZERO_MAC)
        .filter_map(|e| e.dst?.parse().ok())
        .collect())
}

/// 전부 0 FDB 항목을 `desired`에 맞추는 명령: 없는 피어는 더하고 남는 것은 지운다.
fn fdb_commands(dev: &str, current: &BTreeSet<IpAddr>, desired: &BTreeSet<IpAddr>) -> Vec<Command> {
    let add = desired.difference(current).map(|p| ("append", p));
    let del = current.difference(desired).map(|p| ("del", p));
    add.chain(del)
        .map(|(op, p)| {
            let dst = p.to_string();
            (
                "bridge",
                args(&["fdb", op, ZERO_MAC, "dev", dev, "dst", &dst]),
            )
        })
        .collect()
}

/// 바라는 것에 없는 내 장치(VXLAN 장치가 먼저, 브리지가 다음)와 지우지 못하는 까닭. 자기 VXLAN 장치
/// 말고도 포트(VM tap 따위)가 남은 브리지는 그 VXLAN 장치와 함께 남기고 오류로 알린다.
fn stale_devices(
    alias: &str,
    links: &[OverlayLink],
    desired: &[Overlay],
) -> (Vec<String>, Vec<String>) {
    let keep: BTreeSet<String> = desired
        .iter()
        .flat_map(|o| [vxlan_bridge(o.vni), vxlan_device(o.vni)])
        .collect();
    let stale_links: Vec<&OverlayLink> = links
        .iter()
        .filter(|l| l.alias.as_deref() == Some(alias) && !keep.contains(&l.ifname))
        .collect();
    let mut stale: Vec<String> = stale_links.iter().map(|l| l.ifname.clone()).collect();
    let mut errors = Vec::new();
    for bridge in stale_links {
        let Some(vni) = bridge.ifname.strip_prefix("oplv") else {
            continue;
        };
        let own = format!("oplx{vni}");
        let ports: Vec<&str> = bridge
            .ports
            .iter()
            .filter(|p| **p != own)
            .map(String::as_str)
            .collect();
        if !ports.is_empty() {
            errors.push(format!(
                "bridge {} still has ports: {}",
                bridge.ifname,
                ports.join(", ")
            ));
            stale.retain(|n| *n != bridge.ifname && *n != own);
        }
    }
    // "oplx…"가 "oplv…"보다 앞에 오도록
    stale.sort_by(|a, b| {
        b.starts_with("oplx")
            .cmp(&a.starts_with("oplx"))
            .then(a.cmp(b))
    });
    (stale, errors)
}

/// NIC 장치를 만드는 `ip` 인자: tap이거나 veth 한 쌍(안쪽 끝도 MTU `mtu`)
fn device_add(tap: &Tap, mtu: Option<u32>) -> Vec<String> {
    let Some(veth) = &tap.veth else {
        return tuntap_add(tap);
    };
    let mac = veth.mac.to_string();
    let mut cmd = args(&[
        "link",
        "add",
        "dev",
        &tap.ifname,
        "type",
        "veth",
        "peer",
        "name",
        &veth.peer,
        "address",
        &mac,
    ]);
    if let Some(mtu) = mtu {
        cmd.extend(["mtu".into(), mtu.to_string()]);
    }
    cmd
}

/// tap 장치를 만드는 `ip` 인자. 큐가 둘 이상이면 `multi_queue`(계획 139-1 — 큐마다 `IFF_MULTI_QUEUE`로 연다).
fn tuntap_add(tap: &Tap) -> Vec<String> {
    let mut cmd = args(&["tuntap", "add", "dev", &tap.ifname, "mode", "tap"]);
    if tap.queues > 1 {
        cmd.push("multi_queue".into());
    }
    cmd
}

/// 장치 이름에서 정한 `fe:…` MAC. 실제 NIC의 MAC보다 높아 브리지가 고르지 않는다.
fn high_mac(dev: &str) -> String {
    let mut hash = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(dev, &mut hash);
    let [a, b, c, d, e, ..] = std::hash::Hasher::finish(&hash).to_be_bytes();
    format!("fe:{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}")
}

/// tap을 만들고 브리지에 붙여 올리는 명령. 브리지 MTU를 알면 붙이기 전에 tap도 같게 맞춘다
/// (VXLAN 브리지의 MTU가 tap 기본값 1500으로 바뀌지 않게). VLAN이면 브리지 기본 VLAN 대신
/// 그 VLAN만 태그 없이 주고받게 한다.
/// 브리지는 포트의 가장 낮은 MAC을 자기 MAC으로 쓰므로, tap에는 늘 높은 MAC을 준다. 그러지 않으면 VM을 켜고 끄거나 옮길 때마다
/// 브리지에 주소를 둔 노드의 MAC이 바뀌어, 옛 MAC을 아는 상대와 끊긴다.
fn tap_commands(tap: &Tap, default_pvid: u16, mtu: Option<u32>) -> Vec<Command> {
    let dev = tap.ifname.as_str();
    let mac = high_mac(dev);
    let mut cmds = vec![
        ("ip", device_add(tap, mtu)),
        ("ip", args(&["link", "set", "dev", dev, "address", &mac])),
    ];
    if let Some(mtu) = mtu {
        let mtu = mtu.to_string();
        cmds.push(("ip", args(&["link", "set", "dev", dev, "mtu", &mtu])));
    }
    cmds.push((
        "ip",
        args(&["link", "set", "dev", dev, "master", &tap.bridge]),
    ));
    if let Some(vlan) = tap.vlan {
        if default_pvid != 0 && default_pvid != vlan {
            let pvid = default_pvid.to_string();
            cmds.push(("bridge", args(&["vlan", "del", "dev", dev, "vid", &pvid])));
        }
        let vid = vlan.to_string();
        cmds.push((
            "bridge",
            args(&["vlan", "add", "dev", dev, "vid", &vid, "pvid", "untagged"]),
        ));
    }
    cmds.push(("ip", args(&["link", "set", "dev", dev, "up"])));
    cmds
}

/// SDN tap을 만들어 OVS 통합 브리지에 붙이고 올리는 명령(설계 §10): 장치 → 망 MTU → `ovs-vsctl add-port`와
/// `Interface.external_ids`(`iface-id` = 논리 포트, `attached-mac`, `iface-status`, `vm-uuid`, 이 클러스터의 태그 —
/// 에이전트의 오래된 포트 청소가 보는 표시) → 올리기. `--may-exist`라 이전 인스턴스가 남긴 같은 이름의 OVS 포트는 칸만
/// 다시 쓴다.
fn ovs_tap_commands(tap: &Tap, ovn: &OvnPort, tag: Option<&str>) -> Vec<Command> {
    let dev = tap.ifname.as_str();
    let mut cmds = vec![("ip", device_add(tap, ovn.mtu.map(u32::from)))];
    if let Some(mtu) = ovn.mtu {
        let mtu = mtu.to_string();
        cmds.push(("ip", args(&["link", "set", "dev", dev, "mtu", &mtu])));
    }
    let mut ovs = args(&[
        OVS_TIMEOUT,
        "--may-exist",
        "add-port",
        &tap.bridge,
        dev,
        "--",
        "set",
        "Interface",
        dev,
    ]);
    ovs.push(format!("external_ids:iface-id={}", ovn.iface_id));
    ovs.push(format!("external_ids:attached-mac=\"{}\"", ovn.mac));
    ovs.push("external_ids:iface-status=active".into());
    ovs.push(format!("external_ids:vm-uuid={}", ovn.vm));
    if let Some(tag) = tag {
        ovs.push(format!("external_ids:orbivisor-cluster={tag}"));
    }
    cmds.push(("ovs-vsctl", ovs));
    cmds.push(("ip", args(&["link", "set", "dev", dev, "up"])));
    cmds
}

/// 있는 tap을 `from`의 브리지에서 `to`의 브리지로 옮기는 명령(계획 67 §9.4). OVS로: Linux 브리지에서 떼고(`nomaster`) 망
/// MTU → `ovs-vsctl add-port`와 OVN 칸 → 올리기([`ovs_tap_commands`]에서 장치 만들기를 뺀 것). Linux 브리지로: OVS 포트를
/// 지우고 브리지 MTU → `master` → VLAN → 올리기([`tap_commands`]에서 장치 만들기를 뺀 것 — `bridge`는 그 브리지의 pvid·MTU).
/// tc 속도 제한은 부르는 쪽이 따로 맞춘다.
fn relink_commands(
    from: &Tap,
    to: &Tap,
    tag: Option<&str>,
    bridge: Option<(u16, Option<u32>)>,
) -> Vec<Command> {
    let dev = to.ifname.as_str();
    let mut cmds = Vec::new();
    match (&to.ovn, bridge) {
        (Some(ovn), _) => {
            if from.ovn.is_none() {
                cmds.push(("ip", args(&["link", "set", "dev", dev, "nomaster"])));
            }
            cmds.extend(ovs_tap_commands(to, ovn, tag).into_iter().skip(1));
        }
        (None, bridge) => {
            if from.ovn.is_some() {
                cmds.push((
                    "ovs-vsctl",
                    args(&[OVS_TIMEOUT, "--if-exists", "del-port", dev]),
                ));
            }
            let (pvid, mtu) = bridge.unwrap_or((0, None));
            cmds.extend(tap_commands(to, pvid, mtu).into_iter().skip(1));
        }
    }
    cmds
}

/// `ovs-vsctl --if-exists get Interface X external_ids:ovn-installed`의 출력이 참인지(값은 따옴표 친 문자열이다)
fn ovn_installed(out: &str) -> bool {
    out.trim().trim_matches('"') == "true"
}

/// `tc -j qdisc show dev X`에 `clsact`가 있는지
fn has_clsact(json: &str) -> Result<bool, DriverError> {
    let qdiscs: Vec<serde_json::Value> = serde_json::from_str(json).map_err(bad_output)?;
    Ok(qdiscs.iter().any(|q| q["kind"] == "clsact"))
}

/// `tc filter show dev X ingress|egress`(글)에서 우선순위 [`TC_PREF`] 필터의 police(속도·버스트)와 다른 우선순위 필터가
/// 있는지. iproute2 6.x의 JSON은 police의 속도·버스트를 내지 않아 글을 읽는다:
/// `filter protocol all pref 49152 matchall chain 0 handle 0x1` 다음 줄들의 `police 0x1 rate 50Mbit burst 6250b …`.
/// 우리 필터인데 police를 읽지 못하면(모양이 다름) 속도 0으로 두어 다시 넣게 한다.
fn parse_tc_filters(text: &str) -> (Option<TcPolice>, bool) {
    let mut pref = None;
    let mut ours = None;
    let mut foreign = false;
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let after = |key: &str| {
            words
                .iter()
                .position(|w| *w == key)
                .and_then(|i| words.get(i + 1).copied())
        };
        if words.first() == Some(&"filter") {
            pref = after("pref").and_then(|p| p.parse::<u32>().ok());
            match pref {
                Some(TC_PREF) => {
                    ours.get_or_insert(TcPolice {
                        rate_mbps: 0,
                        burst_kbit: 0,
                    });
                }
                Some(_) => foreign = true,
                None => {}
            }
        } else if pref == Some(TC_PREF) && words.contains(&"police") {
            let rate = after("rate").and_then(parse_tc_rate);
            let burst = after("burst").and_then(parse_tc_size);
            if let (Some(rate), Some(burst)) = (rate, burst) {
                ours = Some(TcPolice {
                    rate_mbps: u32::try_from(rate.div_ceil(1_000_000)).unwrap_or(u32::MAX),
                    burst_kbit: u32::try_from(burst.div_ceil(125)).unwrap_or(u32::MAX),
                });
            }
        }
    }
    (ours, foreign)
}

/// tc가 찍는 속도(`50Mbit`, `1Gbit`, `800Kbit`, `100bit` — SI)를 bit/s로
fn parse_tc_rate(s: &str) -> Option<u64> {
    let digits = s.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (n, unit) = s.split_at(digits);
    let n: f64 = n.parse().ok()?;
    let scale = match unit {
        "bit" => 1.0,
        "Kbit" => 1e3,
        "Mbit" => 1e6,
        "Gbit" => 1e9,
        "Tbit" => 1e12,
        _ => return None,
    };
    Some((n * scale).round() as u64)
}

/// tc가 찍는 크기(`6250b`, `5Kb`, `2Mb` — `Kb`·`Mb`는 1024 바이트 단위)를 바이트로
fn parse_tc_size(s: &str) -> Option<u64> {
    let digits = s.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (n, unit) = s.split_at(digits);
    let n: f64 = n.parse().ok()?;
    let scale = match unit {
        "b" => 1.0,
        "Kb" => 1024.0,
        "Mb" => 1024.0 * 1024.0,
        "Gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * scale).round() as u64)
}

/// 커널은 버스트를 시간(틱)으로 들고 있어 tc가 되읽는 바이트는 쓴 값과 조금 다르다. 읽은 버스트가 바라는 값의 2%
/// (또는 16 kbit) 안이면 같은 것으로 본다 — 차례마다 지우고 다시 넣지 않게.
fn snap_burst(mut actual: TcState, qos: Option<&NicQos>) -> TcState {
    let near = |have: Option<TcPolice>, rate: Option<u32>| -> Option<TcPolice> {
        let mut h = have?;
        if let (Some(q), Some(m)) = (qos, rate) {
            let want = q.burst_for(m);
            let slack = (want / 50).max(16);
            if h.rate_mbps == m && h.burst_kbit.abs_diff(want) <= slack {
                h.burst_kbit = want;
            }
        }
        Some(h)
    };
    actual.ingress = near(actual.ingress, qos.and_then(|q| q.out_mbps));
    actual.egress = near(actual.egress, qos.and_then(|q| q.in_mbps));
    actual
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn no_bridge(name: &str) -> DriverError {
    if is_managed_ifname(name) {
        return DriverError::BridgeNotReady(name.into());
    }
    DriverError::InvalidSpec(format!("bridge {name:?} not found on this node"))
}

pub(crate) async fn run(
    program: &'static str,
    args: &[impl AsRef<str>],
) -> Result<String, DriverError> {
    let output = tokio::process::Command::new(program)
        .args(args.iter().map(AsRef::as_ref))
        .output()
        .await?;
    if !output.status.success() {
        return Err(DriverError::ToolFailed {
            tool: program,
            stderr: failure_text(&output.stderr, output.status),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 실패한 명령의 stderr. 비어 있으면(세그폴트 따위) 종료 상태를 쓴다.
pub(crate) fn failure_text(stderr: &[u8], status: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    let text = String::from_utf8_lossy(stderr).trim().to_string();
    if !text.is_empty() {
        return text;
    }
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exit status {code}"),
        (None, Some(signal)) => format!("killed by signal {signal}"),
        (None, None) => status.to_string(),
    }
}

#[derive(Debug, Deserialize)]
struct Link {
    ifname: String,
    #[serde(default)]
    mtu: Option<u32>,
    #[serde(default)]
    master: Option<String>,
    #[serde(default)]
    linkinfo: Option<LinkInfo>,
}

impl Link {
    /// OVS 브리지의 포트인지(커널 데이터패스 `ovs-system`이 master)
    fn is_ovs_port(&self) -> bool {
        self.master.as_deref() == Some(OVS_MASTER)
    }
}

#[derive(Debug, Deserialize)]
struct LinkInfo {
    #[serde(default)]
    info_data: Option<BridgeData>,
}

#[derive(Debug, Deserialize)]
struct BridgeData {
    #[serde(default)]
    vlan_filtering: u8,
    /// 없으면 커널 기본값 1로 본다(0으로 보면 tap에 VLAN 1이 남는다).
    #[serde(default)]
    vlan_default_pvid: Option<u16>,
}

#[derive(Debug, PartialEq, Eq)]
struct Bridge {
    info: BridgeInfo,
    default_pvid: u16,
    mtu: Option<u32>,
}

/// `ip -j -d link show type bridge`의 출력
fn parse_bridges(json: &str) -> Result<Vec<Bridge>, DriverError> {
    let links: Vec<Link> = links_of_type(json.as_bytes()).map_err(bad_output)?;
    Ok(links
        .into_iter()
        .map(|l| {
            let data = l.linkinfo.and_then(|i| i.info_data);
            Bridge {
                info: BridgeInfo {
                    name: l.ifname,
                    vlan_filtering: data.as_ref().is_some_and(|d| d.vlan_filtering == 1),
                },
                default_pvid: data.and_then(|d| d.vlan_default_pvid).unwrap_or(1),
                mtu: l.mtu,
            }
        })
        .collect())
}

/// `ip -j … link show type T`의 장치들. 커널 모듈 T가 아직 없는 노드(브리지를 만든 적 없음)에서는 커널이 종류를 가리지 않고, `ip`가
/// 맞지 않는 장치마다 `{}`를 낸다.
pub(crate) fn links_of_type<T: serde::de::DeserializeOwned>(
    json: &[u8],
) -> serde_json::Result<Vec<T>> {
    let all: Vec<serde_json::Map<String, serde_json::Value>> = serde_json::from_slice(json)?;
    let real = all.into_iter().filter(|link| !link.is_empty());
    real.map(|link| serde_json::from_value(link.into()))
        .collect()
}

fn bad_output(e: serde_json::Error) -> DriverError {
    DriverError::ToolFailed {
        tool: "ip",
        stderr: format!("unexpected JSON output: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(vlan: Option<u16>) -> Tap {
        Tap {
            ifname: "op0123456789n0".into(),
            bridge: "vmbr0".into(),
            vlan,
            ovn: None,
            qos: None,
            queues: 1,
            veth: None,
        }
    }

    /// 우리가 만드는 브리지는 네트워크를 만든 직후 아직 없을 수 있다: 다시 해 볼 오류다. 사용자의 브리지가 없으면 설정이 틀린 것이다.
    #[test]
    fn a_managed_bridge_may_still_be_coming() {
        assert!(no_bridge("oplv1000").is_transient());
        for name in ["vmbr0", "oplvx", "oplv"] {
            assert!(!no_bridge(name).is_transient(), "{name}");
        }
    }

    /// iproute2 6.1(Ubuntu 24.04)이 찍는 matchall police 필터(계획 67 §8.2)
    const TC_FILTERS: &str = "filter protocol all pref 49152 matchall chain 0 \n\
filter protocol all pref 49152 matchall chain 0 handle 0x1 \n\
  not_in_hw\n\
\taction order 1:  police 0x1 rate 50Mbit burst 5000000b mtu 2Kb action drop overhead 0b \n\
\tref 1 bind 1\n\n";

    #[test]
    fn parses_our_police_filter_and_foreign_ones() {
        assert_eq!(
            parse_tc_filters(TC_FILTERS),
            (
                Some(TcPolice {
                    rate_mbps: 50,
                    burst_kbit: 40000
                }),
                false
            )
        );
        let foreign = format!(
            "filter protocol ip pref 10 u32 chain 0 \nfilter protocol ip pref 10 u32 chain 0 fh 800: ht divisor 1 \n{TC_FILTERS}"
        );
        assert!(parse_tc_filters(&foreign).1);
        // 우리 우선순위인데 police를 읽지 못하면 다시 넣도록 속도 0
        assert_eq!(
            parse_tc_filters("filter protocol all pref 49152 matchall chain 0 \n"),
            (
                Some(TcPolice {
                    rate_mbps: 0,
                    burst_kbit: 0
                }),
                false
            )
        );
        assert_eq!(parse_tc_filters(""), (None, false));
        assert_eq!(parse_tc_rate("1Gbit"), Some(1_000_000_000));
        assert_eq!(parse_tc_rate("800Kbit"), Some(800_000));
        assert_eq!(parse_tc_rate("12bit"), Some(12));
        assert_eq!(parse_tc_rate("fast"), None);
        assert_eq!(parse_tc_size("5Kb"), Some(5120));
        assert_eq!(parse_tc_size("2Mb"), Some(2 * 1024 * 1024));
        assert_eq!(parse_tc_size("6250b"), Some(6250));
        assert!(has_clsact(r#"[{"kind":"noqueue","handle":"0:"},{"kind":"clsact","handle":"ffff:","parent":"ffff:fff1"}]"#).unwrap());
        assert!(!has_clsact(r#"[{"kind":"noqueue","handle":"0:"}]"#).unwrap());
    }

    /// 되읽은 버스트가 조금 달라도(커널의 틱 반올림) 같은 것으로 보아 다시 넣지 않는다. 속도가 다르면 그대로 둔다.
    #[test]
    fn a_nearly_equal_burst_is_the_same_filter() {
        let qos = NicQos {
            out_mbps: Some(50),
            in_mbps: Some(30),
            ..Default::default()
        };
        let read = TcState {
            clsact: true,
            ingress: Some(TcPolice {
                rate_mbps: 50,
                burst_kbit: 40_003,
            }),
            egress: Some(TcPolice {
                rate_mbps: 31,
                burst_kbit: 24_000,
            }),
            foreign: false,
        };
        let snapped = snap_burst(read, Some(&qos));
        assert_eq!(snapped.ingress.unwrap().burst_kbit, 40_000);
        assert_eq!(snapped.egress, read.egress);
        let cmds = tc_commands("op0123456789n0", Some(&qos), &snapped);
        assert!(
            cmds.iter().all(|c| !c.contains(&"ingress".to_string())),
            "{cmds:?}"
        );
        assert_eq!(cmds.len(), 2, "{cmds:?}");
    }

    #[test]
    fn sdn_tap_joins_br_int_with_its_iface_id() {
        let vm: Uuid = "01234567-89ab-cdef-0123-456789abcdef".parse().unwrap();
        let mac: MacAddr = "52:54:00:12:34:56".parse().unwrap();
        let nic = RuntimeNic {
            mac,
            model: orbivisor_types::vm::NicModel::Virtio,
            queues: 1,
            backend: NicBackend::Tap {
                ifname: "op6789abcdefn1".into(),
                bridge: "br-int".into(),
                vlan: None,
                mtu: Some(1442),
                ovn_port: Some(orbivisor_types::sdn::port_name(vm, mac)),
                qos: None,
            },
        };
        let tap = Tap::from_nic(vm, &nic).unwrap();
        let ovn = tap.ovn.clone().unwrap();
        assert_eq!(
            joined(ovs_tap_commands(&tap, &ovn, Some("0123456789ab"))),
            [
                "ip tuntap add dev op6789abcdefn1 mode tap",
                "ip link set dev op6789abcdefn1 mtu 1442",
                "ovs-vsctl --timeout=10 --may-exist add-port br-int op6789abcdefn1 -- set Interface op6789abcdefn1 \
                 external_ids:iface-id=opl-01234567-89ab-cdef-0123-456789abcdef-525400123456 \
                 external_ids:attached-mac=\"52:54:00:12:34:56\" external_ids:iface-status=active \
                 external_ids:vm-uuid=01234567-89ab-cdef-0123-456789abcdef external_ids:orbivisor-cluster=0123456789ab",
                "ip link set dev op6789abcdefn1 up",
            ]
        );
        // 태그가 없으면(클러스터 전) 표시를 달지 않는다.
        let untagged = joined(ovs_tap_commands(&tap, &ovn, None));
        assert!(!untagged[2].contains("orbivisor-cluster"), "{untagged:?}");
    }

    /// 계획 67 §9.4: 있는 tap을 Linux 브리지 → `br-int`(떼고, 망 MTU, OVN 칸, 올림)와 거꾸로(OVS 포트를 지우고 브리지 MTU·
    /// master·VLAN·올림). 장치를 새로 만들지 않는다.
    #[test]
    fn relinking_moves_the_tap_without_recreating_it() {
        let vm: Uuid = "01234567-89ab-cdef-0123-456789abcdef".parse().unwrap();
        let mac: MacAddr = "52:54:00:12:34:56".parse().unwrap();
        let plain = Tap {
            ifname: "op6789abcdefn1".into(),
            bridge: "oplmig0".into(),
            vlan: Some(10),
            ovn: None,
            qos: None,
            queues: 1,
            veth: None,
        };
        let sdn = Tap {
            bridge: "br-int".into(),
            vlan: None,
            ovn: Some(OvnPort {
                iface_id: orbivisor_types::sdn::port_name(vm, mac),
                mac,
                vm,
                mtu: Some(1442),
            }),
            ..plain.clone()
        };
        assert_eq!(
            joined(relink_commands(&plain, &sdn, Some("0123456789ab"), None)),
            [
                "ip link set dev op6789abcdefn1 nomaster",
                "ip link set dev op6789abcdefn1 mtu 1442",
                "ovs-vsctl --timeout=10 --may-exist add-port br-int op6789abcdefn1 -- set Interface op6789abcdefn1 \
                 external_ids:iface-id=opl-01234567-89ab-cdef-0123-456789abcdef-525400123456 \
                 external_ids:attached-mac=\"52:54:00:12:34:56\" external_ids:iface-status=active \
                 external_ids:vm-uuid=01234567-89ab-cdef-0123-456789abcdef external_ids:orbivisor-cluster=0123456789ab",
                "ip link set dev op6789abcdefn1 up",
            ]
        );
        assert_eq!(
            joined(relink_commands(&sdn, &plain, None, Some((1, Some(1500))))),
            [
                "ovs-vsctl --timeout=10 --if-exists del-port op6789abcdefn1",
                &address("op6789abcdefn1"),
                "ip link set dev op6789abcdefn1 mtu 1500",
                "ip link set dev op6789abcdefn1 master oplmig0",
                "bridge vlan del dev op6789abcdefn1 vid 1",
                "bridge vlan add dev op6789abcdefn1 vid 10 pvid untagged",
                "ip link set dev op6789abcdefn1 up",
            ]
        );
        assert!(
            !joined(relink_commands(&plain, &sdn, None, None))
                .iter()
                .chain(&joined(relink_commands(
                    &sdn,
                    &plain,
                    None,
                    Some((0, None))
                )))
                .any(|c| c.contains("tuntap") || c.contains("link del"))
        );
    }

    /// 큐가 둘 이상이면 tap을 `multi_queue`로 만든다(Linux 브리지·OVS 모두, 계획 139-1). 큐 하나는 지금 명령 그대로다.
    #[test]
    fn multi_queue_taps() {
        let mq = Tap {
            queues: 4,
            veth: None,
            ..tap(None)
        };
        assert_eq!(
            joined(tap_commands(&mq, 1, None))[0],
            "ip tuntap add dev op0123456789n0 mode tap multi_queue"
        );
        assert_eq!(
            joined(tap_commands(&tap(None), 1, None))[0],
            "ip tuntap add dev op0123456789n0 mode tap"
        );
        let vm = Uuid::nil();
        let ovn = OvnPort {
            iface_id: "p".into(),
            mac: "52:54:00:12:34:56".parse().unwrap(),
            vm,
            mtu: None,
        };
        assert_eq!(
            joined(ovs_tap_commands(&mq, &ovn, None))[0],
            "ip tuntap add dev op0123456789n0 mode tap multi_queue"
        );
        // 런타임 NIC의 큐 수가 tap으로 온다.
        let nic = RuntimeNic {
            mac: ovn.mac,
            model: orbivisor_types::vm::NicModel::Virtio,
            queues: 4,
            backend: NicBackend::Tap {
                ifname: "op0123456789n0".into(),
                bridge: "vmbr0".into(),
                vlan: None,
                mtu: None,
                ovn_port: None,
                qos: None,
            },
        };
        assert_eq!(Tap::from_nic(vm, &nic), Some(mq));
    }

    #[test]
    fn plain_taps_have_no_ovn_port() {
        // 계획 65 전의 런타임 NIC(브리지·VXLAN)는 OVN 칸이 없는 tap이다 — tap 명령도 그대로다.
        let vm = Uuid::nil();
        let nic = RuntimeNic {
            mac: "52:54:00:12:34:56".parse().unwrap(),
            model: orbivisor_types::vm::NicModel::Virtio,
            queues: 1,
            backend: NicBackend::Tap {
                ifname: "op0123456789n0".into(),
                bridge: "vmbr0".into(),
                vlan: Some(10),
                mtu: Some(1450),
                ovn_port: None,
                qos: None,
            },
        };
        assert_eq!(Tap::from_nic(vm, &nic), Some(tap(Some(10))));
        let user = RuntimeNic {
            backend: NicBackend::User,
            ..nic
        };
        assert_eq!(Tap::from_nic(vm, &user), None);
    }

    #[test]
    fn reads_ovn_installed_and_ovs_ports() {
        assert!(ovn_installed("\"true\"\n"));
        assert!(!ovn_installed(""));
        assert!(!ovn_installed("\"false\"\n"));
        let links: Vec<Link> = serde_json::from_str(
            r#"[{"ifname":"op0123456789n0","master":"ovs-system"},{"ifname":"op0123456789n1","master":"vmbr0"},{"ifname":"op0123456789n2"}]"#,
        )
        .unwrap();
        let ovs: Vec<bool> = links.iter().map(Link::is_ovs_port).collect();
        assert_eq!(ovs, [true, false, false]);
    }

    fn joined(cmds: Vec<(&'static str, Vec<String>)>) -> Vec<String> {
        cmds.into_iter()
            .map(|(p, a)| format!("{p} {}", a.join(" ")))
            .collect()
    }

    /// 컨테이너의 NIC: 장치 만들기만 veth로 바뀌고 나머지는 tap과 같다. 안쪽 끝도 같은 MTU·스펙의 MAC이다.
    #[test]
    fn a_container_nic_is_a_veth_pair() {
        let plain = tap(Some(30));
        let veth = Tap {
            veth: Some(Veth {
                peer: "oc1n0".into(),
                mac: "52:54:00:00:00:07".parse().unwrap(),
            }),
            ..plain.clone()
        };
        let (a, b) = (
            tap_commands(&plain, 1, Some(1450)),
            tap_commands(&veth, 1, Some(1450)),
        );
        assert_eq!(a[1..], b[1..]);
        assert_eq!(
            b[0].1.join(" "),
            format!(
                "link add dev {} type veth peer name oc1n0 address 52:54:00:00:00:07 mtu 1450",
                veth.ifname
            )
        );
        assert!(!tap_commands(&veth, 1, None)[0].1.join(" ").contains("mtu"));
    }

    fn address(dev: &str) -> String {
        format!("ip link set dev {dev} address {}", high_mac(dev))
    }

    #[test]
    fn taps_have_their_own_high_mac() {
        let (a, b) = (high_mac("op0123456789n0"), high_mac("op0123456789n1"));
        assert_ne!(a, b);
        for mac in [a, b] {
            assert!(
                mac.starts_with("fe:") && mac.parse::<MacAddr>().is_ok(),
                "{mac}"
            );
        }
    }

    #[test]
    fn plain_tap_joins_the_bridge() {
        assert_eq!(
            joined(tap_commands(&tap(None), 1, None)),
            [
                "ip tuntap add dev op0123456789n0 mode tap",
                &address("op0123456789n0"),
                "ip link set dev op0123456789n0 master vmbr0",
                "ip link set dev op0123456789n0 up",
            ]
        );
    }

    #[test]
    fn vlan_tap_replaces_the_default_pvid() {
        assert_eq!(
            joined(tap_commands(&tap(Some(10)), 1, None)),
            [
                "ip tuntap add dev op0123456789n0 mode tap",
                &address("op0123456789n0"),
                "ip link set dev op0123456789n0 master vmbr0",
                "bridge vlan del dev op0123456789n0 vid 1",
                "bridge vlan add dev op0123456789n0 vid 10 pvid untagged",
                "ip link set dev op0123456789n0 up",
            ]
        );
        // 브리지에 기본 VLAN이 없거나(0) 같은 VLAN이면 지울 것이 없다.
        for pvid in [0, 10] {
            let cmds = joined(tap_commands(&tap(Some(10)), pvid, None));
            assert!(!cmds.iter().any(|c| c.contains("vlan del")), "{cmds:?}");
        }
    }

    #[test]
    fn tap_takes_the_bridge_mtu_before_joining() {
        assert_eq!(
            joined(tap_commands(&tap(None), 1, Some(1450))),
            [
                "ip tuntap add dev op0123456789n0 mode tap",
                &address("op0123456789n0"),
                "ip link set dev op0123456789n0 mtu 1450",
                "ip link set dev op0123456789n0 master vmbr0",
                "ip link set dev op0123456789n0 up",
            ]
        );
    }

    #[test]
    fn parses_bridges() {
        let json = r#"[
            {"ifindex":2,"ifname":"vmbr0","mtu":1500,"linkinfo":{"info_kind":"bridge","info_data":{"vlan_filtering":1,"vlan_default_pvid":1}}},
            {"ifindex":3,"ifname":"br-plain","mtu":1450,"linkinfo":{"info_kind":"bridge","info_data":{"vlan_filtering":0,"vlan_default_pvid":1}}},
            {"ifindex":4,"ifname":"br-nopvid","linkinfo":{"info_kind":"bridge","info_data":{"vlan_filtering":1}}}
        ]"#;
        assert_eq!(
            parse_bridges(json).unwrap(),
            [
                Bridge {
                    info: BridgeInfo {
                        name: "vmbr0".into(),
                        vlan_filtering: true
                    },
                    default_pvid: 1,
                    mtu: Some(1500),
                },
                Bridge {
                    info: BridgeInfo {
                        name: "br-plain".into(),
                        vlan_filtering: false
                    },
                    default_pvid: 1,
                    mtu: Some(1450),
                },
                Bridge {
                    info: BridgeInfo {
                        name: "br-nopvid".into(),
                        vlan_filtering: true
                    },
                    default_pvid: 1,
                    mtu: None,
                },
            ]
        );
        assert!(parse_bridges("[]").unwrap().is_empty());
        // 브리지를 만든 적 없는 노드(커널 모듈 `bridge`가 아직 없다)
        assert!(parse_bridges("[{},{},{}]").unwrap().is_empty());
        assert!(foreign_bridges("[{},{}]", None).unwrap().is_empty());
        assert!(parse_overlay_links("[]", "[{},{}]").unwrap().is_empty());
        assert!(parse_bridges("not json").is_err());
    }

    #[test]
    fn netns_prefixes_every_command() {
        assert_eq!(
            netns_args(Some("ns1"), &["-j", "link", "show"]),
            ["-n", "ns1", "-j", "link", "show"]
        );
        assert_eq!(netns_args(None, &["link", "show"]), ["link", "show"]);
    }

    const ALIAS: &str = "opl:0123456789ab";

    fn overlay(peers: &[&str]) -> Overlay {
        Overlay {
            vni: 100,
            mtu: 1450,
            local: "10.0.0.1".parse().unwrap(),
            peers: peers.iter().map(|p| p.parse().unwrap()).collect(),
            vteps: Vec::new(),
        }
    }

    /// 시험용 장치 하나: `ip -j link show`의 항목(iproute2 6.x 모양), 브리지인지, VXLAN이면
    /// `ip -d -o link show dev NAME`의 줄
    struct Dev {
        json: String,
        bridge: bool,
        vxlan: Option<String>,
    }

    fn plain_dev(json: &str) -> Dev {
        Dev {
            json: json.into(),
            bridge: false,
            vxlan: None,
        }
    }

    fn bridge_dev(name: &str, alias: &str, mtu: u32) -> Dev {
        Dev {
            json: format!(
                r#"{{"ifindex":7,"ifname":"{name}","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"mtu":{mtu},"qdisc":"noqueue","operstate":"UP","linkmode":"DEFAULT","group":"default","txqlen":1000,"link_type":"ether","address":"5a:1e:2b:3c:4d:5e","broadcast":"ff:ff:ff:ff:ff:ff","ifalias":"{alias}"}}"#
            ),
            bridge: true,
            vxlan: None,
        }
    }

    /// Ubuntu iproute2 6.1(fan 패치)처럼 `fan-map`이 낀 줄
    fn vxlan_dev(name: &str, alias: &str, master: &str, id: u32, local: &str, mtu: u32) -> Dev {
        Dev {
            json: format!(
                r#"{{"ifindex":8,"ifname":"{name}","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"mtu":{mtu},"qdisc":"noqueue","master":"{master}","operstate":"UNKNOWN","linkmode":"DEFAULT","group":"default","txqlen":1000,"link_type":"ether","address":"8e:01:02:03:04:05","broadcast":"ff:ff:ff:ff:ff:ff","ifalias":"{alias}"}}"#
            ),
            bridge: false,
            vxlan: Some(format!(
                r"8: {name}: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu {mtu} qdisc noqueue master {master} state UNKNOWN mode DEFAULT group default qlen 1000\    link/ether 8e:01:02:03:04:05 brd ff:ff:ff:ff:ff:ff promiscuity 1  allmulti 1 minmtu 68 maxmtu 65535 \    vxlan id {id} fan-map local {local} srcport 0 0 dstport 4789 ttl auto ageing 300 udpcsum noudp6zerocsumtx noudp6zerocsumrx \    bridge_slave state forwarding priority 32 cost 100 \    alias {alias}"
            )),
        }
    }

    fn links(devs: &[Dev]) -> Vec<OverlayLink> {
        let json = |ds: Vec<&Dev>| {
            let items: Vec<&str> = ds.iter().map(|d| d.json.as_str()).collect();
            format!("[{}]", items.join(","))
        };
        let mut found = parse_overlay_links(
            &json(devs.iter().collect()),
            &json(devs.iter().filter(|d| d.bridge).collect()),
        )
        .unwrap();
        for (link, dev) in found.iter_mut().zip(devs) {
            if let Some(text) = &dev.vxlan {
                add_vxlan_details(link, text);
            }
        }
        found
    }

    // Ubuntu 24.04 CI의 실제 출력(`info: Using default fan map value (33)`은 stderr로 간다)
    const TXT_O: &str = r"3: oplx7: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1450 qdisc noqueue master oplv7 state UNKNOWN mode DEFAULT group default qlen 1000\    link/ether 12:4b:51:3a:e4:22 brd ff:ff:ff:ff:ff:ff promiscuity 1  allmulti 1 minmtu 68 maxmtu 65535 \    vxlan id 7 fan-map local 10.1.1.1 srcport 0 0 dstport 4789 ttl auto ageing 300 udpcsum noudp6zerocsumtx noudp6zerocsumrx \    bridge_slave state forwarding priority 32 cost 100 hairpin off guard off root_block off fastleave off learning on flood on port_id 0x8001 port_no 0x1 designated_port 32769 designated_cost 0 designated_bridge 8000.12:4b:51:3a:e4:22 designated_root 8000.12:4b:51:3a:e4:22 hold_timer    0.00 message_age_timer    0.00 forward_delay_timer   14.94 topology_change_ack 0 config_pending 0 proxy_arp off proxy_arp_wifi off mcast_router 1 mcast_fast_leave off mcast_flood on bcast_flood on mcast_to_unicast off neigh_suppress off group_fwd_mask 0 group_fwd_mask_str 0x0 vlan_tunnel off isolated off locked off addrgenmode eui64 numtxqueues 1 numrxqueues 1 gso_max_size 65536 gso_max_segs 65535 tso_max_size 65536 tso_max_segs 65535 gro_max_size 65536 \    alias opl:abc
";
    const TXT_V6: &str = "4: oplx8: <BROADCAST,MULTICAST> mtu 1500 qdisc noop state DOWN mode DEFAULT group default qlen 1000
    link/ether ae:d5:1f:26:19:47 brd ff:ff:ff:ff:ff:ff promiscuity 0  allmulti 0 minmtu 68 maxmtu 65535 
    vxlan id 8 fan-map local fd00::1 srcport 0 0 dstport 4789 ttl auto ageing 300 udpcsum noudp6zerocsumtx noudp6zerocsumrx addrgenmode eui64 numtxqueues 1 numrxqueues 1 gso_max_size 65536 gso_max_segs 65535 tso_max_size 65536 tso_max_segs 65535 gro_max_size 65536 
";
    const TXT_BRIDGE: &str = r"2: oplv7: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1450 qdisc noqueue state UP mode DEFAULT group default qlen 1000\    link/ether 12:4b:51:3a:e4:22 brd ff:ff:ff:ff:ff:ff promiscuity 0  allmulti 0 minmtu 68 maxmtu 65535 \    bridge forward_delay 1500 hello_time 200 max_age 2000 ageing_time 30000 stp_state 0 priority 32768 vlan_filtering 0 vlan_protocol 802.1Q bridge_id 8000.12:4b:51:3a:e4:22 addrgenmode eui64 numtxqueues 1 numrxqueues 1 \    alias opl:abc
";
    const TXT_TAP: &str = r"9: oplx9: <BROADCAST,MULTICAST> mtu 1500 qdisc noop state DOWN mode DEFAULT group default qlen 1000\    link/ether 6a:0b:1c:2d:3e:4f brd ff:ff:ff:ff:ff:ff promiscuity 0  allmulti 0 minmtu 68 maxmtu 65521 \    tun type tap pi off vnet_hdr off persist on addrgenmode eui64 numtxqueues 1 numrxqueues 1
";
    const JSON_V: &str = r#"[{"ifindex":3,"ifname":"oplx7","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"mtu":1450,"qdisc":"noqueue","master":"oplv7","operstate":"UNKNOWN","linkmode":"DEFAULT","group":"default","txqlen":1000,"link_type":"ether","address":"12:4b:51:3a:e4:22","broadcast":"ff:ff:ff:ff:ff:ff","ifalias":"opl:abc"}]"#;
    const JSON_B: &str = r#"[{"ifindex":2,"ifname":"oplv7","flags":["BROADCAST","MULTICAST","UP","LOWER_UP"],"mtu":1450,"qdisc":"noqueue","operstate":"UP","linkmode":"DEFAULT","group":"default","txqlen":1000,"link_type":"ether","address":"12:4b:51:3a:e4:22","broadcast":"ff:ff:ff:ff:ff:ff","ifalias":"opl:abc"}]"#;

    fn attrs(id: u32, local: &str, port: u16) -> VxlanAttrs {
        VxlanAttrs {
            id: Some(id),
            local: Some(local.parse().unwrap()),
            port: Some(port),
        }
    }

    #[test]
    fn parses_vxlan_details_with_and_without_fan_map() {
        // `-o` 한 줄, 여러 줄(IPv6)
        assert_eq!(parse_vxlan_details(TXT_O), Some(attrs(7, "10.1.1.1", 4789)));
        assert_eq!(parse_vxlan_details(TXT_V6), Some(attrs(8, "fd00::1", 4789)));
        // 호스트 이름공간에서는 `fan-map`이 없기도 하다. 이름 뒤에 "@dev"가 붙어도 된다.
        let plain = TXT_O
            .replace(" fan-map", "")
            .replace("3: oplx7:", "3: oplx7@eth0:");
        assert_eq!(
            parse_vxlan_details(&plain),
            Some(attrs(7, "10.1.1.1", 4789))
        );
        // stdout에 fan 안내가 섞여도 된다.
        let info = format!("info: Using default fan map value (33)\n{TXT_O}");
        assert_eq!(parse_vxlan_details(&info), Some(attrs(7, "10.1.1.1", 4789)));
        // local이 없으면 None
        let no_local = TXT_O.replace("local 10.1.1.1 ", "");
        assert_eq!(parse_vxlan_details(&no_local).unwrap().local, None);
        // `vxlan` 단락이 없으면 VXLAN 장치가 아니다(브리지, tap, 빈 출력).
        assert_eq!(parse_vxlan_details(TXT_BRIDGE), None);
        assert_eq!(parse_vxlan_details(TXT_TAP), None);
        assert_eq!(parse_vxlan_details(""), None);
    }

    #[test]
    fn parses_managed_links_only() {
        // CI에서 실제로 받은 출력. 목록만으로는 브리지만 종류를 안다.
        let mut found = parse_overlay_links(
            &format!(
                "[{},{}]",
                &JSON_B[1..JSON_B.len() - 1],
                &JSON_V[1..JSON_V.len() - 1]
            ),
            JSON_B,
        )
        .unwrap();
        let bridge = OverlayLink {
            ifname: "oplv7".into(),
            kind: Some("bridge".into()),
            alias: Some("opl:abc".into()),
            mtu: 1450,
            master: None,
            up: true,
            vxlan: None,
            ports: vec!["oplx7".into()],
        };
        let mut device = OverlayLink {
            ifname: "oplx7".into(),
            kind: None,
            alias: Some("opl:abc".into()),
            mtu: 1450,
            master: Some("oplv7".into()),
            up: true,
            vxlan: None,
            ports: vec![],
        };
        assert_eq!(found, [bridge.clone(), device.clone()]);
        // 장치 하나의 `ip -d -o link show dev oplx7`로 VXLAN인 것을 안다.
        add_vxlan_details(&mut found[1], TXT_O);
        device.kind = Some("vxlan".into());
        device.vxlan = Some(attrs(7, "10.1.1.1", 4789));
        assert_eq!(found, [bridge, device]);
        // VXLAN 단락이 없는 글이면 종류를 모르는 채로 둔다(tap 따위, 다시 만든다).
        let mut tap = found[1].clone();
        tap.kind = None;
        tap.vxlan = None;
        add_vxlan_details(&mut tap, TXT_TAP);
        assert_eq!((tap.kind, tap.vxlan), (None, None));
        // 관리 이름이 아닌 장치는 모양을 따지지 않는다.
        let all = format!(
            r#"[{{"ifindex":1,"ifname":"lo","flags":["LOOPBACK","UP","LOWER_UP"],"mtu":65536}},
                {{"ifindex":2,"ifname":"eth0","flags":"weird"}},
                {{"ifindex":3,"ifname":"oplv","mtu":1500}},
                {}]"#,
            vxlan_dev("oplx200", "opl:other", "oplv200", 200, "fd00::1", 9000).json
        );
        let found = parse_overlay_links(&all, "").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, None);
        assert_eq!(found[0].mtu, 9000);
        // alias·flags가 없는 장치(내려가 있음)
        let bare = links(&[plain_dev(
            r#"{"ifname":"oplv5","mtu":1500,"flags":["BROADCAST"]}"#,
        )]);
        assert_eq!(bare[0].alias, None);
        assert_eq!(bare[0].kind, None);
        assert!(!bare[0].up);
        assert!(parse_overlay_links("not json", "[]").is_err());
        assert!(parse_overlay_links("[]", "not json").is_err());
    }

    #[test]
    fn unreadable_details_fail_only_their_network() {
        let unreadable = BTreeMap::from([(
            "oplx100".to_string(),
            "ip failed: killed by signal 11".to_string(),
        )]);
        assert_eq!(
            unreadable_error(&overlay(&[]), &unreadable).as_deref(),
            Some("cannot read details of oplx100: ip failed: killed by signal 11")
        );
        let other = Overlay {
            vni: 200,
            ..overlay(&[])
        };
        assert_eq!(unreadable_error(&other, &unreadable), None);
        assert_eq!(unreadable_error(&overlay(&[]), &BTreeMap::new()), None);
    }

    #[test]
    fn empty_stderr_falls_back_to_the_exit_status() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::ExitStatus;
        assert_eq!(
            failure_text(b"Cannot find device \"x\"\n", ExitStatus::from_raw(1 << 8)),
            "Cannot find device \"x\""
        );
        assert_eq!(
            failure_text(b"", ExitStatus::from_raw(1 << 8)),
            "exit status 1"
        );
        assert_eq!(
            failure_text(b" \n", ExitStatus::from_raw(2 << 8)),
            "exit status 2"
        );
        // 세그폴트(셸에서는 종료 139), core dump 비트가 있어도 같다.
        assert_eq!(
            failure_text(b"", ExitStatus::from_raw(11)),
            "killed by signal 11"
        );
        assert_eq!(
            failure_text(b"", ExitStatus::from_raw(11 | 0x80)),
            "killed by signal 11"
        );
    }

    #[test]
    fn creates_missing_devices() {
        let plan = device_plan(ALIAS, &overlay(&[]), &[]).unwrap();
        assert_eq!(
            joined(plan.cmds),
            [
                "ip link add name oplv100 type bridge",
                "ip link set dev oplv100 mtu 1450 alias opl:0123456789ab up",
                "ip link add name oplx100 type vxlan id 100 local 10.0.0.1 dstport 4789",
                "ip link set dev oplx100 mtu 1450 master oplv100 alias opl:0123456789ab up",
            ]
        );
        assert_eq!(plan.created, ["oplv100", "oplx100"]);
    }

    #[test]
    fn rollback_removes_only_the_links_added_so_far() {
        let cmds = device_plan(ALIAS, &overlay(&[]), &[]).unwrap().cmds;
        assert!(rollback_links(&cmds[..0]).is_empty());
        // 브리지를 만들고 alias를 붙이다 실패
        assert_eq!(rollback_links(&cmds[..1]), ["oplv100"]);
        // VXLAN 장치를 만들다 실패하면 그 장치는 없다.
        assert_eq!(rollback_links(&cmds[..2]), ["oplv100"]);
        assert_eq!(rollback_links(&cmds[..3]), ["oplx100", "oplv100"]);
        // 이미 있던 장치를 지우는 명령만 했으면 지울 것이 없다.
        let existing = links(&[
            bridge_dev("oplv100", ALIAS, 1450),
            vxlan_dev("oplx100", ALIAS, "oplv100", 100, "10.0.0.9", 1450),
        ]);
        let cmds = device_plan(ALIAS, &overlay(&[]), &existing).unwrap().cmds;
        assert_eq!(joined(cmds[..1].to_vec()), ["ip link del dev oplx100"]);
        assert!(rollback_links(&cmds[..1]).is_empty());
    }

    #[test]
    fn matching_devices_need_nothing() {
        let existing = links(&[
            bridge_dev("oplv100", ALIAS, 1450),
            vxlan_dev("oplx100", ALIAS, "oplv100", 100, "10.0.0.1", 1450),
        ]);
        let plan = device_plan(ALIAS, &overlay(&[]), &existing).unwrap();
        assert!(plan.cmds.is_empty(), "{:?}", plan.cmds);
        assert!(plan.created.is_empty());
    }

    #[test]
    fn mtu_and_down_devices_are_adjusted_in_place() {
        let mut existing = links(&[
            bridge_dev("oplv100", ALIAS, 1500),
            vxlan_dev("oplx100", ALIAS, "oplv100", 100, "10.0.0.1", 1500),
        ]);
        existing[1].up = false;
        let plan = device_plan(ALIAS, &overlay(&[]), &existing).unwrap();
        assert_eq!(
            joined(plan.cmds),
            [
                "ip link set dev oplv100 mtu 1450",
                "ip link set dev oplx100 mtu 1450",
                "ip link set dev oplx100 up",
            ]
        );
        assert!(plan.created.is_empty());
    }

    #[test]
    fn mismatched_vxlan_is_recreated() {
        let recreate = [
            "ip link del dev oplx100",
            "ip link add name oplx100 type vxlan id 100 local 10.0.0.1 dstport 4789",
            "ip link set dev oplx100 mtu 1450 master oplv100 alias opl:0123456789ab up",
        ];
        for vxlan in [
            vxlan_dev("oplx100", ALIAS, "oplv100", 100, "10.0.0.9", 1450),
            vxlan_dev("oplx100", ALIAS, "oplv100", 101, "10.0.0.1", 1450),
            vxlan_dev("oplx100", ALIAS, "vmbr0", 100, "10.0.0.1", 1450),
            {
                let mut d = vxlan_dev("oplx100", ALIAS, "oplv100", 100, "10.0.0.1", 1450);
                d.vxlan = d.vxlan.map(|t| t.replace("dstport 4789", "dstport 8472"));
                d
            },
        ] {
            let existing = links(&[bridge_dev("oplv100", ALIAS, 1450), vxlan]);
            let plan = device_plan(ALIAS, &overlay(&[]), &existing).unwrap();
            assert_eq!(joined(plan.cmds), recreate);
            assert_eq!(plan.created, ["oplx100"]);
        }
        // 브리지가 브리지가 아니면 둘 다 다시 만든다.
        let existing = links(&[
            vxlan_dev("oplv100", ALIAS, "x", 1, "10.0.0.1", 1450),
            vxlan_dev("oplx100", ALIAS, "oplv100", 100, "10.0.0.1", 1450),
        ]);
        let plan = device_plan(ALIAS, &overlay(&[]), &existing).unwrap();
        assert_eq!(
            joined(plan.cmds)[..2],
            ["ip link del dev oplx100", "ip link del dev oplv100"]
        );
        assert_eq!(plan.created, ["oplv100", "oplx100"]);
    }

    #[test]
    fn only_my_managed_bridges_take_taps() {
        let json = r#"[
            {"ifindex":2,"ifname":"vmbr0","mtu":1500},
            {"ifindex":3,"ifname":"oplv1","mtu":1450,"ifalias":"opl:0123456789ab"},
            {"ifindex":4,"ifname":"oplv2","mtu":1450,"ifalias":"opl:other"},
            {"ifindex":5,"ifname":"oplv3","mtu":1500},
            {"ifindex":6,"ifname":"oplvx","mtu":1500,"ifalias":"admin"}
        ]"#;
        let names = |a: &[&str]| a.iter().map(|n| n.to_string()).collect::<BTreeSet<_>>();
        // 남의 것과 만들다 멈춘 것(alias 없음)은 뺀다. 관리 이름이 아니면 상관없다.
        assert_eq!(
            foreign_bridges(json, Some("0123456789ab")).unwrap(),
            names(&["oplv2", "oplv3"])
        );
        // 태그가 없으면(위트니스, 클러스터 전) 관리 이름 브리지는 모두 뺀다.
        assert_eq!(
            foreign_bridges(json, None).unwrap(),
            names(&["oplv1", "oplv2", "oplv3"])
        );
        assert!(foreign_bridges("not json", None).is_err());
    }

    #[test]
    fn foreign_devices_are_left_alone() {
        for existing in [
            links(&[bridge_dev("oplv100", "opl:other", 1450)]),
            links(&[vxlan_dev(
                "oplx100", "admin", "oplv100", 100, "10.0.0.1", 1450,
            )]),
            // alias가 없어도 포트가 있으면 누가 쓰는 장치다.
            links(&[
                plain_dev(r#"{"ifname":"oplv100","mtu":1450}"#),
                plain_dev(r#"{"ifname":"eth1","mtu":1500,"master":"oplv100"}"#),
            ]),
            // alias도 포트도 없어도 올라가 있으면 남의 것이다(opld는 alias와 up을 한 명령으로 준다).
            links(&[plain_dev(
                r#"{"ifname":"oplv100","mtu":1450,"flags":["BROADCAST","MULTICAST","UP"]}"#,
            )]),
        ] {
            let err = device_plan(ALIAS, &overlay(&[]), &existing).unwrap_err();
            assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
        }
    }

    #[test]
    fn half_made_devices_are_recreated() {
        // 만들고 alias를 붙이기 전에 멈춘 브리지(alias도 포트도 없음)
        let existing = links(&[plain_dev(
            r#"{"ifname":"oplv100","mtu":1500,"flags":["BROADCAST"]}"#,
        )]);
        let plan = device_plan(ALIAS, &overlay(&[]), &existing).unwrap();
        assert_eq!(
            joined(plan.cmds)[..2],
            [
                "ip link del dev oplv100",
                "ip link add name oplv100 type bridge"
            ]
        );
        assert_eq!(plan.created, ["oplv100", "oplx100"]);
        // 브리지는 내 것이고 VXLAN 장치만 alias 없이 내려간 채 남은 경우
        let mut existing = links(&[
            bridge_dev("oplv100", ALIAS, 1450),
            vxlan_dev("oplx100", "", "oplv100", 100, "10.0.0.1", 1450),
        ]);
        existing[1].up = false;
        let plan = device_plan(ALIAS, &overlay(&[]), &existing).unwrap();
        assert_eq!(
            joined(plan.cmds),
            [
                "ip link del dev oplx100",
                "ip link add name oplx100 type vxlan id 100 local 10.0.0.1 dstport 4789",
                "ip link set dev oplx100 mtu 1450 master oplv100 alias opl:0123456789ab up",
            ]
        );
        assert_eq!(plan.created, ["oplx100"]);
    }

    #[test]
    fn ipv6_local_is_compared() {
        let mut o = overlay(&[]);
        o.local = "fd00::1".parse().unwrap();
        let existing = links(&[
            bridge_dev("oplv100", ALIAS, 1450),
            vxlan_dev("oplx100", ALIAS, "oplv100", 100, "fd00:0::1", 1450),
        ]);
        assert!(device_plan(ALIAS, &o, &existing).unwrap().cmds.is_empty());
        assert_eq!(
            joined(device_plan(ALIAS, &o, &[]).unwrap().cmds)[2],
            "ip link add name oplx100 type vxlan id 100 local fd00::1 dstport 4789"
        );
    }

    #[test]
    fn peers_of_another_family_are_skipped() {
        let (peers, skipped) = usable_peers(&overlay(&[
            "10.0.0.3", "fd00::2", "10.0.0.1", "10.0.0.2", "10.0.0.3",
        ]));
        assert_eq!(
            peers.into_iter().collect::<Vec<_>>(),
            [
                "10.0.0.2".parse::<IpAddr>().unwrap(),
                "10.0.0.3".parse().unwrap()
            ]
        );
        assert_eq!(skipped, ["fd00::2".parse::<IpAddr>().unwrap()]);
    }

    #[test]
    fn parses_fdb_default_destinations() {
        let json = r#"[
            {"mac":"00:00:00:00:00:00","dst":"10.0.0.2","flags":["self"],"state":"permanent"},
            {"mac":"00:00:00:00:00:00","dst":"fd00::2","flags":["self"],"state":"permanent"},
            {"mac":"52:54:00:12:34:56","dst":"10.0.0.3","flags":["self"],"state":""},
            {"mac":"8e:01:02:03:04:05","master":"oplv100","flags":[],"state":"permanent"},
            {"mac":"00:00:00:00:00:00","flags":["self"],"state":"permanent"}
        ]"#;
        assert_eq!(
            parse_fdb_dsts(json)
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>(),
            [
                "10.0.0.2".parse::<IpAddr>().unwrap(),
                "fd00::2".parse().unwrap()
            ]
        );
        assert!(parse_fdb_dsts("[]").unwrap().is_empty());
        assert!(parse_fdb_dsts("").unwrap().is_empty());
        assert!(parse_fdb_dsts("{").is_err());
    }

    #[test]
    fn fdb_is_brought_to_the_peers() {
        let set = |a: &[&str]| {
            a.iter()
                .map(|p| p.parse().unwrap())
                .collect::<BTreeSet<IpAddr>>()
        };
        assert_eq!(
            joined(fdb_commands(
                "oplx100",
                &set(&["10.0.0.2", "10.0.0.9"]),
                &set(&["10.0.0.2", "10.0.0.3"])
            )),
            [
                "bridge fdb append 00:00:00:00:00:00 dev oplx100 dst 10.0.0.3",
                "bridge fdb del 00:00:00:00:00:00 dev oplx100 dst 10.0.0.9",
            ]
        );
        assert!(fdb_commands("oplx100", &set(&["10.0.0.2"]), &set(&["10.0.0.2"])).is_empty());
    }

    #[test]
    fn only_my_unwanted_devices_are_stale() {
        let existing = links(&[
            bridge_dev("oplv100", ALIAS, 1450),
            vxlan_dev("oplx100", ALIAS, "oplv100", 100, "10.0.0.1", 1450),
            bridge_dev("oplv200", ALIAS, 1450),
            vxlan_dev("oplx200", ALIAS, "oplv200", 200, "10.0.0.1", 1450),
            bridge_dev("oplv300", "opl:other", 1450),
            vxlan_dev("oplx300", "opl:other", "oplv300", 300, "10.0.0.1", 1450),
        ]);
        assert_eq!(
            stale_devices(ALIAS, &existing, &[overlay(&[])]),
            (vec!["oplx200".to_string(), "oplv200".to_string()], vec![])
        );
        assert_eq!(
            stale_devices(ALIAS, &existing, &[]).0,
            ["oplx100", "oplx200", "oplv100", "oplv200"]
        );
    }

    #[test]
    fn bridges_that_still_have_ports_are_kept() {
        // oplv100에는 VM tap이 남아 있다(자기 oplx100은 포트로 치지 않는다).
        let existing = links(&[
            bridge_dev("oplv100", ALIAS, 1450),
            vxlan_dev("oplx100", ALIAS, "oplv100", 100, "10.0.0.1", 1450),
            plain_dev(r#"{"ifname":"op0123456789n0","mtu":1450,"master":"oplv100"}"#),
            bridge_dev("oplv200", ALIAS, 1450),
            vxlan_dev("oplx200", ALIAS, "oplv200", 200, "10.0.0.1", 1450),
        ]);
        assert_eq!(existing[0].ports, ["oplx100", "op0123456789n0"]);
        assert_eq!(
            stale_devices(ALIAS, &existing, &[]),
            (
                vec!["oplx200".to_string(), "oplv200".to_string()],
                vec!["bridge oplv100 still has ports: op0123456789n0".to_string()]
            )
        );
    }
}
