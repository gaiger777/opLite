//! 계량(계획 87-2)의 노드 일: 리더가 모든 노드가 기능 `metering`을 알 때 한 번 켜고(설계 §8.2), 구성원마다 곁 장부의 빈
//! 구간을 이웃에서 메우고(노드 사이 RPC `ReadMeteringRange` — §4.4), 하루 한 번 보존 정리를 한다(§4.3). 정리 작업
//! (`janitor`)의 tick이 부른다.

use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::store::NodeMode;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{MeteringRangeRequest, Peers};
use orbivisor_types::metering::{MeteringSettings, utc_day};
use orbivisor_types::node::{METERING, Node, all_have};

use crate::state::AppState;

/// 메우기 RPC 한 번의 제한 시간
const RANGE_TIMEOUT: Duration = Duration::from_secs(30);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 리더: 모든 노드가 기능을 알고 설정에 `metering`이 아직 없으면 한 번 켠다(업그레이드한 클러스터도 — 결정 7). 이 쓰기를
/// 적용하는 엔트리가 모든 VM·볼륨의 `baseline`이다. 켰으면 참.
pub(crate) async fn ensure_enabled(cluster: &Cluster, nodes: &[Node]) -> bool {
    if !all_have(nodes, METERING) {
        return false;
    }
    match crate::settings::current(cluster) {
        Ok(s) if s.spec.metering.is_none() => {}
        _ => return false,
    }
    let written = crate::settings::write(cluster, None, |spec| {
        if spec.metering.is_none() {
            spec.metering = Some(MeteringSettings::default());
        }
        Ok(())
    })
    .await;
    match written {
        Ok(_) => {
            tracing::info!("every node can meter VM usage; metering is on");
            true
        }
        Err(e) => {
            tracing::info!(error = %e.message, "metering was not turned on (another writer?)");
            false
        }
    }
}

/// 구성원마다: 빈 구간을 이웃에서 메우고, 오늘 보존 정리를 아직 하지 않았으면 한다. 관찰 노드는 장부를 쓰지 않는다.
pub(crate) async fn upkeep(state: &AppState) {
    let cluster = &state.cluster;
    if cluster.mode() == NodeMode::Observer {
        return;
    }
    if let (Ok(ledger), Some(peers)) = (cluster.metering_state(), &state.peers) {
        for (from, to) in ledger.gaps {
            match fill(cluster, peers, from, to).await {
                Ok(true) => {
                    tracing::info!(from, to, "filled a missed range of the metering ledger")
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::info!(from, to, error = %e, "cannot fill the metering ledger yet")
                }
            }
        }
    }
    let today = utc_day(now_ms());
    if cluster.metering_pruned_day().ok().flatten() == Some(today) {
        return;
    }
    // 한 번에 한도(`PRUNE_BUDGET`)만 — 저장소 스레드를 오래 잡지 않게 쪼개 한다.
    for _ in 0..1000 {
        match cluster.metering_prune(now_ms()).await {
            Ok(r) if r.more => tokio::task::yield_now().await,
            Ok(r) => {
                if r.folded_days + r.deleted_daily + r.deleted_events > 0 {
                    tracing::info!(
                        folded_days = r.folded_days,
                        deleted_daily = r.deleted_daily,
                        deleted_events = r.deleted_events,
                        "metering retention"
                    );
                }
                return;
            }
            Err(e) => {
                tracing::warn!(error = %e, "metering retention failed");
                return;
            }
        }
    }
}

/// 빈 구간 하나를 구성원 하나(리더 먼저)에서 받는다. 다 받았으면 참(빈 구간을 지운다), 받을 곳이 없으면 거짓.
async fn fill(cluster: &Cluster, peers: &Peers, from: u64, to: u64) -> Result<bool, String> {
    let members = cluster.members();
    let mut sources: Vec<(NodeId, String)> = members
        .leader
        .and_then(|l| members.addr(l).map(|a| (l, a.to_string())))
        .into_iter()
        .collect();
    for (id, addr) in members.voters.iter().chain(members.learners.iter()) {
        if !sources.iter().any(|(s, _)| s == id) {
            sources.push((*id, addr.clone()));
        }
    }
    sources.retain(|(id, _)| *id != cluster.id());
    let mut last_error = String::from("no other member");
    'sources: for (node, addr) in sources {
        let mut cursor = None;
        loop {
            let req = MeteringRangeRequest { from, to, cursor };
            let page = match peers
                .read_metering_range(node, &addr, req, RANGE_TIMEOUT)
                .await
            {
                Ok(Some(page)) => page,
                Ok(None) => {
                    last_error = format!("{node} does not serve the metering ledger");
                    continue 'sources;
                }
                Err(s) => {
                    last_error = format!("{node}: {}", s.message());
                    continue 'sources;
                }
            };
            cursor = page.next;
            cluster
                .metering_import(page)
                .await
                .map_err(|e| e.to_string())?;
            if cursor.is_none() {
                cluster
                    .metering_close_gap(from, to)
                    .await
                    .map_err(|e| e.to_string())?;
                return Ok(true);
            }
        }
    }
    Err(last_error)
}
