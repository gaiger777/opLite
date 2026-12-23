//! 계량(계획 87-2)의 노드 일: 리더가 모든 노드가 기능 `metering`을 알 때 한 번 켜고(설계 §8.2), 구성원마다 곁 장부의 빈
//! 구간을 이웃에서 메우고(노드 사이 RPC `ReadMeteringRange` — §4.4), 하루 한 번 보존 정리를 한다(§4.3). 정리 작업
//! (`janitor`)의 tick이 부른다.

use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::metering::{clip_ranges, merge_ranges};
use orbivisor_cluster::store::NodeMode;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{MeteringRangeRequest, Peers};
use orbivisor_types::metering::{MeteringSettings, utc_day};
use orbivisor_types::node::{METERING, Node, all_have};

use crate::state::AppState;

/// 메우기 RPC 한 번의 제한 시간
const RANGE_TIMEOUT: Duration = Duration::from_secs(30);
/// 한 구성원이 "없다"고 알릴 수 있는 구간 수의 끝. 넘으면 대답이 없는 것으로 친다 —
/// 잘게 쪼갠 목록으로 채우기마다 묻는 횟수와 빈칸 목록을 부풀리지 못하게.
const MAX_MISSING: usize = 1024;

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
            if let Err(e) = fill(cluster, peers, from, to).await {
                tracing::info!(from, to, error = %e, "cannot fill the metering ledger yet")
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

/// 빈 구간 하나를 다른 구성원들(리더 먼저)에서 받는다: 구성원마다 아직 못 받은 부분만 묻고, 답한 구성원에게도 없던 부분은
/// 다음 구성원에게 묻는다. 다 받았으면 빈 구간을 지운다. 모든 구성원이 답했는데도 남은 부분은 어느 구성원에게도 없으니(모두가
/// 스냅샷으로 다시 합류했거나 상태 복원) 잃은 구간으로 옮긴다 — 그러지 않으면 모든 구성원이 빈 구간을 안고 질의에 영영 답하지
/// 못한다. 답하지 못한 구성원(꺼짐·적용이 뒤처짐·옛 판)이 있으면 잃었다고 하지 않고 다음 tick에 다시 묻는다.
async fn fill(cluster: &Cluster, peers: &Peers, from: u64, to: u64) -> Result<(), String> {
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
    let n = sources.len();
    let settled = settle((from, to), n, move |i, range| {
        let (node, addr) = sources[i].clone();
        ask_range(cluster, peers, node, addr, range)
    })
    .await;
    if settled.remaining == [(from, to)] {
        return Err(settled.error.unwrap_or_default());
    }
    cluster
        .metering_settle_gap((from, to), settled.remaining.clone(), settled.lost.clone())
        .await
        .map_err(|e| e.to_string())?;
    if !settled.lost.is_empty() {
        tracing::warn!(
            from,
            to,
            lost = ?settled.lost,
            "no member has part of the metering ledger; that part is lost (usage in it is missing)"
        );
    } else if settled.remaining.is_empty() {
        tracing::info!(from, to, "filled a missed range of the metering ledger");
    }
    match settled.error {
        Some(e) if !settled.remaining.is_empty() => Err(e),
        _ => Ok(()),
    }
}

/// 구성원 하나에게 한 구간을 물은 결과
#[derive(Debug)]
enum Asked {
    /// 준 것은 넣었다 — 그 구성원에게도 없던 부분
    Got(Vec<(u64, u64)>),
    /// 답을 받지 못했다
    NoAnswer(String),
}

/// 메우기 한 번의 결과
#[derive(Debug, PartialEq, Eq)]
struct Settled {
    /// 아직 못 받은 부분(다음에 다시)
    remaining: Vec<(u64, u64)>,
    /// 모든 구성원이 답했는데 아무에게도 없던 부분
    lost: Vec<(u64, u64)>,
    error: Option<String>,
}

/// `gap`을 구성원 `0..sources`에게 차례로(`ask`) 묻는다 — 구성원마다 앞 구성원들에게 없던 부분만.
async fn settle<F, Fut>(gap: (u64, u64), sources: usize, mut ask: F) -> Settled
where
    F: FnMut(usize, (u64, u64)) -> Fut,
    Fut: std::future::Future<Output = Asked>,
{
    let mut remaining = vec![gap];
    let mut all_answered = true;
    let mut error = (sources == 0).then(|| "no other member".to_string());
    for i in 0..sources {
        if remaining.is_empty() {
            break;
        }
        let mut still = Vec::new();
        for range in remaining {
            match ask(i, range).await {
                Asked::Got(missing) => still.extend(clip_ranges(&missing, range.0, range.1)),
                Asked::NoAnswer(e) => {
                    all_answered = false;
                    error = Some(e);
                    still.push(range);
                }
            }
        }
        remaining = merge_ranges(still);
    }
    if all_answered {
        Settled {
            remaining: Vec::new(),
            lost: remaining,
            error: None,
        }
    } else {
        Settled {
            remaining,
            lost: Vec::new(),
            error,
        }
    }
}

/// 구성원 `node`에서 [from, to]를 쪽으로 받아 넣는다(부분 메우기 — 그 구성원에게 없는 부분은 알려 준다).
async fn ask_range(
    cluster: &Cluster,
    peers: &Peers,
    node: NodeId,
    addr: String,
    (from, to): (u64, u64),
) -> Asked {
    let mut cursor = None;
    let mut missing = Vec::new();
    loop {
        let req = MeteringRangeRequest {
            from,
            to,
            cursor,
            partial: true,
        };
        let page = match peers
            .read_metering_range(node, &addr, req, RANGE_TIMEOUT)
            .await
        {
            Ok(Some(page)) => page,
            Ok(None) => {
                return Asked::NoAnswer(format!("{node} does not serve the metering ledger"));
            }
            Err(s) => return Asked::NoAnswer(format!("{node}: {}", s.message())),
        };
        if cursor.is_none() {
            if page.missing.len() > MAX_MISSING {
                return Asked::NoAnswer(format!(
                    "{node} reported {} missing ranges (more than {MAX_MISSING})",
                    page.missing.len()
                ));
            }
            missing = page.missing.clone();
        }
        cursor = page.next;
        if let Err(e) = cluster.metering_import(page).await {
            return Asked::NoAnswer(e.to_string());
        }
        if cursor.is_none() {
            return Asked::Got(missing);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 구성원마다 없는 구간을 정해 두고 묻는다(답하지 못하는 구성원은 None).
    async fn run(
        gap: (u64, u64),
        members: Vec<Option<Vec<(u64, u64)>>>,
    ) -> (Settled, Vec<(usize, (u64, u64))>) {
        let asked = std::sync::Mutex::new(Vec::new());
        let n = members.len();
        let settled = settle(gap, n, |i, range| {
            asked.lock().unwrap().push((i, range));
            let answer = match &members[i] {
                Some(lacks) => Asked::Got(clip_ranges(lacks, range.0, range.1)),
                None => Asked::NoAnswer(format!("member {i} is off")),
            };
            async move { answer }
        })
        .await;
        (settled, asked.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_member_with_the_whole_range_fills_it() {
        let (s, asked) = run((1, 100), vec![Some(vec![]), Some(vec![])]).await;
        assert_eq!(
            s,
            Settled {
                remaining: vec![],
                lost: vec![],
                error: None
            }
        );
        assert_eq!(asked, vec![(0, (1, 100))], "the second member is not asked");
    }

    /// 앞 구성원에게 없던 부분만 다음 구성원에게 묻는다.
    #[tokio::test]
    async fn the_next_member_is_asked_only_for_what_is_still_missing() {
        let (s, asked) = run((1, 100), vec![Some(vec![(1, 40)]), Some(vec![(90, 200)])]).await;
        assert_eq!(
            s,
            Settled {
                remaining: vec![],
                lost: vec![],
                error: None
            }
        );
        assert_eq!(asked, vec![(0, (1, 100)), (1, (1, 40))]);
    }

    /// 랩 12-22: 두 구성원이 차례로 빈 저장소로 다시 합류해 둘 다 앞 구간이 없다 — 모두 답했으니 그 부분은 잃은 것이고,
    /// 한 구성원에게 있는 뒤 부분은 받는다.
    #[tokio::test]
    async fn a_range_no_member_has_is_lost_once_every_member_answered() {
        let (s, _) = run((1, 1590286), vec![Some(vec![(1, 1590027)])]).await;
        assert_eq!(
            s,
            Settled {
                remaining: vec![],
                lost: vec![(1, 1590027)],
                error: None
            }
        );
    }

    /// 꺼진 구성원에게 있을 수 있으니 잃었다고 하지 않는다(받은 부분만 줄인다).
    #[tokio::test]
    async fn a_member_that_did_not_answer_keeps_the_rest_a_gap() {
        let (s, _) = run((1, 100), vec![Some(vec![(1, 40)]), None]).await;
        assert_eq!(
            s,
            Settled {
                remaining: vec![(1, 40)],
                lost: vec![],
                error: Some("member 1 is off".into())
            }
        );
    }

    /// 다른 구성원이 없으면(혼자 남은 노드·상태 복원) 아무에게도 없다.
    #[tokio::test]
    async fn without_other_members_the_gap_is_lost() {
        let (s, _) = run((1, 9), vec![]).await;
        assert_eq!(
            s,
            Settled {
                remaining: vec![],
                lost: vec![(1, 9)],
                error: None
            }
        );
    }
}
