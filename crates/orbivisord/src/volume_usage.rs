//! 볼륨의 실제 사용 다시 재기(`orbivisor_api::volume_usage`)를 노드에서 돌린다: 켠 뒤 처음 한 번은 흔든 간격의 절반 뒤,
//! 그다음은 [`REFRESH_EVERY`](orbivisor_api::volume_usage::REFRESH_EVERY)를 노드·바퀴마다 흔든 간격마다.

use std::sync::Arc;

use orbivisor_cluster::Cluster;
use orbivisor_driver::Storage;
use orbivisor_types::task::now_ms;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use orbivisor_api::volume_usage::{REFRESH_EVERY, jittered, refresh_once};

pub struct VolumeUsage {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl VolumeUsage {
    pub fn spawn(cluster: Arc<Cluster>, storage: Arc<dyn Storage>, node: Uuid) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut wait = jittered(REFRESH_EVERY, node, 0) / 2;
            for round in 1u64.. {
                tokio::select! {
                    _ = &mut rx => return,
                    () = tokio::time::sleep(wait) => {}
                }
                tokio::select! {
                    _ = &mut rx => return,
                    r = refresh_once(&cluster, storage.as_ref(), node, now_ms) => match r {
                        Ok(done) if done.written > 0 || done.failed > 0 => tracing::debug!(
                            measured = done.measured,
                            written = done.written,
                            failed = done.failed,
                            "refreshed volume usage"
                        ),
                        Ok(_) => {}
                        Err(e) => tracing::warn!(error = %e, "cannot refresh volume usage"),
                    }
                }
                wait = jittered(REFRESH_EVERY, node, round);
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}
