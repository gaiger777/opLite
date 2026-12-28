//! 포트 미러링 에이전트(계획 183 §5). 미러·VM·노드가 바뀌면 이 노드의 미러 장치와 VM tap의 필터를 맞추고, 복사하는 NIC 수와
//! 하지 못하는 까닭을 `NodeStatus.mirrors`에 쓴다.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use orbivisor_api::port_mirrors::MirrorTotals;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::HostNet;
use orbivisor_driver::port_mirror::{MirrorSync, MirrorTraffic};
use orbivisor_driver::wire::{DEVICE, Wire};
use orbivisor_types::flow_watch::World;
use orbivisor_types::folder::FolderSpec;
use orbivisor_types::network::{NetworkSpec, VXLAN_PORT};
use orbivisor_types::node::{Node, NodeSpec, PORT_MIRROR, all_have};
use orbivisor_types::port_mirror::{
    MirrorDevice, MirrorPlan, MirrorProblem, NodeMirror, PortMirrorSpec, mirror_sources, node_plan,
};
use orbivisor_types::resource::Kind;
use orbivisor_types::security_group::SecurityGroupSpec;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::vm::{MacAddr, VmSpec};
use orbivisor_types::wire::WireStage;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::bootstrap;
use crate::config::Config;
use crate::host::Host;

/// 바뀐 것이 없어도 다시 맞추는 간격(누가 장치나 필터를 지웠을 때, 미러의 끝나는 시각)
const REFRESH: Duration = Duration::from_secs(60);
/// 맞추지 못한 것이 있을 때 다시 해 보는 간격
const RETRY: Duration = Duration::from_secs(5);
/// 바뀐 것을 모으는 시간
const DEBOUNCE: Duration = Duration::from_secs(1);

/// 포트 미러링 에이전트 작업
pub struct MirrorAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    net: Arc<dyn HostNet>,
    tag: String,
}

impl MirrorAgent {
    /// 위트니스가 아니고 호스트 네트워크가 있을 때(Linux)만 띄운다.
    pub fn spawn(
        cluster: Arc<Cluster>,
        config: &Config,
        host: &Host,
        tag: String,
        totals: Arc<MirrorTotals>,
    ) -> Option<Self> {
        let net = host.net.clone()?;
        if config.witness {
            return None;
        }
        let NodeId(me) = cluster.id();
        let agent = Agent {
            cluster,
            net: net.clone(),
            tag: tag.clone(),
            me,
            applied: None,
            ends: None,
            totals,
        };
        let (shutdown, rx) = oneshot::channel();
        Some(Self {
            shutdown,
            task: tokio::spawn(agent.run(rx)),
            net,
            tag,
        })
    }

    /// 멈춘다. 장치와 필터는 그대로 두어 복사가 이어진다. 클러스터에서 빠졌으면(`left`) 치운다.
    pub async fn shutdown(self, left: bool) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
        if left
            && let Err(e) = self
                .net
                .sync_mirrors(&self.tag, &MirrorPlan::default())
                .await
        {
            tracing::warn!(error = %e, "cannot remove port mirroring after leaving the cluster");
        }
    }
}

struct Agent {
    cluster: Arc<Cluster>,
    net: Arc<dyn HostNet>,
    tag: String,
    me: Uuid,
    applied: Option<Applied>,
    /// 가장 먼저 끝나는 미러의 시각(유닉스 초). 그때 바로 복사를 멈춘다.
    ends: Option<u64>,
    totals: Arc<MirrorTotals>,
}

/// 마지막으로 맞춘 것
struct Applied {
    plan: MirrorPlan,
    /// 이 노드 VM들의 QEMU와 거기 붙은 NIC. VM을 다시 켜거나 NIC를 갈면 tap이 바뀌므로 셈이 같아도 다시 맞춘다.
    boots: Vec<(Uuid, Option<u32>, Vec<Option<MacAddr>>)>,
    /// 두지 못한 장치나 필터가 없다.
    clean: bool,
    at: Instant,
}

impl Agent {
    async fn run(mut self, mut shutdown: oneshot::Receiver<()>) {
        let mut watch = None;
        loop {
            // 이번에 읽을 것 뒤의 변경을 놓치지 않게 먼저 구독한다.
            if watch.is_none() {
                let revision = self.cluster.list::<PortMirrorSpec>().ok().map(|(r, _)| r);
                watch = revision.and_then(|r| self.cluster.watch(r).ok());
            }
            if let Err(e) = self.tick().await {
                tracing::warn!(error = format!("{e:#}"), "cannot sync port mirroring");
            }
            if let Err(e) = self.count().await {
                tracing::warn!(
                    error = format!("{e:#}"),
                    "cannot count port mirroring traffic"
                );
            }
            let clean = self.applied.as_ref().is_some_and(|a| a.clean);
            let mut wait = if clean { REFRESH } else { RETRY };
            if let Some(t) = self.ends {
                let left = t.saturating_sub(orbivisor_types::task::now_ms() / 1000);
                wait = wait.min(Duration::from_secs(left.max(1)));
            }
            tokio::select! {
                _ = &mut shutdown => return,
                () = tokio::time::sleep(wait) => {}
                () = changed(&mut watch) => {
                    tokio::select! {
                        _ = &mut shutdown => return,
                        () = tokio::time::sleep(DEBOUNCE) => {}
                    }
                    watch = None;
                }
            }
        }
    }

    /// 이 노드가 보낸 복사본의 양을 지표에 적는다. 둔 장치가 없으면 묻지 않는다.
    async fn count(&self) -> anyhow::Result<()> {
        let idle = |a: &Applied| a.plan.devices.is_empty();
        if self.applied.as_ref().is_none_or(idle) {
            self.totals.set(Vec::new());
            return Ok(());
        }
        let traffic = self.net.mirror_traffic().await?;
        let (_, mirrors) = self.cluster.list::<PortMirrorSpec>()?;
        let totals = mirrors.iter().filter_map(|m| {
            let mine: Vec<_> = (traffic.iter())
                .filter(|t| belongs(&t.device, m.id))
                .collect();
            let sum = |f: fn(&MirrorTraffic) -> u64| mine.iter().map(|t| f(t)).sum();
            (!mine.is_empty()).then(|| (m.name.clone(), sum(|t| t.bytes), sum(|t| t.dropped)))
        });
        self.totals.set(totals.collect());
        Ok(())
    }

    async fn tick(&mut self) -> anyhow::Result<()> {
        let (_, mirrors) = self.cluster.list::<PortMirrorSpec>()?;
        let empty = |a: &Applied| a.clean && a.plan == MirrorPlan::default();
        // 미러가 없으면 데몬이 시작한 뒤 한 번 치우고는 아무것도 하지 않는다.
        if mirrors.is_empty() && self.applied.as_ref().is_some_and(empty) {
            return Ok(());
        }
        let now = orbivisor_types::task::now_ms() / 1000;
        let ends = mirrors.iter().filter_map(|m| m.spec.until);
        self.ends = ends.filter(|t| *t > now).min();
        let (_, nodes) = self.cluster.list::<NodeSpec>()?;
        let (_, vms) = self.cluster.list::<VmSpec>()?;
        let (_, folders) = self.cluster.list::<FolderSpec>()?;
        let (_, networks) = self.cluster.list::<NetworkSpec>()?;
        let (_, groups) = self.cluster.list::<SecurityGroupSpec>()?;
        let world = World {
            vms: &vms,
            folders: &folders,
            networks: &networks,
            groups: &groups,
        };
        let sources = mirror_sources(&mirrors, &world, now);
        let plan = node_plan(&mirrors, &sources, &vms, &nodes, self.me);
        let boots: Vec<_> = vms
            .iter()
            .filter(|v| v.status.node == Some(self.me))
            .map(|v| {
                let nics = v.status.hardware.iter().flat_map(|h| &h.nics);
                (v.id, v.status.pid, nics.map(|n| n.mac).collect())
            })
            .collect();
        let fresh = self.applied.as_ref().is_some_and(|a| {
            a.clean && a.plan == plan && a.boots == boots && a.at.elapsed() < REFRESH
        });
        if fresh {
            return Ok(());
        }
        let done = self.net.sync_mirrors(&self.tag, &plan).await;
        let done = done.inspect_err(|_| self.applied = None)?;
        // 방화벽을 읽지 못해도 맞춘 것은 알린다.
        let closed = self.closed_port(&plan, &nodes).await;
        let closed = closed.unwrap_or_else(|e| {
            tracing::warn!(
                error = format!("{e:#}"),
                "cannot check the port mirroring port"
            );
            None
        });
        let report = report(&plan, &done, closed.as_deref());
        self.applied = Some(Applied {
            plan,
            boots,
            clean: done == MirrorSync::default(),
            at: Instant::now(),
        });
        self.write(&nodes, report).await
    }

    /// 다른 노드의 복사본을 받아야 하는데 firewalld가 막으면 그 까닭
    async fn closed_port(
        &self,
        plan: &MirrorPlan,
        nodes: &[Node],
    ) -> anyhow::Result<Option<String>> {
        let receives = |d: &MirrorDevice| matches!(d, MirrorDevice::VxlanIn { .. });
        let me = nodes.iter().find(|n| n.id == self.me);
        let Some(local) = me.and_then(|n| n.status.underlay) else {
            return Ok(None);
        };
        if !plan.devices.iter().any(receives) {
            return Ok(None);
        }
        let wire = Wire::new(self.tag.clone());
        // 노드 간 암호화를 켰으면 풀려서 나온 패킷은 그 장치로 들어온다.
        let settings = self.cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME)?;
        let encrypted = settings
            .and_then(|s| s.spec.wire_encryption)
            .is_some_and(|w| w.stage >= WireStage::Sending);
        let dev = if encrypted {
            Some(DEVICE.to_owned())
        } else {
            wire.underlay(local).await?.map(|(dev, _)| dev)
        };
        let others = nodes.iter().filter(|n| n.id != self.me);
        let peers: Vec<_> = others.filter_map(|n| n.status.underlay).collect();
        Ok(match dev {
            Some(dev) => wire.closed_port(&dev, &peers, VXLAN_PORT).await,
            None => None,
        })
    }

    /// 바뀌었으면 노드 상태에 쓴다. 옛 버전 노드가 있으면 쓰지 않는다.
    async fn write(&self, nodes: &[Node], report: Vec<NodeMirror>) -> anyhow::Result<()> {
        if !all_have(nodes, PORT_MIRROR) {
            return Ok(());
        }
        bootstrap::update_node_status(&self.cluster, |status| {
            let changed = status.mirrors != report;
            status.mirrors = report.clone();
            changed
        })
        .await
        .context("cannot record the port mirroring state")
    }
}

/// 미러 `id`의 장치인지(이름에 id의 끝 8자리가 있다)
fn belongs(device: &str, id: Uuid) -> bool {
    let hex = id.simple().to_string();
    device.get(4..12) == Some(&hex[hex.len() - 8..])
}

/// 셈에서 나온 보고에 맞추다 생긴 문제를 더한다.
fn report(plan: &MirrorPlan, done: &MirrorSync, closed: Option<&str>) -> Vec<NodeMirror> {
    let mut out = plan.report.clone();
    for m in out.iter_mut().filter(|m| m.error.is_none()) {
        let mine = |name: &str| belongs(name, m.id);
        let device = done.devices.iter().find(|(name, _)| mine(name));
        let tap = || {
            let mut failed = done.taps.iter();
            failed.find(|(tap, _)| {
                let filters = plan.taps.get(*tap).into_iter().flatten();
                filters.into_iter().any(|f| mine(&f.to))
            })
        };
        let receives = plan
            .devices
            .iter()
            .any(|d| matches!(d, MirrorDevice::VxlanIn { name, .. } if mine(name)));
        let message = device
            .or_else(tap)
            .map(|(_, e)| e.clone())
            .or_else(|| closed.filter(|_| receives).map(String::from));
        m.error = message.map(|message| MirrorProblem::Failed { message });
    }
    out
}

/// 셈에 쓰는 것이 바뀔 때까지 기다린다. 구독이 끊기면 돌아가 다시 구독하게 한다. 구독이 없으면 기다리기만 한다.
async fn changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    let matters = |kind: Kind| {
        matches!(
            kind,
            Kind::PortMirror
                | Kind::Vm
                | Kind::Node
                | Kind::Folder
                | Kind::Network
                | Kind::SecurityGroup
        )
    };
    loop {
        match w.next().await {
            Ok(WatchEvent::Put { kind, .. } | WatchEvent::Deleted { kind, .. })
                if !matters(kind) => {}
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orbivisor_types::port_mirror::TapMirror;

    use super::*;

    #[test]
    fn problems_land_on_their_mirror() {
        let id = |n: u128| Uuid::from_u128(n);
        let row = |n| NodeMirror {
            id: id(n),
            nics: 1,
            error: None,
        };
        let receiver = MirrorDevice::VxlanIn {
            name: "oplm00000003i".into(),
            vni: 1,
            local: "10.0.0.1".parse().unwrap(),
            tap: "t".into(),
        };
        let to = |dev: &str| TapMirror {
            slot: 0,
            to: dev.into(),
            out: true,
            r#in: true,
        };
        let plan = MirrorPlan {
            devices: vec![receiver],
            taps: BTreeMap::from([("tap2".to_owned(), vec![to("oplm00000002o")])]),
            report: vec![row(1), row(2), row(3), row(4)],
        };
        let done = MirrorSync {
            devices: BTreeMap::from([("oplm00000001o".to_owned(), "no device".to_owned())]),
            taps: BTreeMap::from([("tap2".to_owned(), "no filter".to_owned())]),
        };
        let errors: Vec<_> = report(&plan, &done, Some("closed"))
            .into_iter()
            .map(|m| {
                m.error.map(|e| match e {
                    MirrorProblem::Failed { message } => message,
                    other => panic!("{other:?}"),
                })
            })
            .collect();
        let s = |x: &str| Some(x.to_owned());
        assert_eq!(errors, [s("no device"), s("no filter"), s("closed"), None]);
    }
}
