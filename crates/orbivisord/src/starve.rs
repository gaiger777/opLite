//! 굶김 시험의 고리(설계 §3.4). 시험 빌드(`starve-it`)에만 있고 제어 소켓에 경로 둘을 더한다.
//!
//! - `POST /v1/test/block-api`: `api` 실행기의 작업자를 모두 `[test] block_api_ms` 동안 동기 sleep으로
//!   막는다. 모두 막힌 뒤에 답한다.
//! - `GET /v1/test/raft`: 이 노드가 아는 Raft 리더·임기와, 리더면 노드별 HA 리스 나이(밀리초)

use std::collections::BTreeMap;
use std::sync::{Arc, Barrier, Mutex, OnceLock, Weak};
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::{get, post};
use orbivisor_cluster::Cluster;
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::time::Instant;
use uuid::Uuid;

struct Hooks {
    api: Handle,
    block: Duration,
    /// 지금 멤버의 클러스터 저장소. 닫힌 저장소를 붙잡지 않게 약한 참조로 둔다.
    cluster: Mutex<Weak<Cluster>>,
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// 실행기를 만든 뒤 한 번 부른다.
pub fn install(api: Handle, block: Duration) {
    let hooks = Hooks {
        api,
        block,
        cluster: Mutex::new(Weak::new()),
    };
    assert!(
        HOOKS.set(hooks).is_ok(),
        "the test hooks are already installed"
    );
}

/// 멤버가 되면(다시 시작 포함) 그 클러스터 저장소를 알린다.
pub fn set_cluster(cluster: Weak<Cluster>) {
    if let Some(hooks) = HOOKS.get() {
        *hooks.cluster.lock().unwrap() = cluster;
    }
}

/// 지금 멤버의 클러스터 저장소(멤버가 아니면 없다). 장애 주입 고리(`chaos-it`)도 쓴다.
pub fn cluster() -> Option<Arc<Cluster>> {
    HOOKS
        .get()
        .and_then(|h| h.cluster.lock().unwrap().upgrade())
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/v1/test/block-api", post(block_api))
        .route("/v1/test/raft", get(raft))
}

async fn block_api() -> StatusCode {
    let Some(hooks) = HOOKS.get() else {
        return StatusCode::NOT_FOUND;
    };
    let workers = hooks.api.metrics().num_workers();
    let started = Arc::new(Barrier::new(workers + 1));
    for _ in 0..workers {
        let started = started.clone();
        let block = hooks.block;
        hooks.api.spawn(async move {
            started.wait();
            std::thread::sleep(block);
        });
    }
    // 작업자가 모두 하나씩 받아 막힐 때까지 기다린다(막힌 작업자는 다음 작업을 받지 못한다).
    let _ = tokio::task::spawn_blocking(move || started.wait()).await;
    StatusCode::NO_CONTENT
}

async fn raft() -> Result<axum::Json<Value>, StatusCode> {
    let cluster = cluster().ok_or(StatusCode::NOT_FOUND)?;
    let leases = cluster.leases();
    let now = Instant::now();
    let ages: BTreeMap<Uuid, u128> = leases
        .renewed
        .iter()
        .map(|(id, at)| (id.0, now.saturating_duration_since(*at).as_millis()))
        .collect();
    // Raft 로그 창(계획 79 리뷰 1 — 장시간 측정이 RSS와 함께 적는다): 마지막 로그·적용·스냅샷·지운 곳의 인덱스
    // 이 노드가 적용한 멤버십: 투표 멤버와 아직 공동 구성(joint — 멤버를 바꾸는 중)인지. 공동 구성인 동안 리더를 잃으면 옛 구성의
    // 과반수 없이는 새 리더를 뽑지 못한다(장애 주입 시험이 결함을 넣기 전에 끝나기를 기다린다).
    let (last_log, applied, snapshot, purged, voters, joint) = cluster
        .raft()
        .map(|r| {
            let m = r.metrics().borrow().clone();
            let membership = m.membership_config.membership();
            (
                m.last_log_index,
                m.last_applied.map(|l| l.index),
                m.snapshot.map(|l| l.index),
                m.purged.map(|l| l.index),
                membership.voter_ids().map(|id| id.0).collect::<Vec<_>>(),
                membership.get_joint_config().len() > 1,
            )
        })
        .unwrap_or_default();
    Ok(axum::Json(json!({
        "node": cluster.id().0,
        "leader": cluster.members().leader.map(|id| id.0),
        "term": leases.term,
        "lease_age_ms": ages,
        "last_log_index": last_log,
        "last_applied_index": applied,
        "snapshot_index": snapshot,
        "purged_index": purged,
        "voters": voters,
        "joint_membership": joint,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtimes;

    /// 답하면 `api`의 작업자가 모두 막혀 새 작업을 돌리지 못하고, 다른 실행기는 그대로 돈다.
    #[test]
    fn block_api_occupies_every_api_worker() {
        let rt = Runtimes::new(3, 2).unwrap();
        let h = rt.handles();
        install(h.api.clone(), Duration::from_secs(2));
        rt.core.block_on(async {
            assert_eq!(block_api().await, StatusCode::NO_CONTENT);
            let api = h.api.spawn(async {});
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert!(!api.is_finished());
            h.work.spawn(async {}).await.unwrap();
            api.await.unwrap();
        });
    }
}
