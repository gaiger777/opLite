//! VM 사용량 계량의 노드 몫(계획 87-3): 계량기([`collector::Collector`])와 그것을 돌리는 주기 일 — 설정의 켜짐을 읽고,
//! 닫을 시간을 닫아 대기열에 두고, 1분마다 체크포인트를 쓰고, 대기열을 `Command::Meter`로 낸다. 표본기가 5초마다 읽기를
//! 넘기고, reconciler·마이그레이션 원본이 QEMU를 끄기 직전에 마지막 읽기를 부르며, 노드 사이 RPC `ReadOpenUsage`가 열린 칸을
//! 읽는다.

pub mod collector;

use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_types::energy::carbon;
use orbivisor_types::metering::UsageSlot;
use orbivisor_types::node::{GPU, USAGE_ENERGY};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

pub use collector::{Collector, Intensity, Reading, now_ms};

/// 주기 일의 간격(닫기는 정시+2분 뒤라 이 정도 늦어도 된다)
pub const TICK: Duration = Duration::from_secs(10);
/// 마지막 읽기를 기다리는 시간(끄기를 오래 막지 않는다)
pub const FINAL_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// VM 하나를 지금 읽는 곳(표본기와 같은 읽기 — 마지막 읽기가 쓴다)
#[async_trait::async_trait]
pub trait VmReader: Send + Sync {
    async fn read(&self, vm: Uuid, pid: u32) -> Option<Reading>;
}

/// 계량기 + 마지막 읽기에 쓰는 읽는 곳
pub struct Meter {
    pub collector: Arc<Collector>,
    reader: Arc<dyn VmReader>,
}

impl Meter {
    pub fn new(collector: Arc<Collector>, reader: Arc<dyn VmReader>) -> Self {
        Self { collector, reader }
    }
}

#[async_trait::async_trait]
impl orbivisor_driver::FinalRead for Meter {
    async fn final_read(&self, vm: Uuid) {
        if !self.collector.enabled() {
            return;
        }
        let Some(pid) = self.collector.pid_of(vm) else {
            return;
        };
        match tokio::time::timeout(FINAL_READ_TIMEOUT, self.reader.read(vm, pid)).await {
            Ok(Some(reading)) => self.collector.observe(reading),
            Ok(None) => {}
            Err(_) => tracing::debug!(%vm, "metering: the last read timed out"),
        }
    }
}

impl orbivisor_peer::OpenUsageSource for Collector {
    fn open_usage(&self, vms: &[Uuid]) -> Vec<UsageSlot> {
        Collector::open_usage(self, vms)
    }
}

/// 계량기의 주기 일
pub struct MeteringLoop {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl MeteringLoop {
    pub fn spawn(collector: Arc<Collector>, cluster: Arc<Cluster>) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(collector, cluster, rx)),
        }
    }

    /// 멈추고 마지막 체크포인트를 쓴다(다시 켜면 이어서 센다).
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 설정의 계량 켜짐(읽지 못하면 모름)
fn enabled_in(cluster: &Cluster) -> Option<bool> {
    match cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME) {
        Ok(s) => Some(s.and_then(|s| s.spec.metering()).is_some_and(|m| m.enabled)),
        Err(_) => None,
    }
}

/// 전력 쌓기(계획 93-3): 기능 `usage-energy`가 모든 노드에 있으면 지금 탄소 설정의 강도(설정이 없으면 늘 모름), 아니면
/// `None`. 읽지 못하면 바깥 `None`(그대로 둔다).
fn energy_in(cluster: &Cluster) -> Option<Option<Intensity>> {
    if !orbivisor_api::cluster::missing_feature(cluster, USAGE_ENERGY)
        .ok()?
        .is_empty()
    {
        return Some(None);
    }
    let settings = cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME).ok()?;
    let c = settings.and_then(|s| s.spec.energy.and_then(|e| e.carbon));
    Some(Some(Arc::new(move |ms| {
        carbon::intensity_at(c.as_ref(), ms)
    })))
}

async fn run(
    collector: Arc<Collector>,
    cluster: Arc<Cluster>,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = interval.tick() => {}
        }
        let now = now_ms();
        if let Some(on) = enabled_in(&cluster) {
            collector.set_enabled(on, now);
        }
        if let Some(energy) = energy_in(&cluster) {
            collector.set_energy(energy);
        }
        // GPU 시간(계획 94)은 기능 `gpu`가 모든 노드에 있을 때만 낸다.
        if let Ok(missing) = orbivisor_api::cluster::missing_feature(&cluster, GPU) {
            collector.set_gpu(missing.is_empty());
        }
        if let Err(e) = collector.seal(now) {
            tracing::warn!(error = %e, "metering: cannot write the outbox");
        }
        if collector.checkpoint_due(now)
            && let Err(e) = collector.checkpoint(now)
        {
            tracing::warn!(error = %e, "metering: cannot write the checkpoint");
        }
        tokio::select! {
            _ = &mut shutdown => break,
            _ = collector.flush(&*cluster, now) => {}
        }
    }
    if let Err(e) = collector.checkpoint(now_ms()) {
        tracing::warn!(error = %e, "metering: cannot write the last checkpoint");
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::energy::{CarbonSettings, EnergySettings};
    use orbivisor_types::node::{Node, NodeSpec};
    use orbivisor_types::resource::Resource;

    use super::*;
    use crate::bootstrap::tests::single_node;

    /// 계획 93-3: 기능 `usage-energy`를 모르는 노드가 있으면(섞인 판) 쌓지 않고, 모두 알면 탄소 설정의 강도로(없으면 모름).
    #[tokio::test]
    async fn energy_follows_the_feature_and_the_carbon_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, node) = single_node(dir.path()).await;
        let mut me: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        me.id = node.0;
        cluster.create(&me).await.unwrap();
        assert!(energy_in(&cluster).unwrap().is_none());

        let mut me = cluster.get::<NodeSpec>(node.0).unwrap().unwrap();
        me.status.features.push(USAGE_ENERGY.into());
        cluster
            .update_status::<NodeSpec>(node.0, &me.status)
            .await
            .unwrap();
        let f = energy_in(&cluster)
            .unwrap()
            .expect("every node has the feature");
        assert_eq!(f(1_800_000_000_000), None);

        let settings = Resource::new(
            SETTINGS_NAME,
            SettingsSpec {
                energy: Some(EnergySettings {
                    carbon: Some(CarbonSettings {
                        intensity_g_per_kwh: 424,
                        ..CarbonSettings::default()
                    }),
                    ..EnergySettings::default()
                }),
                ..SettingsSpec::default()
            },
        );
        cluster.create(&settings).await.unwrap();
        let f = energy_in(&cluster).unwrap().unwrap();
        assert_eq!(f(1_800_000_000_000), Some(424.0));
    }
}
