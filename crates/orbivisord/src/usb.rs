//! 노드 USB 루프 `UsbKeeper`(계획 187): 5초마다 꽂힌 장치를 읽고(`orbivisor_driver::usb::discover`) `NodeStatus.usb`를 **바뀔
//! 때만**(모든 노드가 기능 `usb-redirect`를 알릴 때만) 쓴다. 장치가 없는 노드는 아무것도 쓰지 않는다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_api::usb_agent::UsbAgent;
use orbivisor_cluster::Cluster;
use orbivisor_driver::usb::discover;
use orbivisor_driver::usb_unit::USBREDIRECT;
use orbivisor_types::node::{NodeSpec, USB_REDIRECT};
use orbivisor_types::usb::{UsbBlock, UsbClass, UsbDevice};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::bootstrap;

/// 다시 읽는 간격
const REFRESH: Duration = Duration::from_secs(5);

/// 노드 USB 루프 작업
pub struct UsbKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    agent: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

impl UsbKeeper {
    /// `root`: sysfs·procfs 뿌리(실제 노드는 `/`). `agent`(VM에 잇는 쪽)도 함께 돌린다.
    pub fn spawn(cluster: Arc<Cluster>, root: PathBuf, agent: Option<Arc<UsbAgent>>) -> Self {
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
        let agent = agent.map(|a| {
            let (stop, rx) = oneshot::channel();
            (stop, tokio::spawn(a.run(rx)))
        });
        Self {
            shutdown,
            task,
            agent,
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
        if let Some((stop, task)) = self.agent {
            let _ = stop.send(());
            let _ = task.await;
        }
    }
}

async fn round(cluster: &Cluster, root: PathBuf) {
    let read = move || {
        let mut found = discover(&root);
        if !Path::new(USBREDIRECT).exists() {
            for d in &mut found {
                d.blocked = d.blocked.or(Some(UsbBlock::Unsupported));
            }
        }
        found
    };
    let mut found = match tokio::task::spawn_blocking(read).await {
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
    keep_class(&mut found, &node.status.usb);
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

/// VM이 쓰는 동안에는 노드의 드라이버가 떨어져 네트워크·시리얼 어댑터의 종류를 알 수 없다: 앞서 안 것을 지킨다.
fn keep_class(found: &mut [UsbDevice], before: &[UsbDevice]) {
    for d in found.iter_mut().filter(|d| d.class == UsbClass::Other) {
        let same = |b: &&UsbDevice| {
            (&b.port, &b.vendor_id, &b.product_id, &b.serial)
                == (&d.port, &d.vendor_id, &d.product_id, &d.serial)
        };
        if let Some(b) = before.iter().find(same) {
            d.class = b.class;
        }
    }
}
