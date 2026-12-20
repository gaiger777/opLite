//! 노드 내장 DHCP 에이전트(계획 107 §5). 커널 네트워크(브리지·VXLAN) VM NIC 가운데 DHCP 서브넷의 IPAM 주소가 있는 것
//! ([`NetworkSpec::kernel_dhcp`])마다, 그 tap이 이 노드에 있으면 `AF_PACKET` 소켓을 열고 그 NIC의 주소만 답한다
//! (`orbivisor_driver::dhcp`). VM·네트워크가 바뀌면(Raft watch), VM을 켜면(reconciler가 깨움), tap 작업이 끝나면, 그리고
//! 60초마다 대상 집합을 다시 맞춘다. 소켓을 열지 못한 tap은 노드 상태 `dhcp.errors`에 쓴다(바뀔 때만). Linux에서만 띄운다.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::dhcp::{DhcpSocket, Lease, serve};
use orbivisor_types::ipam::server_mac;
use orbivisor_types::network::{Network, NetworkSpec, USER_NETWORK, tap_name};
use orbivisor_types::node::DhcpStatus;
use orbivisor_types::resource::Kind;
use orbivisor_types::vm::{Vm, VmSpec};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use uuid::Uuid;

/// 바뀐 것이 없어도 대상을 다시 맞추는 간격(tap이 새로 생겼을 때 — 이주로 받은 VM 등)
const DHCP_REFRESH: Duration = Duration::from_secs(60);
/// VM·네트워크가 잇따라 바뀌면 이만큼 모아 한 번에 맞춘다.
const DEBOUNCE: Duration = Duration::from_millis(200);

/// 이 노드(`me`)에서 답할 tap마다 그 임대. VM이 다른 노드에 있다고 적힌 것(`status.node`, 없으면 `spec.node`)은 뺀다 —
/// 남은 것 가운데 tap이 이 노드에 실제로 있는 것만 연다. 템플릿·user NIC·MAC 없는 NIC·SDN NIC·서브넷이 DHCP가 아니거나
/// IPv4 주소가 없는 NIC는 대상이 아니다. MTU는 네트워크의 것(VXLAN), 없으면 노드 브리지의 것(`bridge_mtu`)이다.
pub fn targets(
    me: Uuid,
    vms: &[Vm],
    networks: &[Network],
    bridge_mtu: impl Fn(&str) -> Option<u16>,
) -> BTreeMap<String, Lease> {
    let by_name: BTreeMap<&str, &Network> = networks.iter().map(|n| (n.name.as_str(), n)).collect();
    let mut out = BTreeMap::new();
    for vm in vms {
        if vm.spec.template || vm.status.node.or(vm.spec.node).is_some_and(|n| n != me) {
            continue;
        }
        for (i, nic) in vm.spec.nics.iter().enumerate() {
            if nic.network == USER_NETWORK {
                continue;
            }
            let (Some(net), Some(mac)) = (by_name.get(nic.network.as_str()), nic.mac) else {
                continue;
            };
            let Some((ip, subnet)) = net.spec.kernel_dhcp(&nic.ips) else {
                continue;
            };
            let v4 = |a: IpAddr| match a {
                IpAddr::V4(a) => Some(a),
                IpAddr::V6(_) => None,
            };
            out.insert(
                tap_name(vm.id, i),
                Lease {
                    mac,
                    ip,
                    prefix: subnet.cidr.prefix,
                    gateway: net.spec.advertised_gateway(subnet, false).and_then(v4),
                    dns: subnet.dns_servers.iter().copied().filter_map(v4).collect(),
                    mtu: net
                        .spec
                        .mtu()
                        .or_else(|| bridge_mtu(&net.spec.bridge_name())),
                    hostname: vm.name.clone(),
                    server_id: v4(subnet.gateway()).unwrap_or(Ipv4Addr::UNSPECIFIED),
                    server_mac: server_mac(net.id),
                },
            );
        }
    }
    out
}

/// 노드 브리지의 MTU(`/sys/class/net/<bridge>/mtu`). 읽지 못하면 None(옵션 26을 보내지 않는다).
fn bridge_mtu(bridge: &str) -> Option<u16> {
    std::fs::read_to_string(format!("/sys/class/net/{bridge}/mtu"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// 답하고 있는 tap 하나
struct Served {
    lease: Lease,
    task: JoinHandle<()>,
}

/// 내장 DHCP 에이전트 작업
pub struct DhcpAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl DhcpAgent {
    /// `wake`는 reconciler가 VM을 켠 뒤(tap이 생긴 뒤) 깨우는 알림이다.
    pub fn spawn(cluster: Arc<Cluster>, wake: Arc<Notify>) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(cluster, wake, rx)),
        }
    }

    /// 멈춘다(tap 작업과 소켓을 닫는다 — 노드 상태는 그대로 둔다).
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(cluster: Arc<Cluster>, wake: Arc<Notify>, mut shutdown: oneshot::Receiver<()>) {
    let me = cluster.id().0;
    let mut served: BTreeMap<String, Served> = BTreeMap::new();
    // 마지막으로 쓴(또는 처음 읽은) 노드 상태. 같으면 쓰지 않는다.
    let mut written: Option<Option<DhcpStatus>> = None;
    let mut interval = tokio::time::interval(DHCP_REFRESH);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut watch = None;
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = interval.tick() => {}
            () = wake.notified() => {}
            () = changed(&mut watch) => {
                tokio::select! {
                    _ = &mut shutdown => break,
                    () = tokio::time::sleep(DEBOUNCE) => {}
                }
                watch = None;
            }
        }
        // 이번에 읽을 목록 뒤의 변경을 놓치지 않게 먼저 구독한다.
        if watch.is_none() {
            watch = cluster
                .list::<VmSpec>()
                .ok()
                .and_then(|(revision, _)| cluster.watch(revision).ok());
        }
        let status = match reconcile(&cluster, me, &mut served, &wake) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "cannot read cluster state for the built-in DHCP server");
                continue;
            }
        };
        if written.as_ref() == Some(&status) {
            continue;
        }
        let result = crate::bootstrap::update_node_status(&cluster, |s| {
            if s.dhcp == status {
                return false;
            }
            s.dhcp = status.clone();
            true
        })
        .await;
        match result {
            Ok(()) => written = Some(status),
            Err(e) => {
                tracing::warn!(
                    error = format!("{e:#}"),
                    "cannot record the built-in DHCP state"
                )
            }
        }
    }
    for s in served.into_values() {
        s.task.abort();
    }
}

/// 대상 tap을 다시 맞춘다: 임대가 바뀌었거나 작업이 끝난 tap은 닫고, 새 대상 tap에 소켓을 연다(tap이 없으면 — VM이 이
/// 노드에서 돌지 않음 — 조용히 건너뛴다). 노드 상태로 쓸 값(답하는 tap이 없고 오류도 없으면 None)을 돌려준다.
fn reconcile(
    cluster: &Cluster,
    me: Uuid,
    served: &mut BTreeMap<String, Served>,
    wake: &Arc<Notify>,
) -> Result<Option<DhcpStatus>, orbivisor_cluster::ClusterError> {
    let (_, vms) = cluster.list::<VmSpec>()?;
    let (_, networks) = cluster.list::<NetworkSpec>()?;
    let wanted = targets(me, &vms, &networks, bridge_mtu);
    served.retain(|tap, s| {
        let keep = wanted.get(tap) == Some(&s.lease) && !s.task.is_finished();
        if !keep {
            s.task.abort();
        }
        keep
    });
    let mut errors = Vec::new();
    for (tap, lease) in wanted {
        if served.contains_key(&tap) {
            continue;
        }
        match DhcpSocket::open(&tap) {
            Ok(sock) => {
                let (name, wake) = (tap.clone(), wake.clone());
                let task_lease = lease.clone();
                let task = tokio::spawn(async move {
                    if let Err(e) = serve(&sock, &task_lease).await {
                        tracing::debug!(tap = %name, error = %e, "the built-in DHCP server stopped on a tap");
                    }
                    // tap이 사라졌다(VM이 꺼짐·다시 켜짐): 곧바로 다시 맞춘다.
                    wake.notify_one();
                });
                served.insert(tap, Served { lease, task });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!(tap = %tap, error = %e, "cannot open the built-in DHCP socket");
                errors.push(format!("{tap}: {e}"));
            }
        }
    }
    let serving = served.len() as u32;
    Ok((serving > 0 || !errors.is_empty()).then_some(DhcpStatus { serving, errors }))
}

/// VM·네트워크가 바뀔 때까지 기다린다. 구독이 끊기면 구독을 버리고 돌아가 맞춘 뒤 다시 구독하게 한다. 구독이 없으면
/// 기다리기만 한다.
async fn changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    loop {
        match w.next().await {
            Ok(
                WatchEvent::Put {
                    kind: Kind::Vm | Kind::Network,
                    ..
                }
                | WatchEvent::Deleted {
                    kind: Kind::Vm | Kind::Network,
                    ..
                },
            ) => return,
            Ok(WatchEvent::Reset { .. }) | Err(_) => {
                *watch = None;
                return;
            }
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;
    use orbivisor_types::vm::{MacAddr, NicModel, NicSpec};

    use super::*;

    fn net(name: &str, json: serde_json::Value) -> Network {
        Resource::new(name, serde_json::from_value(json).unwrap())
    }

    fn nic(network: &str, last: u8, ips: &[&str]) -> NicSpec {
        NicSpec {
            network: network.into(),
            model: NicModel::Virtio,
            queues: None,
            mac: Some(MacAddr([0x52, 0x54, 0, 0, 0, last])),
            security_groups: Vec::new(),
            ips: ips.iter().map(|a| a.parse().unwrap()).collect(),
            allowed_addresses: Vec::new(),
            qos: None,
            ip_transition: None,
        }
    }

    fn vm(name: &str, node: Option<Uuid>, nics: Vec<NicSpec>) -> Vm {
        crate::firewall::tests::vm(name, node, nics)
    }

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    fn networks() -> Vec<Network> {
        vec![
            net(
                "vx",
                serde_json::json!({ "vxlan": { "vni": 10 }, "subnets": [
                    { "cidr": "10.0.0.0/24", "dns_servers": ["10.0.0.53", "2001:db8::53"] },
                    { "cidr": "2001:db8::/64" }
                ] }),
            ),
            net(
                "lan",
                serde_json::json!({ "bridge": "vmbr0", "subnets": [
                    { "cidr": "192.168.1.0/24", "gateway": "192.168.1.254" }
                ] }),
            ),
            net(
                "fixed",
                serde_json::json!({ "bridge": "vmbr0", "subnets": [{ "cidr": "10.1.0.0/24", "dhcp": false }] }),
            ),
            net("plain", serde_json::json!({ "bridge": "vmbr0" })),
            net(
                "tenant",
                serde_json::json!({ "sdn": {}, "subnets": [{ "cidr": "10.2.0.0/24" }] }),
            ),
        ]
    }

    /// 대상 셈: 네트워크 종류(VXLAN·브리지 DHCP 서브넷만), 서브넷 DHCP 끔·주소 없음·서브넷 없음·SDN NIC 제외, 다른 노드 VM 제외.
    #[test]
    fn targets_are_kernel_dhcp_nics_of_vms_here() {
        let me = Uuid::now_v7();
        let other = Uuid::now_v7();
        let nets = networks();
        let a = vm(
            "web-1",
            Some(me),
            vec![
                nic("vx", 1, &["2001:db8::5", "10.0.0.5"]),
                nic("lan", 2, &["192.168.1.20"]),
                nic("fixed", 3, &["10.1.0.5"]),
                nic("plain", 4, &[]),
                nic("tenant", 5, &["10.2.0.5"]),
                nic("vx", 6, &[]),
                nic("user", 7, &[]),
            ],
        );
        // 다른 노드의 VM은 뺀다. 노드를 모르는 VM(꺼짐)은 넣는다 — tap이 없으면 열리지 않는다.
        let b = vm("b", Some(other), vec![nic("vx", 8, &["10.0.0.8"])]);
        let mut c = vm("c", None, vec![nic("vx", 9, &["10.0.0.9"])]);
        let got = targets(me, &[a.clone(), b.clone(), c.clone()], &nets, |br| {
            (br == "vmbr0").then_some(9000)
        });
        let vx = nets[0].id;
        let lan = nets[1].id;
        assert_eq!(
            got,
            BTreeMap::from([
                (
                    tap_name(a.id, 0),
                    Lease {
                        mac: MacAddr([0x52, 0x54, 0, 0, 0, 1]),
                        ip: ip("10.0.0.5"),
                        prefix: 24,
                        gateway: None,
                        dns: vec![ip("10.0.0.53")],
                        mtu: Some(1450),
                        hostname: "web-1".into(),
                        server_id: ip("10.0.0.1"),
                        server_mac: server_mac(vx),
                    }
                ),
                (
                    tap_name(a.id, 1),
                    Lease {
                        mac: MacAddr([0x52, 0x54, 0, 0, 0, 2]),
                        ip: ip("192.168.1.20"),
                        prefix: 24,
                        gateway: Some(ip("192.168.1.254")),
                        dns: Vec::new(),
                        mtu: Some(9000),
                        hostname: "web-1".into(),
                        server_id: ip("192.168.1.254"),
                        server_mac: server_mac(lan),
                    }
                ),
                (
                    tap_name(c.id, 0),
                    Lease {
                        mac: MacAddr([0x52, 0x54, 0, 0, 0, 9]),
                        ip: ip("10.0.0.9"),
                        prefix: 24,
                        gateway: None,
                        dns: vec![ip("10.0.0.53")],
                        mtu: Some(1450),
                        hostname: "c".into(),
                        server_id: ip("10.0.0.1"),
                        server_mac: server_mac(vx),
                    }
                ),
            ])
        );
        // 실행 기록의 노드가 앞선다(이주 뒤 spec.node가 아직 옛 노드여도).
        c.spec.node = Some(other);
        c.status.node = Some(me);
        let mut b2 = b;
        b2.status.node = Some(other);
        b2.spec.node = Some(me);
        let got = targets(me, &[b2, c.clone()], &nets, |_| None);
        assert_eq!(got.keys().collect::<Vec<_>>(), [&tap_name(c.id, 0)]);
        // 템플릿은 켜지지 않는다. 브리지 MTU를 모르면 옵션을 보내지 않는다.
        let mut t = a.clone();
        t.spec.template = true;
        assert!(targets(me, &[t], &nets, |_| None).is_empty());
        let got = targets(me, std::slice::from_ref(&a), &nets, |_| None);
        assert_eq!(got[&tap_name(a.id, 1)].mtu, None);
    }
}
