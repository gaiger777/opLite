//! 노드 USB 루프 `UsbKeeper`(계획 187): 5초마다 꽂힌 장치를 읽고(`orbivisor_driver::usb::discover`) `NodeStatus.usb`를 **바뀔
//! 때만**(모든 노드가 기능 `usb-redirect`를 알릴 때만) 쓴다. 장치가 없는 노드는 아무것도 쓰지 않는다.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_driver::usb::discover;
use orbivisor_types::node::{NodeSpec, USB_REDIRECT};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::bootstrap;

/// 다시 읽는 간격
const REFRESH: Duration = Duration::from_secs(5);

/// 노드 USB 루프 작업
pub struct UsbKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl UsbKeeper {
    /// `root`: sysfs·procfs 뿌리(실제 노드는 `/`)
    pub fn spawn(cluster: Arc<Cluster>, root: PathBuf) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(REFRESH);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    _ = interval.tick() => {}
                }
                tokio::select! {
                    _ = &mut rx => return,
                    () = round(&cluster, root.clone()) => {}
                }
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn round(cluster: &Cluster, root: PathBuf) {
    let found = match tokio::task::spawn_blocking(move || discover(&root)).await {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, "usb discovery panicked");
            return;
        }
    };
    let me = cluster.id().0;
    let Ok(Some(node)) = cluster.get::<NodeSpec>(me) else {
        return;
    };
    if node.status.usb == found || !crate::hardware::ready(cluster, me, USB_REDIRECT) {
        return;
    }
    let written = bootstrap::update_node_status(cluster, |status| {
        if status.usb == found {
            return false;
        }
        status.usb = found.clone();
        true
    })
    .await;
    if let Err(e) = written {
        tracing::warn!(
            error = format!("{e:#}"),
            "cannot record the node usb devices"
        );
    }
}
