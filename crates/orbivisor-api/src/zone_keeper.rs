//! 영역 관리자(계획 107 §2.3): 리더에서만, 모든 노드가 `network-zones`를 알릴 때 이미 있는 네트워크의 영역을 만든다 —
//! 네트워크의 뒷받침([`NetworkSpec::zone_backing`])마다 그 뒷받침의 영역이 없으면 이름 `auto_name`(쓰였으면 `-2`, `-3` …)으로.
//! SDN(OVN)이 세워졌으면 빈 클러스터에서도 `overlay` 영역을 만든다(사용자가 바로 고를 수 있게). 동시 만들기·이름 겹침은
//! Raft 겹침 키(`zone-backing`)·이름이 하나만 받으므로 거절은 조용히 넘긴다(다음 고리에서 다시 본다). 30초마다 본다.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_types::audit::AuditTarget;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::network_zone::{NetworkZone, NetworkZoneSpec, ZoneBacking};
use orbivisor_types::node::NETWORK_ZONES;
use orbivisor_types::resource::Resource;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::audit::system_entry;
use crate::state::AppState;

/// 자동으로 만든 영역의 설명
pub const AUTO_DESCRIPTION: &str = "created automatically for existing networks";

/// 영역 관리 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct ZoneKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ZoneKeeper {
    pub fn spawn(state: Arc<AppState>, every: Duration) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, every, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 기본 간격
pub const ZONE_KEEPER_INTERVAL: Duration = Duration::from_secs(30);

async fn run(state: Arc<AppState>, every: Duration, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let ticker = ZoneTicker::new(state);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(ticker.tick_once()) => {}
        }
    }
}

/// 한 고리의 일(시험이 직접 부른다)
pub struct ZoneTicker {
    state: Arc<AppState>,
}

impl ZoneTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }

    /// 리더이고 모든 노드가 `network-zones`를 알리면 빠진 영역을 만든다. 만든 영역 이름들을 돌려준다.
    pub async fn tick_once(&self) -> Vec<String> {
        let cluster = &self.state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            return Vec::new();
        }
        if !crate::cluster::missing_feature(cluster, NETWORK_ZONES).is_ok_and(|m| m.is_empty()) {
            return Vec::new();
        }
        if cluster.read_barrier().await.is_err() {
            return Vec::new();
        }
        let (Ok((_, networks)), Ok((_, zones))) = (
            cluster.list::<NetworkSpec>(),
            cluster.list::<NetworkZoneSpec>(),
        ) else {
            return Vec::new();
        };
        let mut wanted: Vec<ZoneBacking> = Vec::new();
        for backing in networks.iter().filter_map(|n| n.spec.zone_backing()) {
            if !wanted.contains(&backing) {
                wanted.push(backing);
            }
        }
        if crate::sdn::require_ready(cluster).is_ok() && !wanted.contains(&ZoneBacking::Overlay {})
        {
            wanted.push(ZoneBacking::Overlay {});
        }
        let held: BTreeSet<String> = zones.iter().map(|z| z.spec.backing.key()).collect();
        let mut names: BTreeSet<String> = zones.iter().map(|z| z.name.clone()).collect();
        let mut made = Vec::new();
        for backing in wanted.into_iter().filter(|b| !held.contains(&b.key())) {
            let spec = NetworkZoneSpec {
                backing,
                description: AUTO_DESCRIPTION.into(),
                mtu: None,
                tags: None,
                evpn: None,
            };
            // 옛 네트워크의 브리지·physnet 이름은 같은 규칙으로 검증되었다. 그래도 맞지 않으면 만들지 않는다.
            if spec.validate().is_err() {
                continue;
            }
            let name = free_name(&spec.backing.auto_name(), &names);
            let key = spec.backing.key();
            let zone: NetworkZone = Resource::new(name.clone(), spec);
            match cluster.create(&zone).await {
                Ok(_) => {
                    names.insert(name.clone());
                    self.state.audit.record(system_entry(
                        "network-zone.auto",
                        AuditTarget {
                            kind: "network-zones".into(),
                            key: name.clone(),
                        },
                        format!("zone {name} created for backing {key}"),
                    ));
                    made.push(name);
                }
                Err(e) => tracing::debug!(zone = %name, error = %e, "zone keeper: not created"),
            }
        }
        made
    }
}

/// `base`가 쓰였으면 `base-2`, `base-3` …
fn free_name(base: &str, taken: &BTreeSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base}-{i}"))
        .find(|n| !taken.contains(n))
        .expect("an unused suffix")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_get_a_suffix_when_taken() {
        let taken: BTreeSet<String> = ["vxlan", "vxlan-2"].into_iter().map(String::from).collect();
        assert_eq!(free_name("overlay", &taken), "overlay");
        assert_eq!(free_name("vxlan", &taken), "vxlan-3");
    }
}
