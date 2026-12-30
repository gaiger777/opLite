//! 방화벽 에이전트. 클러스터의 모든 VM에서 보안 그룹을 건 NIC를 모아 이 노드의 nftables 테이블
//! `bridge opl_<태그>` 하나로 넣는다(VM이 어느 노드에 있든 — 마이그레이션·복구로 언제 올지 모른다).
//! 워커가 VM을 켜기 직전에 부르는 확인([`FirewallGate`])도 같은 일을 한다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::{
    Firewall, FirewallNic, LogLimits, Observe, PortSecurity, RemoteSet, ruleset, ruleset_with,
};
use orbivisor_reconciler::FirewallGate;
use orbivisor_types::flow_watch::{FlowWatchSpec, LogPolicy, NicRef, World, observed_nics};
use orbivisor_types::folder::FolderSpec;
use orbivisor_types::network::{Network, NetworkSpec, tap_name};
use orbivisor_types::resource::Kind;
use orbivisor_types::security_group::{
    SecurityGroup, SecurityGroupMode, SecurityGroupSpec, group_members, nic_policy,
};
use orbivisor_types::vm::{NicSpec, Vm, VmSpec};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;

use crate::config::Config;
use crate::host::Host;

/// 바뀐 것이 없어도 규칙을 다시 넣는 간격(누가 테이블을 지웠거나 바꿨을 때)
const FIREWALL_REFRESH: Duration = Duration::from_secs(60);
/// VM·SecurityGroup이 바뀌면 이만큼 모아 한 번에 넣는다.
const DEBOUNCE: Duration = Duration::from_millis(500);

/// 클러스터의 방화벽 NIC(보안 그룹을 건 NIC, 주소 있는 커널 NIC). tap은 그 NIC의 tap 이름, 규칙은 NIC의 그룹 순서·그룹
/// 안 순서로 펼친 것이다. MAC이 없는 NIC는 건너뛰고(아직 켤 수 없다), 없는 그룹은 규칙이 없는 것으로
/// 보되 그 NIC의 규칙 끝에 나가기 차단을 더한다(들어오기·나가기 모두 앞 규칙에 맞는 것만 통한다).
/// 실행 중인 VM은 스펙의 NIC에 더해 도는 QEMU에 아직 붙은 NIC(`status.hardware.nics`, MAC으로 맞춤 — 스펙에서
/// 뺐지만 게스트가 아직 내려 주지 않은 것)도 기록된 보안 그룹으로 막는다. 같은 순번(같은 tap)에 스펙의 다른 NIC가
/// 있으면 tap은 QEMU에 붙은 NIC의 것이므로 기록된 NIC가 이긴다. SDN(OVN) 네트워크(`networks`에서 `sdn`인 것)의 NIC는
/// 건너뛴다: 그 tap은 OVS 포트라 Linux 브리지 nftables 훅을 타지 않는다(계획 66부터 SDN NIC의 그룹은 리더 `OvnSync`가
/// OVN ACL로 건다). 펼치기는 OVN 쪽과 같은 [`nic_policy`]다.
///
/// 계획 89-3: `observed`(관측 NIC → 기록 정책, [`observed_nics`])에 든 NIC는 `observe`가 붙고(규칙마다 꼬리표), 그룹이 없는
/// 관측 NIC도 "관측만" NIC로 넣는다(허용을 기록하지 않는 관측이면 기록할 것이 없어 넣지 않는다).
///
/// 계획 107 §6: IPAM 주소(`ips`)가 있는 단순 NIC는 포트 보안(`port`)이 붙고, 그룹이 없으면 "포트 보안만" NIC로 넣는다 —
/// 대상은 그룹 있는 NIC ∪ 주소 있는 커널 NIC(SDN NIC는 그대로 뺀다).
pub fn firewall_nics(
    vms: &[Vm],
    groups: &[SecurityGroup],
    networks: &[Network],
    observed: &BTreeMap<NicRef, LogPolicy>,
) -> Vec<FirewallNic> {
    let by_name: BTreeMap<&str, &NetworkSpec> = networks
        .iter()
        .map(|n| (n.name.as_str(), &n.spec))
        .collect();
    let mut nics = Vec::new();
    for vm in vms {
        let running = vm.status.hardware.iter().flat_map(|hw| {
            hw.nics
                .iter()
                .enumerate()
                .filter(|(_, n)| !vm.spec.nics.iter().any(|s| s.mac == n.mac))
        });
        // 그 순번의 tap을 QEMU의 다른 NIC가 쓰고 있다(아직 붙지 않은 스펙의 NIC).
        let taken = |i: usize, nic: &NicSpec| {
            vm.status
                .hardware
                .as_ref()
                .and_then(|hw| hw.nics.get(i))
                .is_some_and(|h| h.mac != nic.mac)
        };
        let wanted = vm
            .spec
            .nics
            .iter()
            .enumerate()
            .filter(|(i, nic)| !taken(*i, nic));
        for (i, nic) in wanted.chain(running) {
            let log = observed
                .get(&NicRef {
                    vm: vm.id,
                    index: i as u32,
                })
                .copied();
            let network = by_name.get(nic.network.as_str());
            if network.is_some_and(|n| n.is_sdn()) {
                continue;
            }
            let Some(mac) = nic.mac else {
                continue;
            };
            let port = port_security(nic, network.copied(), vm.status.started_at);
            if nic.security_groups.is_empty() {
                // 관측만(계획 89 §4.1): 거르지 않고 새 연결을 기록한다.
                let observe = log.filter(|l| l.allowed).map(|log| Observe {
                    log,
                    tags: Vec::new(),
                    only: true,
                });
                // 포트 보안만(계획 107 §6): 주소 검사만 하고 받아들인다.
                let port = port.map(|p| PortSecurity { only: true, ..p });
                if observe.is_some() || port.is_some() {
                    nics.push(FirewallNic {
                        tap: tap_name(vm.id, i),
                        mac,
                        rules: Vec::new(),
                        audit: BTreeMap::new(),
                        audit_default_in: false,
                        observe,
                        port,
                    });
                }
                continue;
            }
            let policy = nic_policy(&nic.security_groups, groups);
            // 기록만 그룹의 drop(계획 89 §7.2): 막지 않고 기록한다.
            let audit: BTreeMap<_, _> = (0..policy.rules.len())
                .filter(|i| policy.would_deny(*i))
                .map(|i| (i, policy.tag(i)))
                .collect();
            let observe = log.map(|log| Observe {
                log,
                tags: (0..policy.rules.len()).map(|i| policy.tag(i)).collect(),
                only: false,
            });
            nics.push(FirewallNic {
                tap: tap_name(vm.id, i),
                mac,
                audit,
                audit_default_in: policy.audit_default_in,
                rules: policy.rules,
                observe,
                port,
            });
        }
    }
    nics
}

/// 단순 NIC의 포트 보안(계획 107 §6): IPAM 주소(`ips`)가 있으면 그 주소만 보낸 주소로 받고, 내장 DHCP NIC
/// ([`NetworkSpec::kernel_dhcp`])면 DHCP 요청을 브리지로 넘기지 않는다. 주소가 없으면 None(계획 107 전과 같다). 찾지 못한
/// 네트워크의 주소 NIC도 주소 검사는 한다(막는 쪽). 켜진 채 주소를 바꾼 NIC(계획 128)는 살아 있고 시한 전인 전환의 옛 주소도
/// 받는다(`started_at`은 VM의 `status.started_at`). 내장 DHCP는 새 주소만 준다. 허용 주소(계획 139-2)는 대역으로 함께 받는다.
fn port_security(
    nic: &NicSpec,
    network: Option<&NetworkSpec>,
    started_at: Option<u64>,
) -> Option<PortSecurity> {
    if nic.ips.is_empty() {
        return None;
    }
    Some(PortSecurity {
        ips: nic.allowed_ips(started_at, orbivisor_types::task::now_ms()),
        prefixes: nic.allowed_addresses.clone(),
        dhcp_guard: network.is_some_and(|n| n.kernel_dhcp(&nic.ips).is_some()),
        only: false,
    })
}

/// 원격 그룹 규칙(계획 89 §7.1)이 가리키는 그룹마다 구성원 주소 집합(SDN NIC의 `ips` — [`group_members`]). 가리키는 규칙이
/// 없으면 비어 있다. 규칙 글에는 방화벽 NIC의 규칙이 가리키는 것만 들어간다.
pub fn remote_sets(vms: &[Vm], groups: &[SecurityGroup], networks: &[Network]) -> Vec<RemoteSet> {
    let used: BTreeSet<&str> = groups
        .iter()
        .flat_map(|g| {
            g.spec
                .rules
                .iter()
                .filter_map(|r| r.remote_group.as_deref())
        })
        .collect();
    if used.is_empty() {
        return Vec::new();
    }
    let mut members = group_members(vms, networks);
    groups
        .iter()
        .filter(|g| used.contains(g.name.as_str()))
        .map(|g| RemoteSet {
            name: g.name.clone(),
            id: g.id,
            addrs: members.addrs.remove(&g.name).unwrap_or_default(),
        })
        .collect()
}

/// 지금 관측 NIC와 기록 정책(계획 89-3 — 끝나지 않은 `FlowWatch`가 덮는 NIC와 기록만 그룹을 건 NIC). 관측이 없고 기록만
/// 그룹도 없으면 폴더를 읽지 않는다.
pub fn observed(
    cluster: &Cluster,
    vms: &[Vm],
    groups: &[SecurityGroup],
    networks: &[Network],
) -> Result<BTreeMap<NicRef, LogPolicy>, orbivisor_cluster::ClusterError> {
    let (_, watches) = cluster.list::<FlowWatchSpec>()?;
    let audit = |g: &SecurityGroup| g.spec.mode == SecurityGroupMode::Audit;
    if watches.is_empty() && !groups.iter().any(audit) {
        return Ok(BTreeMap::new());
    }
    let (_, folders) = cluster.list::<FolderSpec>()?;
    let world = World {
        vms,
        folders: &folders,
        networks,
        groups,
    };
    Ok(observed_nics(
        &watches,
        &world,
        &audit,
        crate::flows::unix_secs(),
    ))
}

/// 지금 클러스터 상태로 규칙 글을 만들어 넣는다. 에이전트 루프와 워커의 시작 직전 확인이 함께 쓰며
/// 한 번에 하나씩만 넣는다.
pub struct FirewallRules {
    cluster: Arc<Cluster>,
    firewall: Arc<dyn Firewall>,
    tag: String,
    /// 기록 줄의 NFLOG 그룹·상한(설정 `[flows]`)
    limits: LogLimits,
    /// 마지막으로 넣은 글. 이 잠금이 넣기를 직렬화한다.
    last: Mutex<Option<String>>,
}

impl FirewallRules {
    /// 위트니스가 아니고 이 노드에 방화벽(nftables)이 있을 때만 있다.
    pub fn new(
        cluster: Arc<Cluster>,
        config: &Config,
        host: &Host,
        tag: String,
    ) -> Option<Arc<Self>> {
        if config.witness {
            return None;
        }
        let firewall = host.firewall.clone()?;
        Some(Arc::new(Self {
            cluster,
            firewall,
            tag,
            limits: config.flows.limits(),
            last: Mutex::new(None),
        }))
    }

    /// 규칙 글을 만들어 넣는다. `force`가 아니면 마지막으로 넣은 글과 같을 때 건너뛴다. 넣었으면 true.
    async fn apply(&self, force: bool) -> anyhow::Result<bool> {
        let mut last = self.last.lock().await;
        const READ: &str = "cannot read cluster state for the firewall";
        let (_, vms) = self.cluster.list::<VmSpec>().context(READ)?;
        let (_, groups) = self.cluster.list::<SecurityGroupSpec>().context(READ)?;
        let (_, networks) = self.cluster.list::<NetworkSpec>().context(READ)?;
        let observed = observed(&self.cluster, &vms, &groups, &networks).context(READ)?;
        let text = ruleset_with(
            &self.tag,
            &firewall_nics(&vms, &groups, &networks, &observed),
            &remote_sets(&vms, &groups, &networks),
            &self.limits,
        );
        if !force && last.as_deref() == Some(text.as_str()) {
            return Ok(false);
        }
        // 실패하면 다음 차례에 같은 글이어도 다시 넣는다.
        *last = None;
        self.firewall
            .apply(&text)
            .await
            .context("cannot apply the firewall rules")?;
        *last = Some(text);
        Ok(true)
    }

    /// 이 클러스터의 테이블을 지운다(클러스터에서 빠질 때).
    async fn clear(&self) -> anyhow::Result<()> {
        let mut last = self.last.lock().await;
        *last = None;
        self.firewall.apply(&ruleset(&self.tag, &[], &[])).await?;
        Ok(())
    }
}

#[async_trait]
impl FirewallGate for FirewallRules {
    /// 바뀐 것이 없어 보여도 다시 넣는다(누가 테이블을 지웠어도 켜기 전에 되살린다).
    async fn sync(&self) -> Result<(), String> {
        self.apply(true)
            .await
            .map(|_| ())
            .map_err(|e| format!("{e:#}"))
    }
}

/// 방화벽 에이전트 작업
pub struct FirewallAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    rules: Arc<FirewallRules>,
}

impl FirewallAgent {
    pub fn spawn(rules: Arc<FirewallRules>) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run_firewall(rules.clone(), FIREWALL_REFRESH, rx)),
            rules,
        }
    }

    /// 멈춘다. 규칙은 그대로 둔다(VM이 계속 돈다). 다만 클러스터에서 빠졌으면(`left`, 이 노드에 배정된
    /// VM이 없다) 테이블을 지운다. 지우지 못하면 경고만 남긴다.
    pub async fn shutdown(self, left: bool) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
        if !left {
            return;
        }
        if let Err(e) = self.rules.clear().await {
            tracing::warn!(error = %e, "cannot remove the firewall rules after leaving the cluster");
        }
    }
}

async fn run_firewall(
    rules: Arc<FirewallRules>,
    refresh: Duration,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(refresh);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut watch = None;
    loop {
        // 주기 차례(시작 포함)에는 바뀌지 않았어도 다시 넣는다.
        let force = tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => true,
            () = firewall_changed(&mut watch) => {
                // 잇따른 변경을 모은다. 구독이 끊긴 때도 같이 기다려 다시 구독하기를 몰아치지 않는다.
                tokio::select! {
                    _ = &mut shutdown => return,
                    () = tokio::time::sleep(DEBOUNCE) => {}
                }
                watch = None;
                false
            }
        };
        // 이번에 읽을 목록 뒤의 변경을 놓치지 않게 먼저 구독한다.
        if watch.is_none() {
            watch = rules
                .cluster
                .list::<VmSpec>()
                .ok()
                .and_then(|(revision, _)| rules.cluster.watch(revision).ok());
        }
        // 하던 적용은 끊지 않는다. 종료는 차례 사이에서만 본다.
        if let Err(e) = rules.apply(force).await {
            tracing::warn!(error = %e.root_cause(), "{e}");
        }
    }
}

/// VM·SecurityGroup·FlowWatch·Folder·Network 리소스가 바뀔 때까지 기다린다. 구독이 끊기면(뒤처짐, 스냅샷 설치) 구독을
/// 버리고 돌아가 넣은 뒤 다시 구독하게 한다. 구독이 없으면 기다리기만 한다.
async fn firewall_changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    loop {
        match w.next().await {
            // 관측(계획 89-3)과 폴더(폴더 범위 관측의 하위 폴더)도 관측 NIC를 바꾼다. 네트워크(서브넷 DHCP)는 DHCP 가드를
            // 바꾼다(계획 107).
            Ok(
                WatchEvent::Put {
                    kind:
                        Kind::Vm | Kind::SecurityGroup | Kind::FlowWatch | Kind::Folder | Kind::Network,
                    ..
                }
                | WatchEvent::Deleted {
                    kind:
                        Kind::Vm | Kind::SecurityGroup | Kind::FlowWatch | Kind::Folder | Kind::Network,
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
pub(crate) mod tests {
    use std::sync::Mutex as StdMutex;

    use super::*;
    use orbivisor_cluster::types::NodeId;
    use orbivisor_driver::DriverError;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::security_group::Rule;
    use orbivisor_types::vm::{CpuSpec, MacAddr, MachineType, NicModel, NicSpec, PowerState};
    use uuid::Uuid;

    use crate::bootstrap::tests::single_node;

    /// 받은 글을 기록한다. `fail`이면 실패한다.
    #[derive(Debug, Default)]
    struct RecordingFirewall {
        applied: StdMutex<Vec<String>>,
        fail: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl Firewall for RecordingFirewall {
        async fn apply(&self, ruleset: &str) -> Result<(), DriverError> {
            self.applied.lock().unwrap().push(ruleset.to_string());
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(DriverError::ToolFailed {
                    tool: "nft",
                    stderr: "boom".into(),
                });
            }
            Ok(())
        }
    }

    fn none() -> BTreeMap<NicRef, LogPolicy> {
        BTreeMap::new()
    }

    fn rule(json: serde_json::Value) -> Rule {
        serde_json::from_value(json).unwrap()
    }

    fn group(name: &str, rules: Vec<Rule>) -> SecurityGroup {
        Resource::new(
            name,
            SecurityGroupSpec {
                description: None,
                rules,
                mode: Default::default(),
                folder: None,
            },
        )
    }

    fn mac(last: u8) -> MacAddr {
        MacAddr([0x52, 0x54, 0, 0, 0, last])
    }

    fn nic(mac: Option<MacAddr>, groups: &[&str]) -> NicSpec {
        NicSpec {
            ips: Vec::new(),
            allowed_addresses: Vec::new(),
            qos: None,
            network: "lan".into(),
            model: NicModel::Virtio,
            queues: None,
            mac,
            security_groups: groups.iter().map(|g| g.to_string()).collect(),
            ip_transition: None,
        }
    }

    pub(crate) fn vm(name: &str, node: Option<Uuid>, nics: Vec<NicSpec>) -> Vm {
        Resource::new(
            name,
            VmSpec {
                encryption: None,
                guest_os: None,
                scsi_controller: false,
                hugepages: None,
                numa: None,
                cpu: CpuSpec {
                    emulator: None,
                    policy: Default::default(),
                    thread_policy: None,
                    flags: Vec::new(),
                    sockets: 1,
                    cores: 1,
                    model: Default::default(),
                    max_vcpus: None,
                },
                memory_mib: 256,
                firmware: Default::default(),
                machine: MachineType::Virt,
                disks: vec![],
                nics,
                power: PowerState::Stopped,
                restart: Default::default(),
                node,
                snapshot_schedule: None,
                ha: None,
                placement: None,
                max_memory_mib: None,
                replication: Vec::new(),
                cdroms: vec![],
                cloud_init: None,
                template: false,
                tpm: false,
                secure_boot: false,
                guest_agent: None,
                folder: None,
                gpu_guest_metrics: false,
                usb: vec![],
                shares: vec![],
                memory_guarantee_mib: None,
                gpu_policy: None,
                gpus: vec![],
                hardened: false,
                confidential: None,
                container: None,
                ft: None,
                appliance: None,
            },
        )
    }

    #[test]
    fn firewall_nics_expand_the_groups_of_each_nic() {
        let ssh = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" }),
        );
        let web = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" }),
        );
        let smtp = rule(
            serde_json::json!({ "direction": "out", "action": "drop", "protocol": "tcp", "ports": "25" }),
        );
        let out_drop = rule(serde_json::json!({ "direction": "out", "action": "drop" }));
        let groups = vec![
            group("ssh", vec![ssh.clone()]),
            group("web", vec![web.clone(), smtp.clone()]),
            group("unused", vec![ssh.clone()]),
        ];
        // 노드와 상관없이 모든 VM을 본다.
        let a = vm(
            "a",
            Some(Uuid::now_v7()),
            vec![
                // 그룹 없는 NIC는 방화벽이 없다.
                nic(Some(mac(1)), &[]),
                // NIC의 그룹 순서대로 펼친다.
                nic(Some(mac(2)), &["web", "ssh"]),
                // 없는 그룹은 규칙이 없는 것이고 나가기도 막는다.
                nic(Some(mac(3)), &["gone"]),
            ],
        );
        let b = vm(
            "b",
            None,
            vec![
                // MAC이 없는 NIC는 건너뛴다.
                nic(None, &["ssh"]),
                nic(Some(mac(5)), &["ssh", "gone", "web"]),
            ],
        );
        let c = vm("c", None, vec![nic(Some(mac(6)), &[])]);
        assert_eq!(
            firewall_nics(&[a.clone(), b.clone(), c], &groups, &[], &none()),
            vec![
                FirewallNic {
                    tap: tap_name(a.id, 1),
                    mac: mac(2),
                    rules: vec![web.clone(), smtp.clone(), ssh.clone()],
                    audit: BTreeMap::new(),
                    audit_default_in: false,
                    observe: None,
                    port: None,
                },
                FirewallNic {
                    tap: tap_name(a.id, 2),
                    mac: mac(3),
                    rules: vec![out_drop.clone()],
                    audit: BTreeMap::new(),
                    audit_default_in: false,
                    observe: None,
                    port: None,
                },
                FirewallNic {
                    tap: tap_name(b.id, 1),
                    mac: mac(5),
                    rules: vec![ssh, web, smtp, out_drop],
                    audit: BTreeMap::new(),
                    audit_default_in: false,
                    observe: None,
                    port: None,
                },
            ]
        );
        assert_eq!(firewall_nics(&[], &groups, &[], &none()), vec![]);
    }

    /// 계획 66: 펼치기를 `nic_policy`로 옮겨도 nftables 규칙 글이 바이트까지 같다(옮기기 전 글을 그대로 적어 둠).
    #[test]
    fn the_ruleset_text_is_unchanged() {
        let ssh = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22", "remote": "10.0.0.0/8" }),
        );
        let web = rule(
            serde_json::json!({ "direction": "in", "action": "drop", "protocol": "tcp", "ports": "8000-8080" }),
        );
        let smtp = rule(
            serde_json::json!({ "direction": "out", "action": "drop", "protocol": "tcp", "ports": "25" }),
        );
        let groups = vec![group("ssh", vec![ssh]), group("web", vec![web, smtp])];
        let mut a = vm(
            "a",
            None,
            vec![
                nic(Some(mac(1)), &["web", "ssh"]),
                nic(Some(mac(2)), &["ssh", "gone"]),
                nic(Some(mac(3)), &[]),
            ],
        );
        a.id = Uuid::from_u128(0x0195_f7a0_0000_7000_8000_0000_0000_00a1);
        let text = ruleset(
            "0123456789ab",
            &firewall_nics(&[a], &groups, &[], &none()),
            &[],
        );
        assert_eq!(
            text,
            "table bridge opl_0123456789ab {}\ndelete table bridge opl_0123456789ab\ntable bridge opl_0123456789ab {\n\tchain o_op00000000a1n0 {\n\t\tether saddr != 52:54:00:00:00:01 drop\n\t\tmeta protocol arp return\n\t\tct state established,related return\n\t\tct state invalid drop\n\t\tmeta l4proto tcp th dport 25 drop\n\t}\n\tchain i_op00000000a1n0 {\n\t\tmeta protocol arp accept\n\t\ticmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-advert } accept\n\t\tudp sport 67 udp dport 68 accept\n\t\tudp sport 547 udp dport 546 accept\n\t\tct state established,related accept\n\t\tct state invalid drop\n\t\tmeta l4proto tcp th dport 8000-8080 drop\n\t\tmeta protocol ip ip saddr 10.0.0.0/8 meta l4proto tcp th dport 22 accept\n\t\tdrop\n\t}\n\tchain o_op00000000a1n1 {\n\t\tether saddr != 52:54:00:00:00:02 drop\n\t\tmeta protocol arp return\n\t\tct state established,related return\n\t\tct state invalid drop\n\t\tdrop\n\t}\n\tchain i_op00000000a1n1 {\n\t\tmeta protocol arp accept\n\t\ticmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-advert } accept\n\t\tudp sport 67 udp dport 68 accept\n\t\tudp sport 547 udp dport 546 accept\n\t\tct state established,related accept\n\t\tct state invalid drop\n\t\tmeta protocol ip ip saddr 10.0.0.0/8 meta l4proto tcp th dport 22 accept\n\t\tdrop\n\t}\n\tmap out_nics {\n\t\ttype ifname : verdict\n\t\telements = { \"op00000000a1n0\" : jump o_op00000000a1n0, \"op00000000a1n1\" : jump o_op00000000a1n1 }\n\t}\n\tmap in_nics {\n\t\ttype ifname : verdict\n\t\telements = { \"op00000000a1n0\" : jump i_op00000000a1n0, \"op00000000a1n1\" : jump i_op00000000a1n1 }\n\t}\n\tchain forward {\n\t\ttype filter hook forward priority 0; policy accept;\n\t\tiifname vmap @out_nics\n\t\toifname vmap @in_nics\n\t}\n\tchain input {\n\t\ttype filter hook input priority 0; policy accept;\n\t\tiifname vmap @out_nics\n\t}\n\tchain output {\n\t\ttype filter hook output priority 0; policy accept;\n\t\toifname vmap @in_nics\n\t}\n}\n"
        );
    }

    /// SDN(OVN) 네트워크의 NIC는 방화벽 NIC가 아니다(그 tap은 OVS 포트다). 같은 VM의 단순 NIC는 그대로다.
    #[test]
    fn sdn_nics_are_skipped() {
        let ssh = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" }),
        );
        let groups = vec![group("ssh", vec![ssh.clone()])];
        let mut sdn_nic = nic(Some(mac(2)), &["ssh"]);
        sdn_nic.network = "tenant".into();
        let a = [vm("a", None, vec![nic(Some(mac(1)), &["ssh"]), sdn_nic])];
        let tenant: Network = Resource::new(
            "tenant",
            serde_json::from_value(serde_json::json!({ "sdn": {} })).unwrap(),
        );
        let lan: Network = Resource::new(
            "lan",
            serde_json::from_value(serde_json::json!({ "bridge": "vmbr0" })).unwrap(),
        );
        let plain = FirewallNic {
            tap: tap_name(a[0].id, 0),
            mac: mac(1),
            rules: vec![ssh.clone()],
            audit: BTreeMap::new(),
            audit_default_in: false,
            observe: None,
            port: None,
        };
        assert_eq!(
            firewall_nics(&a, &groups, &[tenant, lan.clone()], &none()),
            vec![plain.clone()]
        );
        // 네트워크가 SDN이 아니면 둘 다다.
        assert_eq!(firewall_nics(&a, &groups, &[lan], &none()).len(), 2);
    }

    /// 계획 107 §6: 대상 = 그룹 있는 NIC ∪ 주소 있는 커널 NIC. 그룹 없는 주소 NIC는 포트 보안만, 그룹 있는 주소 NIC는
    /// 규칙에 포트 보안이 붙는다. DHCP 가드는 내장 DHCP 서브넷의 주소일 때만. SDN NIC는 주소가 있어도 뺀다.
    #[test]
    fn kernel_nics_with_addresses_get_port_security() {
        let ssh = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" }),
        );
        let groups = vec![group("ssh", vec![ssh.clone()])];
        let net = |name: &str, json: serde_json::Value| -> Network {
            Resource::new(name, serde_json::from_value(json).unwrap())
        };
        let networks = [
            net(
                "lan",
                serde_json::json!({ "vxlan": { "vni": 10 }, "subnets": [{ "cidr": "10.0.0.0/24" }] }),
            ),
            net(
                "fixed",
                serde_json::json!({ "bridge": "vmbr0", "subnets": [{ "cidr": "10.1.0.0/24", "dhcp": false }] }),
            ),
            net(
                "tenant",
                serde_json::json!({ "sdn": {}, "subnets": [{ "cidr": "10.2.0.0/24" }] }),
            ),
        ];
        let addressed = |network: &str, ip: &str, groups: &[&str], last: u8| {
            let mut n = nic(Some(mac(last)), groups);
            n.network = network.into();
            n.ips = vec![ip.parse().unwrap()];
            n
        };
        let a = vm(
            "a",
            None,
            vec![
                addressed("lan", "10.0.0.5", &[], 1),
                addressed("fixed", "10.1.0.5", &["ssh"], 2),
                addressed("tenant", "10.2.0.5", &[], 3),
                // 주소도 그룹도 없는 커널 NIC는 그대로 밖이다.
                nic(Some(mac(4)), &[]),
            ],
        );
        let port = |ip: &str, dhcp_guard, only| {
            Some(PortSecurity {
                ips: vec![ip.parse().unwrap()],
                prefixes: Vec::new(),
                dhcp_guard,
                only,
            })
        };
        assert_eq!(
            firewall_nics(std::slice::from_ref(&a), &groups, &networks, &none()),
            vec![
                FirewallNic {
                    tap: tap_name(a.id, 0),
                    mac: mac(1),
                    rules: Vec::new(),
                    audit: BTreeMap::new(),
                    audit_default_in: false,
                    observe: None,
                    port: port("10.0.0.5", true, true),
                },
                FirewallNic {
                    tap: tap_name(a.id, 1),
                    mac: mac(2),
                    rules: vec![ssh],
                    audit: BTreeMap::new(),
                    audit_default_in: false,
                    observe: None,
                    port: port("10.1.0.5", false, false),
                },
            ]
        );
        // 관측만 NIC와 함께면 둘 다 붙는다.
        let observed = BTreeMap::from([(NicRef { vm: a.id, index: 0 }, LogPolicy::default())]);
        let nics = firewall_nics(&[a], &groups, &networks, &observed);
        assert!(nics[0].observe.as_ref().unwrap().only, "{nics:?}");
        assert_eq!(nics[0].port, port("10.0.0.5", true, true));
    }

    /// 계획 139-2: 커널 NIC의 허용 주소는 포트 보안의 대역이 된다(주소는 `ips` 그대로, DHCP 가드도 `ips`로).
    #[test]
    fn allowed_addresses_become_port_security_prefixes() {
        let networks = [Resource::new(
            "lan",
            serde_json::from_value(
                serde_json::json!({ "vxlan": { "vni": 10 }, "subnets": [{ "cidr": "10.0.0.0/24" }] }),
            )
            .unwrap(),
        )];
        let mut n = nic(Some(mac(1)), &[]);
        n.network = "lan".into();
        n.ips = vec!["10.0.0.5".parse().unwrap()];
        n.allowed_addresses = vec!["0.0.0.0/0".parse().unwrap()];
        let a = vm("a", None, vec![n]);
        let nics = firewall_nics(&[a], &[], &networks, &none());
        assert_eq!(
            nics[0].port,
            Some(PortSecurity {
                ips: vec!["10.0.0.5".parse().unwrap()],
                prefixes: vec!["0.0.0.0/0".parse().unwrap()],
                dhcp_guard: true,
                only: true,
            })
        );
    }

    /// 스펙에서 뺐지만 도는 QEMU에 아직 붙은 NIC(게스트가 내려 주지 않음)는 기록된 보안 그룹으로 계속 막는다.
    #[test]
    fn nics_still_in_the_running_qemu_keep_their_rules() {
        let ssh = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" }),
        );
        let groups = vec![group("ssh", vec![ssh.clone()])];
        let mut a = vm(
            "a",
            Some(Uuid::now_v7()),
            vec![nic(Some(mac(1)), &[]), nic(Some(mac(2)), &["ssh"])],
        );
        a.status.hardware = Some(orbivisor_types::vm::RunningHardware::legacy(&a.spec));
        a.spec.nics.pop();
        assert_eq!(
            firewall_nics(&[a.clone()], &groups, &[], &none()),
            vec![FirewallNic {
                tap: tap_name(a.id, 1),
                mac: mac(2),
                rules: vec![ssh.clone()],
                audit: BTreeMap::new(),
                audit_default_in: false,
                observe: None,
                port: None,
            }]
        );
        // QEMU가 내려 주면(기록에서도 빠지면) 규칙이 없다.
        a.status.hardware = Some(orbivisor_types::vm::RunningHardware::legacy(&a.spec));
        assert_eq!(firewall_nics(&[a], &groups, &[], &none()), vec![]);
    }

    /// 스펙의 NIC와 QEMU에 아직 붙은 다른 NIC가 같은 순번(같은 tap)이면 QEMU의 NIC 규칙이 이긴다.
    #[test]
    fn the_running_nic_owns_its_tap() {
        let ssh = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" }),
        );
        let web = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" }),
        );
        let groups = vec![group("ssh", vec![ssh.clone()]), group("web", vec![web])];
        let mut a = vm(
            "a",
            Some(Uuid::now_v7()),
            vec![nic(Some(mac(1)), &[]), nic(Some(mac(2)), &["ssh"])],
        );
        a.status.hardware = Some(orbivisor_types::vm::RunningHardware::legacy(&a.spec));
        // NIC 1을 떼고 다른 NIC를 붙이는 중: 게스트가 아직 mac(2)를 내려 주지 않았다.
        a.spec.nics[1] = nic(Some(mac(3)), &["web"]);
        assert_eq!(
            firewall_nics(&[a.clone()], &groups, &[], &none()),
            vec![FirewallNic {
                tap: tap_name(a.id, 1),
                mac: mac(2),
                rules: vec![ssh],
                audit: BTreeMap::new(),
                audit_default_in: false,
                observe: None,
                port: None,
            }]
        );
    }

    /// 계획 89: 기록만 그룹의 drop은 꼬리표와 함께 `audit`에, 모두 기록만이면 기본 막기도. 원격 그룹 집합은 가리키는
    /// 그룹만, 구성원은 SDN NIC의 `ips`만(단순 NIC는 주소가 없다).
    #[test]
    fn audit_and_remote_groups_reach_the_firewall_nics() {
        let drop22 = rule(
            serde_json::json!({ "direction": "in", "action": "drop", "protocol": "tcp", "ports": "22" }),
        );
        let from_app = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "remote_group": "app" }),
        );
        let mut audit = group("audit", vec![drop22.clone()]);
        audit.spec.mode = orbivisor_types::security_group::SecurityGroupMode::Audit;
        let groups = vec![
            audit.clone(),
            group("app", vec![]),
            group("db", vec![from_app.clone()]),
            group("idle", vec![]),
        ];
        let mut sdn_nic = nic(Some(mac(9)), &["app"]);
        sdn_nic.network = "tenant".into();
        sdn_nic.ips = vec!["10.1.0.5".parse().unwrap()];
        let a = vm(
            "a",
            None,
            vec![
                nic(Some(mac(1)), &["audit"]),
                nic(Some(mac(2)), &["audit", "db"]),
                nic(Some(mac(3)), &["app"]),
                sdn_nic,
            ],
        );
        let tenant: Network = Resource::new(
            "tenant",
            serde_json::from_value(serde_json::json!({ "sdn": {} })).unwrap(),
        );
        let networks = [tenant];
        let nics = firewall_nics(std::slice::from_ref(&a), &groups, &networks, &none());
        let tag = orbivisor_types::flow::LogTag {
            verdict: orbivisor_types::flow::Verdict::WouldDeny,
            rule: orbivisor_types::flow::RuleRef::group(audit.id, 0),
        };
        assert_eq!(nics[0].audit, BTreeMap::from([(0, tag.clone())]));
        assert!(nics[0].audit_default_in);
        assert_eq!(nics[1].audit, BTreeMap::from([(0, tag)]));
        assert!(!nics[1].audit_default_in, "db enforces");
        assert!(nics[2].audit.is_empty() && !nics[2].audit_default_in);
        let sets = remote_sets(std::slice::from_ref(&a), &groups, &networks);
        assert_eq!(
            sets,
            vec![RemoteSet {
                name: "app".into(),
                id: groups[1].id,
                addrs: BTreeSet::from(["10.1.0.5".parse().unwrap()]),
            }]
        );
        let text = ruleset("t", &nics, &sets);
        assert!(text.contains("log prefix \"ov1:w:"), "{text}");
        assert!(text.contains("elements = { 10.1.0.5 }"), "{text}");
        // 원격 그룹을 쓰지 않는 클러스터는 집합이 없다.
        assert!(remote_sets(&[a], &groups[..2], &networks).is_empty());
    }

    /// 계획 89-3: 관측 NIC는 `observe`(규칙마다 꼬리표)가 붙고, 그룹 없는 관측 NIC는 관측만 NIC로 들어온다(허용을 기록하지
    /// 않으면 넣지 않음). 관측 아닌 NIC는 그대로.
    #[test]
    fn observed_nics_carry_their_log_policy() {
        let ssh = rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" }),
        );
        let groups = vec![group("ssh", vec![ssh.clone()])];
        let a = vm(
            "a",
            None,
            vec![
                nic(Some(mac(1)), &["ssh"]),
                nic(Some(mac(2)), &[]),
                nic(Some(mac(3)), &[]),
                nic(Some(mac(4)), &[]),
            ],
        );
        let at = |index| NicRef { vm: a.id, index };
        let denied = LogPolicy {
            allowed: false,
            denied: true,
        };
        let observed = BTreeMap::from([
            (at(0), LogPolicy::default()),
            (at(1), LogPolicy::default()),
            (at(2), denied),
        ]);
        let nics = firewall_nics(std::slice::from_ref(&a), &groups, &[], &observed);
        assert_eq!(nics.len(), 2, "{nics:?}");
        assert_eq!(
            nics[0].observe,
            Some(Observe {
                log: LogPolicy::default(),
                tags: vec![orbivisor_types::flow::LogTag {
                    verdict: orbivisor_types::flow::Verdict::Allow,
                    rule: orbivisor_types::flow::RuleRef::group(groups[0].id, 0),
                }],
                only: false,
            })
        );
        assert_eq!(nics[1].tap, tap_name(a.id, 1));
        assert!(nics[1].observe.as_ref().unwrap().only && nics[1].rules.is_empty());
        // 관측이 없으면 계획 89 전과 같다.
        assert_eq!(
            firewall_nics(std::slice::from_ref(&a), &groups, &[], &none()),
            vec![FirewallNic {
                tap: tap_name(a.id, 0),
                mac: mac(1),
                rules: vec![ssh],
                audit: BTreeMap::new(),
                audit_default_in: false,
                observe: None,
                port: None,
            }]
        );
    }

    /// 관측(FlowWatch)과 기록만 그룹이 관측 NIC를 정한다. 둘 다 없으면 폴더를 읽지 않고 비어 있다.
    #[tokio::test]
    async fn observed_follows_watches_and_audit_groups() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, _) = single_node(dir.path()).await;
        let a = vm(
            "a",
            None,
            vec![nic(Some(mac(1)), &[]), nic(Some(mac(2)), &["aud"])],
        );
        let mut aud = group("aud", vec![]);
        assert!(
            observed(
                &cluster,
                std::slice::from_ref(&a),
                std::slice::from_ref(&aud),
                &[]
            )
            .unwrap()
            .is_empty()
        );
        aud.spec.mode = SecurityGroupMode::Audit;
        let got = observed(
            &cluster,
            std::slice::from_ref(&a),
            std::slice::from_ref(&aud),
            &[],
        )
        .unwrap();
        assert_eq!(
            got,
            BTreeMap::from([(
                NicRef { vm: a.id, index: 1 },
                LogPolicy {
                    allowed: false,
                    denied: true
                }
            )])
        );
        let watch: orbivisor_types::flow_watch::FlowWatch = Resource::new(
            "w",
            serde_json::from_value(serde_json::json!({
                "scope": { "vms": [a.id] }, "until": crate::flows::unix_secs() + 3600,
            }))
            .unwrap(),
        );
        cluster.create(&watch).await.unwrap();
        let got = observed(&cluster, std::slice::from_ref(&a), &[], &[]).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[&NicRef { vm: a.id, index: 0 }], LogPolicy::default());
        cluster.shutdown().await.unwrap();
    }

    fn test_config(witness: bool) -> Config {
        toml::from_str(&format!(
            "name = \"n\"\naddress = \"h\"\nwitness = {witness}\n[hypervisor]\naccel = \"tcg\"\nsystemd_scope = false"
        ))
        .unwrap()
    }

    fn test_host(firewall: Option<Arc<RecordingFirewall>>) -> Host {
        let mut host = Host::from_config(&test_config(false), "t").unwrap();
        host.net = None;
        host.firewall = firewall.map(|f| f as Arc<dyn Firewall>);
        host
    }

    #[tokio::test]
    async fn runs_only_on_a_non_witness_node_with_a_firewall() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, _) = single_node(dir.path()).await;
        let cluster = Arc::new(cluster);
        let host = test_host(None);
        assert!(
            FirewallRules::new(cluster.clone(), &test_config(false), &host, "t".into()).is_none()
        );
        let host = test_host(Some(Arc::default()));
        assert!(
            FirewallRules::new(cluster.clone(), &test_config(true), &host, "t".into()).is_none()
        );
        assert!(
            FirewallRules::new(cluster.clone(), &test_config(false), &host, "t".into()).is_some()
        );
        cluster.shutdown().await.unwrap();
    }

    fn rules_for(cluster: &Arc<Cluster>, firewall: &Arc<RecordingFirewall>) -> Arc<FirewallRules> {
        FirewallRules::new(
            cluster.clone(),
            &test_config(false),
            &test_host(Some(firewall.clone())),
            "abc".into(),
        )
        .unwrap()
    }

    /// 같은 글이면 다시 넣지 않고, 넣기가 실패했거나 강제면(주기 차례, 시작 직전 확인) 다시 넣는다.
    #[tokio::test]
    async fn skips_the_same_ruleset_unless_forced() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, _) = single_node(dir.path()).await;
        let cluster = Arc::new(cluster);
        let firewall = Arc::new(RecordingFirewall::default());
        let rules = rules_for(&cluster, &firewall);
        let count = || firewall.applied.lock().unwrap().len();

        assert!(rules.apply(false).await.unwrap());
        assert_eq!(
            *firewall.applied.lock().unwrap(),
            ["table bridge opl_abc {}\ndelete table bridge opl_abc\n"]
        );
        assert!(!rules.apply(false).await.unwrap());
        assert_eq!(count(), 1);
        assert!(rules.apply(true).await.unwrap());
        assert_eq!(count(), 2);
        rules.sync().await.unwrap();
        assert_eq!(count(), 3);

        // 실패하면 같은 글이어도 다음 차례에 다시 넣는다.
        firewall
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let err = rules.sync().await.unwrap_err();
        assert!(
            err.contains("cannot apply the firewall rules") && err.contains("boom"),
            "{err}"
        );
        firewall
            .fail
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(rules.apply(false).await.unwrap());
        assert_eq!(count(), 5);
        assert!(!rules.apply(false).await.unwrap());
        cluster.shutdown().await.unwrap();
    }

    /// 조건이 맞을 때까지 기다린다.
    async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(tokio::time::Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// VM·그룹이 바뀌면 주기를 기다리지 않고 다시 넣는다. 규칙 글이 같으면(방화벽과 상관없는 변경)
    /// 다시 넣지 않는다.
    #[tokio::test]
    async fn reapplies_on_vm_and_group_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, NodeId(me)) = single_node(dir.path()).await;
        let cluster = Arc::new(cluster);
        let firewall = Arc::new(RecordingFirewall::default());
        let rules = rules_for(&cluster, &firewall);
        let (stop, rx) = oneshot::channel();
        // 주기는 길게 둔다. 시작할 때 한 번, 그 뒤로는 바뀔 때마다 넣는다.
        let task = tokio::spawn(run_firewall(rules, Duration::from_secs(3600), rx));
        let applied = || firewall.applied.lock().unwrap().clone();
        let last = || applied().last().cloned().unwrap_or_default();

        wait_for("first apply", || applied().len() == 1).await;
        let web = group(
            "web",
            vec![rule(
                serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" }),
            )],
        );
        cluster.create(&web).await.unwrap();
        let guarded = vm("guarded", Some(me), vec![nic(Some(mac(1)), &["web"])]);
        cluster.create(&guarded).await.unwrap();
        let tap = tap_name(guarded.id, 0);
        wait_for("apply after the VM is created", || {
            last().contains(&format!("chain i_{tap} {{")) && last().contains("th dport 80 accept")
        })
        .await;

        // 그룹 규칙을 바꾸면 곧바로 다시 넣는다.
        let mut spec = web.spec.clone();
        spec.rules = vec![rule(
            serde_json::json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "443" }),
        )];
        cluster
            .update_spec(web.id, None, web.labels.clone(), &spec)
            .await
            .unwrap();
        wait_for("apply after the group changes", || {
            last().contains("th dport 443 accept") && !last().contains("th dport 80 accept")
        })
        .await;

        // 방화벽과 상관없는 VM은 글을 바꾸지 않으므로 다시 넣지 않는다.
        let before = applied().len();
        let plain = vm("plain", Some(me), vec![nic(Some(mac(2)), &[])]);
        cluster.create(&plain).await.unwrap();
        tokio::time::sleep(DEBOUNCE * 3).await;
        assert_eq!(applied().len(), before);

        // VM을 지우면 테이블을 지우기만 하는 글이 된다.
        cluster.delete::<VmSpec>(guarded.id, None).await.unwrap();
        wait_for("apply after the VM is deleted", || {
            last() == "table bridge opl_abc {}\ndelete table bridge opl_abc\n"
        })
        .await;
        stop.send(()).unwrap();
        task.await.unwrap();
        cluster.shutdown().await.unwrap();
    }

    /// 클러스터에서 빠질 때만 테이블을 지운다.
    #[tokio::test]
    async fn leaving_removes_the_table() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, NodeId(me)) = single_node(dir.path()).await;
        let cluster = Arc::new(cluster);
        cluster.create(&group("web", vec![])).await.unwrap();
        cluster
            .create(&vm("guarded", Some(me), vec![nic(Some(mac(1)), &["web"])]))
            .await
            .unwrap();
        let firewall = Arc::new(RecordingFirewall::default());
        let applied = || firewall.applied.lock().unwrap().clone();
        let empty = "table bridge opl_abc {}\ndelete table bridge opl_abc\n";

        let agent = FirewallAgent::spawn(rules_for(&cluster, &firewall));
        wait_for("first apply", || applied().len() == 1).await;
        agent.shutdown(false).await;
        assert_eq!(applied().len(), 1);
        assert!(applied()[0].contains("chain i_"));

        let agent = FirewallAgent::spawn(rules_for(&cluster, &firewall));
        wait_for("first apply", || applied().len() == 2).await;
        agent.shutdown(true).await;
        assert_eq!(applied().len(), 3);
        assert_eq!(applied()[2], empty);
        cluster.shutdown().await.unwrap();
    }
}
