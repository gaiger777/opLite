//! VM 사용량 계량의 노드 몫(계획 87-3): 계량기([`collector::Collector`])와 그것을 돌리는 주기 일 — 설정의 켜짐을 읽고,
//! 닫을 시간을 닫아 대기열에 두고, 1분마다 체크포인트를 쓰고, 대기열을 `Command::Meter`로 낸다. 표본기가 5초마다 읽기를
//! 넘기고, reconciler·마이그레이션 원본이 QEMU를 끄기 직전에 마지막 읽기를 부르며, 노드 사이 RPC `ReadOpenUsage`가 열린 칸을
//! 읽는다.

pub mod collector;

use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_types::metering::UsageSlot;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

pub use collector::{Collector, Reading, now_ms};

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
