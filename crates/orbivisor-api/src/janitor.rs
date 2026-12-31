//! 클러스터 정리 작업(견고성 설계 §3). 리더만 `tick`마다 노드·Task·스냅샷 목록을 보고, 오프라인이
//! 유예보다 오래 간 노드의 `pending` Task와 제거된 노드의 끝나지 않은 Task를 실패로 끝내고, 만들
//! Task 없이 남은 `pending` 스냅샷을 지운다. 실패로 끝낸 Task의 정리(볼륨·태그)는 하지 않는다.
//! 예약 스냅샷의 만들기·예약 정리의 삭제를 끝냈으면 실행기처럼 `task_failed`로 VM에 남긴다.
//! 끝난 Task는 기간·개수 기준으로 지운다(웹 정리 설계 §2). 오래 `receiving`인 백업(보내던 클러스터가
//! 끝내지 못한 사본)은 지우기 Task를 만들어 파일과 함께 지운다(엔터프라이즈 설계 §6.1).
//! 끝났거나 쓸 수 없게 된(주인이 없거나 비밀번호가 바뀐) 로그인 세션을 지운다(가용성 설계 §4). 실패로 끝낸
//! Ceph Task가 잡은 자리(`CephStatus.pending`)를 놓는다. 어느 노드도 가리키지 않고 만든 지 1시간이 넘은 CPU 카탈로그
//! (계획 63 §7)를 지우고, 클러스터 CPU 기준을 다시 셈해 기록한다([`crate::cpu_baseline`], 계획 63 §9). 흐름 관측의 상태를
//! 셈하고 끝난 지 7일 지난 관측을 지운다([`crate::flow_watches::upkeep`], 계획 89). 흐름 제안의 stale을 판정하고 닫힌 지
//! 30일 지난 제안을 지운다([`crate::flow_suggestions::upkeep`], 계획 89-6). 임대가 지난 클러스터 사이 옮기기 예약을
//! 되돌린다([`crate::fleet_incoming::upkeep`], 계획 90-5).
//! 리더가 아니어도 하는 일: 이 노드의 AI 도우미 대화·사용량 파일의 보존 청소(계획 84 §7), 계량 곁 장부의 빈 구간
//! 메우기와 보존 정리(계획 87-2). 리더는 모든 노드가 기능을 알 때 계량을 한 번 켠다.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::alert::silence::{AlertSilence, AlertSilenceSpec, SILENCE_KEEP_MS};
use orbivisor_types::auth::{ApiToken, ApiTokenSpec, Session, SessionSpec, User, UserSpec};
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec};
use orbivisor_types::backup_store::BackupStoreSpec;
use orbivisor_types::clock::{Clock, SystemClock};
use orbivisor_types::cpu::{CpuCatalog, CpuCatalogSpec};
use orbivisor_types::dr::replica::REPLICA_CHAIN;
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::snapshot::{Snapshot, SnapshotPhase, SnapshotSpec};
use orbivisor_types::task::{Task, TaskFailure, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::task_failure::code;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::auth::SESSION_TTL;
use crate::backups::start_backup_delete;
use crate::schedule::{recorded_vm, set_schedule_error, task_failed};
use crate::state::AppState;
use crate::storage_balance::DISK_COOLDOWN;

#[derive(Debug, Clone)]
pub struct ClusterJanitorConfig {
    /// 목록을 확인하는 간격
    pub tick: Duration,
    /// 노드가 이보다 오래 오프라인이면 그 노드의 `pending` Task를 실패로 끝낸다.
    pub offline_grace: Duration,
    /// 만들 Task 없이 `pending`인 스냅샷을 처음 본 뒤 이만큼 지나도 그대로면 지운다. API는 스냅샷을
    /// 만든 뒤 Task를 만들므로 그 사이(전달된 쓰기는 하나에 최대 `write_timeout`)보다 길어야 한다.
    pub orphan_grace: Duration,
    /// 만든 지 이보다 오래된 끝난 Task를 지운다. 만든 시각은 UUIDv7 id의 시각이다.
    pub task_max_age: Duration,
    /// 끝난 Task를 이보다 많이 남기지 않는다(넘으면 오래된 것부터 지운다).
    pub task_max_finished: usize,
    /// 개수 기준으로는 끝난 것을 처음 본 뒤 이만큼 지난 Task만 지운다. 막 끝난 Task를 기다리는
    /// 쪽(oplctl `wait_task`, 웹 `waitForTask`)이 결과를 읽을 시간이다.
    pub finished_grace: Duration,
    /// 만든 지, 그리고 마지막으로 파일을 받은 지(`received_at`) 이보다 오래 `receiving`인 백업을 지운다.
    /// 만든 시각은 UUIDv7 id의 시각이다.
    pub receiving_max_age: Duration,
}

/// 다른 클러스터의 연속 복제가 연 백업 세션(계획 196)은 성공하고 이만큼 지나면 지운다. VM마다 분마다 하나씩 생겨 사람이 볼 Task를 밀어낸다.
/// 실패한 것은 다른 Task처럼 남긴다.
const REPLICA_SESSION_KEEP: Duration = Duration::from_secs(60);

/// 한 tick에 지우는 끝난 Task의 최대 수. 나머지는 다음 tick에 지운다.
const TASK_DELETES_PER_TICK: usize = 200;

/// 어느 노드도 가리키지 않는 CPU 카탈로그를 지우기 전에 만든 뒤 기다리는 시간. 노드는 카탈로그를 만든 뒤 상태에 쓰므로
/// 그 사이에 지우지 않게 넉넉히 둔다(그래도 지워지면 노드의 다음 검사 회차가 다시 만든다).
const CATALOG_UNUSED_AGE: Duration = Duration::from_secs(3600);

impl Default for ClusterJanitorConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(10),
            offline_grace: Duration::from_secs(60),
            orphan_grace: Duration::from_secs(30),
            task_max_age: Duration::from_secs(7 * 24 * 3600),
            task_max_finished: 1000,
            finished_grace: Duration::from_secs(600),
            receiving_max_age: Duration::from_secs(24 * 3600),
        }
    }
}

/// 클러스터 정리 반복 작업. 모든 노드에서 띄우고, 리더인 노드에서만 일한다.
pub struct ClusterJanitor {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ClusterJanitor {
    pub fn spawn(state: Arc<AppState>, config: ClusterJanitorConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, config, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    state: Arc<AppState>,
    config: ClusterJanitorConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut seen = Seen::default();
    let mut ai_swept: Option<Instant> = None;
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        // AI 도우미의 대화·사용량 파일은 노드마다 있으니 리더가 아니어도 치운다(계획 84 §7 보존).
        if ai_swept.is_none_or(|at| at.elapsed() >= AI_SWEEP_EVERY) {
            ai_swept = Some(Instant::now());
            state.ai.sweep(&state);
        }
        // 계량 곁 장부는 구성원마다 있으니 리더가 아니어도 메우고 치운다(계획 87-2).
        tokio::select! {
            _ = &mut shutdown => return,
            _ = crate::metering::upkeep(&state) => {}
        }
        // 선거 중에는 기록이 오래 걸릴 수 있으므로 종료 요청과 겨룬다.
        tokio::select! {
            _ = &mut shutdown => return,
            _ = tick(&state, &config, &mut seen) => {}
        }
    }
}

/// 이전 tick들에서 본 것. 메모리에만 두므로 리더가 바뀌면 유예를 다시 잰다.
#[derive(Debug, Default)]
struct Seen {
    /// 노드가 오프라인으로 처음 보인 시각
    offline_since: HashMap<Uuid, Instant>,
    /// 만들 Task 없이 `pending`인 스냅샷과 처음 그렇게 보인 시각
    orphans: HashMap<Uuid, Instant>,
    /// 끝난 Task와 처음 끝난 것으로 보인 시각
    finished: HashMap<Uuid, Instant>,
    /// 고아 grant·그룹 멤버를 마지막으로 정리한 시각
    grants_swept: Option<Instant>,
    /// 흐름 관측 상태를 마지막으로 셈한 시각(계획 89)
    flow_watches: Option<Instant>,
    /// 흐름 제안을 마지막으로 정리한 시각(계획 89-6)
    flow_suggestions: Option<Instant>,
    /// 공간으로 합치기가 거절된 종류 폴더(계획 102-2 — 따로 둔다)
    spaces_failed: std::collections::HashSet<Uuid>,
}

/// AI 도우미 대화 파일의 보존 청소 간격(노드마다 — 보존은 일 단위라 한 시간마다면 넉넉하다)
const AI_SWEEP_EVERY: Duration = Duration::from_secs(3600);

/// 고아 grant·그룹 멤버 정리 간격(지우기 핸들러가 바로 정리하므로 놓친 것만 줍는다)
const GRANT_SWEEP_EVERY: Duration = Duration::from_secs(60);

/// 정리 작업이 할 일. 읽은 revision에서만 쓴다(그사이 바뀌었으면 다음 tick에 다시 본다).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    FailTask {
        id: Uuid,
        revision: u64,
        error: String,
    },
    DeleteSnapshot {
        id: Uuid,
        revision: u64,
    },
    DeleteTask {
        id: Uuid,
        revision: u64,
    },
    DeleteSession {
        id: Uuid,
        revision: u64,
    },
    DeleteCatalog {
        id: Uuid,
        revision: u64,
    },
    /// 만료된 API 토큰(계획 88)
    DeleteToken {
        id: Uuid,
        revision: u64,
    },
    /// 끝난 지 7일 넘은 경보 무음(계획 111-2)
    DeleteSilence {
        id: Uuid,
        revision: u64,
    },
}

/// 지금 할 일을 정하고 `seen`을 고친다. `members`는 Raft 멤버십과 관찰 노드다. 노드 목록에도 멤버십에도
/// 없는 노드를 제거된 것으로 본다(멤버가 되고 노드를 등록하기 전인 노드는 제거된 것이 아니다).
fn decide(
    now: Instant,
    config: &ClusterJanitorConfig,
    nodes: &[Node],
    members: &BTreeSet<Uuid>,
    tasks: &[Task],
    snapshots: &[Snapshot],
    seen: &mut Seen,
) -> Vec<Action> {
    // 다시 온라인이 되었거나 목록에서 빠진 노드는 잊는다.
    seen.offline_since
        .retain(|id, _| nodes.iter().any(|n| n.id == *id && !n.status.online));
    for node in nodes.iter().filter(|n| !n.status.online) {
        seen.offline_since.entry(node.id).or_insert(now);
    }
    let mut actions = vec![];
    for task in tasks.iter().filter(|t| !t.status.state.is_finished()) {
        let node = task.spec.node;
        let error = match nodes.iter().find(|n| n.id == node) {
            None if members.contains(&node) => continue,
            // 제거된 노드는 돌아오지 않으므로 실행 중이던 Task도 끝낸다.
            None => format!("node {node} was removed"),
            // 네트워크만 끊긴 노드는 아직 실행하고 있을 수 있으므로 `running`은 두고, 시작 전인
            // Task만 유예 뒤에 끝낸다.
            Some(_) if task.status.state != TaskState::Pending => continue,
            Some(_) => match seen.offline_since.get(&node) {
                Some(since) if now.duration_since(*since) >= config.offline_grace => {
                    format!("node {node} is offline")
                }
                _ => continue,
            },
        };
        actions.push(Action::FailTask {
            id: task.id,
            revision: task.revision,
            error,
        });
    }
    // API는 스냅샷을 만든 뒤에 Task를 만들므로 그 사이를 고아로 보지 않도록 처음 본 뒤 유예가
    // 지나도 고아일 때 지운다. 그 사이 Task가 보였으면 다시 잰다.
    let orphans: HashMap<Uuid, Instant> = snapshots
        .iter()
        .filter(|s| s.status.phase == SnapshotPhase::Pending)
        .filter(|s| {
            !tasks.iter().any(|t| {
                !t.status.state.is_finished()
                    && (matches!(t.spec.op, TaskOp::SnapshotCreate { snapshot } if snapshot == s.id)
                        // 복제 Task의 임시 스냅샷(계획 157)
                        || crate::tasks::left_snapshot(t) == Some(s.id))
            })
        })
        .map(|s| (s.id, seen.orphans.get(&s.id).copied().unwrap_or(now)))
        .collect();
    for s in snapshots.iter() {
        if orphans
            .get(&s.id)
            .is_some_and(|since| now.duration_since(*since) >= config.orphan_grace)
        {
            actions.push(Action::DeleteSnapshot {
                id: s.id,
                revision: s.revision,
            });
        }
    }
    seen.orphans = orphans;
    actions
}

/// 지울 끝난 Task를 오래된 것부터 최대 `limit`개 고르고 `seen`을 고친다. 만든 지 `task_max_age`가
/// 넘은 것과 `task_max_finished`를 넘는 만큼 오래된 것 중 끝난 것을 처음 본 뒤 `finished_grace`가
/// 지난 것이다. 끝나지 않은 Task는 고르지 않는다.
fn expired_tasks(
    now: SystemTime,
    instant: Instant,
    config: &ClusterJanitorConfig,
    tasks: &[Task],
    seen: &mut Seen,
    limit: usize,
) -> Vec<Action> {
    let mut finished: Vec<(SystemTime, &Task)> = tasks
        .iter()
        .filter(|t| t.status.state.is_finished())
        .map(|t| (created(t.id), t))
        .collect();
    finished.sort_by_key(|(at, t)| (*at, t.id));
    // 지워졌거나 없어진 Task는 잊는다.
    seen.finished = finished
        .iter()
        .map(|(_, t)| (t.id, seen.finished.get(&t.id).copied().unwrap_or(instant)))
        .collect();
    let over = finished.len().saturating_sub(config.task_max_finished);
    let old = finished
        .iter()
        .take_while(|(at, _)| now.duration_since(*at).unwrap_or_default() > config.task_max_age)
        .count();
    let since = |t: &Task| instant.duration_since(seen.finished[&t.id]);
    let settled = |t: &Task| since(t) >= config.finished_grace;
    let replicated = |t: &Task| {
        matches!(&t.spec.op, TaskOp::BackupApiSession { chain: Some(c), .. } if c.starts_with(REPLICA_CHAIN))
            && t.status.state == TaskState::Succeeded
            && since(t) >= REPLICA_SESSION_KEEP
    };
    // 볼륨마다 마지막 디스크 이동은 개수가 넘어도 하루 동안 남긴다: 스토리지 균형(계획 192)이 방금 옮긴 디스크를 알아본다.
    let moved: HashMap<Uuid, Uuid> = finished
        .iter()
        .filter(|(at, t)| {
            matches!(t.spec.op, TaskOp::VolumeMove { .. })
                && now.duration_since(*at).unwrap_or_default() <= DISK_COOLDOWN
        })
        .map(|(_, t)| (t.spec.target, t.id))
        .collect();
    let kept = |t: &Task| moved.get(&t.spec.target) == Some(&t.id);
    finished
        .iter()
        .enumerate()
        .filter(|(i, (_, t))| {
            replicated(t) || ((*i < old || (*i < over && !kept(t))) && settled(t))
        })
        .take(limit)
        .map(|(_, (_, t))| Action::DeleteTask {
            id: t.id,
            revision: t.revision,
        })
        .collect()
}

/// 지울 세션을 최대 `limit`개 고른다: 끝난 것(`expires_at`이 `now`(유닉스 초) 이하), 주인이 없는 것,
/// 만든 뒤 주인의 세션 세대가 바뀐 것. 로그아웃 표시(주인이 nil)는 그것이 끝내려던 메모리 세션이 끝날
/// 때까지(표시 뒤 [`SESSION_TTL`]) 둔다.
fn stale_sessions(now: u64, sessions: &[Session], users: &[User], limit: usize) -> Vec<Action> {
    let epochs: HashMap<Uuid, u64> = users.iter().map(|u| (u.id, u.spec.session_epoch)).collect();
    sessions
        .iter()
        .filter(|s| {
            if s.spec.user == Uuid::nil() {
                return s.spec.expires_at + SESSION_TTL.as_secs() <= now;
            }
            s.spec.expires_at <= now || epochs.get(&s.spec.user) != Some(&s.spec.epoch)
        })
        .take(limit)
        .map(|s| Action::DeleteSession {
            id: s.id,
            revision: s.revision,
        })
        .collect()
}

/// 만료된 API 토큰(계획 88 — `expires_at`이 `now`(유닉스 초) 이하)을 최대 `limit`개. 인증은 만료를 따로 막는다(401
/// `token_expired`) — 지우기는 정리일 뿐이다.
fn expired_tokens(now: u64, tokens: &[ApiToken], limit: usize) -> Vec<Action> {
    tokens
        .iter()
        .filter(|t| t.spec.expired(now))
        // 재사용 표시(계획 122 §3.4)는 경보 대상이라 기한과 관계없이 30일 남긴다.
        .filter(|t| {
            t.spec
                .rotation
                .as_ref()
                .and_then(|r| r.reused_at)
                .is_none_or(|at| now >= at + orbivisor_types::auth::REUSE_KEEP_SECS)
        })
        .take(limit)
        .map(|t| Action::DeleteToken {
            id: t.id,
            revision: t.revision,
        })
        .collect()
}

/// 끝난 지 [`SILENCE_KEEP_MS`]가 넘은 경보 무음(계획 111-2). `now`는 유닉스 ms다.
fn ended_silences(now: i64, silences: &[AlertSilence], limit: usize) -> Vec<Action> {
    silences
        .iter()
        .filter(|s| now - s.spec.ends_at >= SILENCE_KEEP_MS)
        .take(limit)
        .map(|s| Action::DeleteSilence {
            id: s.id,
            revision: s.revision,
        })
        .collect()
}

/// 어느 노드의 `NodeStatus.cpu.catalog`도 아니고 만든 지 [`CATALOG_UNUSED_AGE`]가 넘은 CPU 카탈로그. 만든 시각은
/// UUIDv7 id의 시각이다.
fn unused_catalogs(now: SystemTime, nodes: &[Node], catalogs: &[CpuCatalog]) -> Vec<Action> {
    let used: BTreeSet<&str> = nodes
        .iter()
        .filter_map(|n| n.status.cpu.as_ref())
        .map(|c| c.catalog.as_str())
        .collect();
    catalogs
        .iter()
        .filter(|c| !used.contains(c.name.as_str()))
        .filter(|c| now.duration_since(created(c.id)).unwrap_or_default() > CATALOG_UNUSED_AGE)
        .map(|c| Action::DeleteCatalog {
            id: c.id,
            revision: c.revision,
        })
        .collect()
}

/// 만든 지, 그리고 마지막으로 파일을 받은 지(`received_at`) `receiving_max_age`가 넘은 `receiving` 백업
/// 가운데 지우는 Task가 없는 것
fn stale_receiving<'a>(
    now: SystemTime,
    config: &ClusterJanitorConfig,
    backups: &'a [Backup],
    tasks: &[Task],
) -> Vec<&'a Backup> {
    backups
        .iter()
        .filter(|b| b.status.phase == BackupPhase::Receiving)
        .filter(|b| {
            let received = b.status.received_at.map_or(SystemTime::UNIX_EPOCH, |t| {
                SystemTime::UNIX_EPOCH + Duration::from_secs(t)
            });
            let active = created(b.id).max(received);
            now.duration_since(active).unwrap_or_default() > config.receiving_max_age
        })
        .filter(|b| {
            !tasks.iter().any(|t| {
                !t.status.state.is_finished()
                    && t.spec.op == TaskOp::BackupDelete
                    && t.spec.target == b.id
            })
        })
        .collect()
}

/// UUIDv7 id에 담긴 만든 시각. 시각이 없는 id는 가장 오래된 것으로 본다.
fn created(id: Uuid) -> SystemTime {
    id.get_timestamp().map_or(SystemTime::UNIX_EPOCH, |ts| {
        let (secs, nanos) = ts.to_unix();
        SystemTime::UNIX_EPOCH + Duration::new(secs, nanos)
    })
}

async fn tick(state: &AppState, config: &ClusterJanitorConfig, seen: &mut Seen) {
    let cluster = &state.cluster;
    let members = cluster.members();
    if members.leader != Some(cluster.id()) {
        *seen = Seen::default();
        return;
    }
    // 새 리더는 이전 커밋을 아직 적용하지 않았을 수 있으므로 장벽 뒤에 목록을 읽는다.
    if cluster.read_barrier().await.is_err() {
        return;
    }
    let lists = (|| {
        Ok::<_, ClusterError>((
            cluster.list::<NodeSpec>()?.1,
            cluster.list::<TaskSpec>()?.1,
            cluster.list::<SnapshotSpec>()?.1,
            cluster.list::<BackupSpec>()?.1,
            cluster.list::<SessionSpec>()?.1,
            cluster.list::<UserSpec>()?.1,
            cluster.list::<CpuCatalogSpec>()?.1,
            cluster.list::<ApiTokenSpec>()?.1,
        ))
    })();
    let Ok((nodes, tasks, snapshots, backups, sessions, users, catalogs, tokens)) = lists else {
        return;
    };
    // OVN 전용 CA는 노드가 모두 서로 고정할 때까지만 둔다(계획 79 리뷰 2, 계획 173).
    crate::tasks::sdn::keep_ovn_ca(cluster, &nodes).await;
    // 계량은 모든 노드가 알 때 리더가 한 번 켠다(계획 87 §8.2).
    crate::metering::ensure_enabled(cluster, &nodes).await;
    // 종류 폴더는 모든 노드가 알 때 리더가 공간으로 바꾼다(계획 102-2).
    crate::spaces::upkeep(state, &nodes, &mut seen.spaces_failed).await;
    let ids: BTreeSet<Uuid> = members
        .voters
        .keys()
        .chain(members.learners.keys())
        .chain(members.observers.keys())
        .map(|id| id.0)
        .collect();
    let now = Instant::now();
    // 복구 보류(계획 143-3) 중에는 옛 상태로 Task를 끝내거나(오프라인 노드) 스냅샷·받는 중 백업·받는 쪽 예약을 지우거나 저장소
    // 잠금을 풀지 않는다(백업 뒤 끝난 일일 수 있다). 끝난 Task·세션·토큰 지우기는 한다.
    let held = crate::restore_hold::active(cluster);
    let mut actions = if held {
        Vec::new()
    } else {
        decide(now, config, &nodes, &ids, &tasks, &snapshots, seen)
    };
    actions.extend(expired_tasks(
        SystemTime::now(),
        now,
        config,
        &tasks,
        seen,
        TASK_DELETES_PER_TICK,
    ));
    actions.extend(stale_sessions(
        crate::auth::unix_now(),
        &sessions,
        &users,
        TASK_DELETES_PER_TICK,
    ));
    actions.extend(unused_catalogs(SystemTime::now(), &nodes, &catalogs));
    actions.extend(expired_tokens(
        crate::auth::unix_now(),
        &tokens,
        TASK_DELETES_PER_TICK,
    ));
    if let Ok((_, silences)) = cluster.list::<AlertSilenceSpec>() {
        actions.extend(ended_silences(
            SystemClock.now_ms(),
            &silences,
            TASK_DELETES_PER_TICK,
        ));
    }
    let mut skip_deletes = false;
    for action in actions {
        if skip_deletes && is_delete(&action) {
            continue;
        }
        let result = apply(cluster, &action).await;
        // 그사이 바뀌었으면(실행기가 시작했다 등) 다음 tick에 다시 본다.
        match result {
            Ok(_) => tracing::info!(?action, "janitor"),
            Err(e) if written_anyway(cluster, &action, &e) => {
                tracing::info!(?action, "janitor (reply lost)")
            }
            Err(e) => {
                tracing::info!(?action, error = %e, "janitor action not applied");
                if stops_deletes(&action, &e) {
                    tracing::warn!(error = %e, "janitor: deleting finished tasks again next tick");
                    skip_deletes = true;
                }
                continue;
            }
        }
        if let Action::FailTask { id, error, .. } = action {
            // 실패로 끝낸 Ceph Task가 잡은 자리를 놓는다.
            if tasks.iter().any(|t| t.id == id && t.spec.op.is_ceph()) {
                crate::ceph::release_pending(cluster, id).await;
            }
            record_schedule(state, &tasks, &snapshots, id, error).await;
        }
    }
    // 지운 사용자·대상의 grant와 그룹 멤버(리뷰 2 N4·N5): 지우기 핸들러가 놓친 것(실패·옛 상태)을 줍는다.
    if seen
        .grants_swept
        .is_none_or(|at| now.duration_since(at) >= GRANT_SWEEP_EVERY)
    {
        seen.grants_swept = Some(now);
        let dropped = crate::permissions::drop_orphans(cluster).await;
        crate::scim_sync::upkeep(cluster).await;
        if dropped > 0 {
            tracing::info!(
                dropped,
                "janitor: removed grants and group members of deleted objects"
            );
        }
        if let Err(e) = crate::user_prefs::drop_ownerless(cluster).await {
            tracing::info!(error = %e, "janitor: cannot remove preferences of deleted users");
        }
    }
    // 흐름 관측(계획 89): 상태(NIC 수·노드·끝남)를 60초마다 바뀔 때만 쓰고 끝난 지 7일 지난 것을 지운다.
    crate::flow_watches::upkeep(cluster, &mut seen.flow_watches).await;
    // 흐름 제안(계획 89-6): stale 판정·닫힌 지 30일 지난 것 지우기·결과 없이 끝난 셈 실패로
    crate::flow_suggestions::upkeep(cluster, &mut seen.flow_suggestions).await;
    // 클러스터 사이 옮기기(계획 90-5): 임대가 지난 받는 쪽 예약 되돌리기
    if !held {
        crate::fleet_incoming::upkeep(cluster).await;
    }
    // 클러스터 CPU 기준: 노드·카탈로그·설정이 바뀌었으면 다시 셈해 쓰고 바뀜을 기록한다.
    crate::cpu_baseline::record(state).await;
    if held {
        return;
    }
    // 지우기 Task가 파일이 있는 노드에서 파일과 리소스를 지운다. 만들지 못하면(노드가 오프라인 등) 다음
    // tick에 다시 한다.
    // 죽은 백업·GC Task가 쥔 채 남은 저장소 쓰기 잠금(계획 68 §10.3)을 푼다. 읽은 revision에서만 쓴다.
    release_store_locks(cluster, &backups, &tasks).await;
    for backup in stale_receiving(SystemTime::now(), config, &backups, &tasks) {
        match start_backup_delete(state, backup).await {
            Ok(task) => {
                tracing::info!(backup = %backup.name, task = %task.id, "janitor: deleting a backup that stopped receiving")
            }
            Err(e) => {
                tracing::info!(backup = %backup.name, error = %e.message, "janitor: cannot delete a backup that stopped receiving")
            }
        }
    }
}

/// 저장소마다 [`crate::tasks::backup_store::stale_locks`]가 고른 남은 잠금을 푼다. 그사이 바뀌었으면 다음 tick에 다시
/// 본다.
async fn release_store_locks(cluster: &Cluster, backups: &[Backup], tasks: &[Task]) {
    let Ok((_, stores)) = cluster.list::<BackupStoreSpec>() else {
        return;
    };
    for store in stores {
        let Some(status) =
            crate::tasks::backup_store::stale_locks(&store, backups, tasks, crate::backups::now())
        else {
            continue;
        };
        match cluster
            .update_status_checked::<BackupStoreSpec>(store.id, store.revision, &status)
            .await
        {
            Ok(_) => {
                tracing::info!(store = %store.name, "janitor: released stale backup store locks")
            }
            Err(e) => {
                tracing::info!(store = %store.name, error = %e, "janitor: cannot release backup store locks yet")
            }
        }
    }
}

/// 노드가 오프라인이거나 제거되어 끝낸 Task의 원인 코드(계획 77-2 — `decide`의 두 오류). 노드 이름은 지금 목록에서
fn offline_failure(cluster: &Cluster, node: Uuid, error: &str) -> Option<TaskFailure> {
    let code = if error.ends_with(" is offline") {
        code::NODE_OFFLINE
    } else if error.ends_with(" was removed") {
        code::NODE_REMOVED
    } else {
        return None;
    };
    Some(TaskFailure::new(code).param("node", crate::tasks::failure::node_name(cluster, node)))
}

/// 할 일을 읽은 revision에서만 쓴다.
async fn apply(cluster: &Cluster, action: &Action) -> Result<u64, ClusterError> {
    match action {
        Action::FailTask {
            id,
            revision,
            error,
        } => {
            // 시작 시각은 잇는다(계획 77 — 읽은 것과 revision이 다르면 어차피 쓰기가 거절된다).
            let prev = cluster.get::<TaskSpec>(*id).ok().flatten();
            let failure = prev
                .as_ref()
                .and_then(|t| offline_failure(cluster, t.spec.node, error));
            let status = TaskStatus::finished(
                TaskState::Failed,
                Some(error.clone()),
                prev.as_ref().map(|t| &t.status),
            )
            .with_failure(failure);
            cluster
                .update_status_checked::<TaskSpec>(*id, *revision, &status)
                .await
        }
        Action::DeleteSnapshot { id, revision } => {
            cluster.delete::<SnapshotSpec>(*id, Some(*revision)).await
        }
        Action::DeleteTask { id, revision } => {
            cluster.delete::<TaskSpec>(*id, Some(*revision)).await
        }
        Action::DeleteSession { id, revision } => {
            cluster.delete::<SessionSpec>(*id, Some(*revision)).await
        }
        Action::DeleteCatalog { id, revision } => {
            cluster.delete::<CpuCatalogSpec>(*id, Some(*revision)).await
        }
        Action::DeleteToken { id, revision } => {
            cluster.delete::<ApiTokenSpec>(*id, Some(*revision)).await
        }
        Action::DeleteSilence { id, revision } => {
            cluster
                .delete::<AlertSilenceSpec>(*id, Some(*revision))
                .await
        }
    }
}

/// 끝난 Task·세션 지우기가 거부(그사이 바뀜·없어짐)가 아닌 오류(시간 초과, 리더 아님 등)로 실패했으면
/// 클러스터가 쓰기를 받지 못하는 것이므로 이 tick의 남은 지우기는 건너뛴다(한 tick에 최대
/// `TASK_DELETES_PER_TICK`번 기다리지 않게).
fn stops_deletes(action: &Action, err: &ClusterError) -> bool {
    is_delete(action) && !matches!(err, ClusterError::Rejected(_))
}

/// 많이 몰릴 수 있는 지우기(끝난 Task, 세션)
fn is_delete(action: &Action) -> bool {
    matches!(
        action,
        Action::DeleteTask { .. }
            | Action::DeleteSession { .. }
            | Action::DeleteToken { .. }
            | Action::DeleteSilence { .. }
    )
}

/// 실패 쓰기가 `RevisionMismatch`로 거부됐어도 앞선 시도의 응답만 잃은 자기 쓰기일 수 있다(전달
/// 재시도). Task를 다시 읽어 이 오류로 실패해 있으면 쓰인 것으로 본다.
fn written_anyway(cluster: &Cluster, action: &Action, err: &ClusterError) -> bool {
    let (
        Action::FailTask { id, error, .. },
        ClusterError::Rejected(Rejection::RevisionMismatch { .. }),
    ) = (action, err)
    else {
        return false;
    };
    cluster
        .get::<TaskSpec>(*id)
        .ok()
        .flatten()
        .is_some_and(|t| {
            t.status.state == TaskState::Failed && t.status.error.as_deref() == Some(error)
        })
}

/// 실패로 끝낸 Task가 예약 스냅샷의 만들기나 예약 정리의 삭제면 실행기처럼 VM에 남긴다.
async fn record_schedule(
    state: &AppState,
    tasks: &[Task],
    snapshots: &[Snapshot],
    id: Uuid,
    error: String,
) {
    let Some(task) = tasks.iter().find(|t| t.id == id) else {
        return;
    };
    let find = |s: Uuid| snapshots.iter().find(|x| x.id == s).cloned();
    let Some(vm) = recorded_vm(&task.spec, find) else {
        return;
    };
    if let Err(e) = set_schedule_error(&state.cluster, vm, Some(task_failed(error))).await {
        tracing::warn!(vm = %vm, error = %e, "cannot record schedule error");
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::node::NodeStatus;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::snapshot::SnapshotStatus;
    use orbivisor_types::vm::{CpuSpec, MachineType, PowerState, VmSpec};

    use super::*;

    const GRACE: Duration = Duration::from_secs(60);
    const ORPHAN_GRACE: Duration = Duration::from_secs(30);
    const FINISHED_GRACE: Duration = Duration::from_secs(600);
    const CONFIG: ClusterJanitorConfig = ClusterJanitorConfig {
        tick: Duration::from_secs(10),
        offline_grace: GRACE,
        orphan_grace: ORPHAN_GRACE,
        task_max_age: Duration::from_secs(7 * 24 * 3600),
        task_max_finished: 1000,
        finished_grace: FINISHED_GRACE,
        receiving_max_age: Duration::from_secs(24 * 3600),
    };

    fn node(online: bool) -> Node {
        let mut n: Node = Resource::new(
            "n",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h:1".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        n.status = NodeStatus {
            online,
            ..Default::default()
        };
        n
    }

    fn task(op: TaskOp, node: Uuid, state: TaskState) -> Task {
        let mut t: Task = Resource::new(
            "",
            TaskSpec {
                op,
                target: Uuid::now_v7(),
                node,
            },
        );
        t.revision = 7;
        t.status = TaskStatus {
            state,
            error: None,
            progress: None,
            ..Default::default()
        };
        t
    }

    fn pending_snapshot() -> Snapshot {
        let mut s: Snapshot = Resource::new(
            "",
            SnapshotSpec {
                vm: Uuid::now_v7(),
                name: "s".into(),
                parent: None,
                memory: false,
                description: String::new(),
                scheduled: false,
                vm_spec: VmSpec {
                    encryption: None,
                    guest_os: None,
                    scsi_controller: false,
                    hugepages: None,
                    numa: None,
                    cpu: CpuSpec {
                        emulator: None,
                        policy: Default::default(),
                        thread_policy: None,
                        flags: Vec::new(),
                        sockets: 1,
                        cores: 1,
                        model: Default::default(),
                        max_vcpus: None,
                    },
                    memory_mib: 256,
                    firmware: Default::default(),
                    machine: MachineType::Virt,
                    disks: vec![],
                    nics: vec![],
                    power: PowerState::Stopped,
                    restart: Default::default(),
                    node: None,
                    snapshot_schedule: None,
                    ha: None,
                    placement: None,
                    max_memory_mib: None,
                    replication: Vec::new(),
                    cdroms: vec![],
                    cloud_init: None,
                    template: false,
                    tpm: false,
                    secure_boot: false,
                    guest_agent: None,
                    folder: None,
                    gpu_guest_metrics: false,
                    usb: vec![],
                    shares: vec![],
                    memory_guarantee_mib: None,
                    gpu_policy: None,
                    gpus: vec![],
                    hardened: false,
                    confidential: None,
                    container: None,
                    ft: None,
                    appliance: None,
                },
                hardware: None,
            },
        );
        s.revision = 3;
        s.status = SnapshotStatus::default();
        s
    }

    fn fail(t: &Task, error: String) -> Action {
        Action::FailTask {
            id: t.id,
            revision: t.revision,
            error,
        }
    }

    #[test]
    fn pending_tasks_of_an_offline_node_fail_after_the_grace() {
        let (up, down) = (node(true), node(false));
        let nodes = [up.clone(), down.clone()];
        let members = BTreeSet::from([up.id, down.id]);
        let pending = task(TaskOp::VmStart, down.id, TaskState::Pending);
        let running = task(TaskOp::VmStop, down.id, TaskState::Running);
        let done = task(TaskOp::VmStart, down.id, TaskState::Failed);
        let elsewhere = task(TaskOp::VmStart, up.id, TaskState::Pending);
        let tasks = [pending.clone(), running, done, elsewhere];
        let mut seen = Seen::default();
        let t0 = Instant::now();
        let mut at = |now| decide(now, &CONFIG, &nodes, &members, &tasks, &[], &mut seen);
        // 처음 오프라인으로 본 시각에서 유예를 잰다.
        assert_eq!(at(t0), vec![]);
        assert_eq!(at(t0 + GRACE - Duration::from_secs(1)), vec![]);
        // `running`은 건드리지 않는다.
        let error = format!("node {} is offline", down.id);
        assert_eq!(at(t0 + GRACE), vec![fail(&pending, error)]);
    }

    #[test]
    fn coming_back_online_restarts_the_grace() {
        let mut n = node(false);
        let members = BTreeSet::from([n.id]);
        let pending = task(TaskOp::VmStart, n.id, TaskState::Pending);
        let tasks = std::slice::from_ref(&pending);
        let mut seen = Seen::default();
        let t0 = Instant::now();
        let half = GRACE / 2;
        assert_eq!(
            decide(
                t0,
                &CONFIG,
                std::slice::from_ref(&n),
                &members,
                tasks,
                &[],
                &mut seen
            ),
            vec![]
        );
        n.status.online = true;
        let nodes = std::slice::from_ref(&n);
        assert_eq!(
            decide(t0 + half, &CONFIG, nodes, &members, tasks, &[], &mut seen),
            vec![]
        );
        assert!(seen.offline_since.is_empty());
        // 다시 오프라인이 된 때부터 잰다.
        n.status.online = false;
        let nodes = std::slice::from_ref(&n);
        assert_eq!(
            decide(t0 + GRACE, &CONFIG, nodes, &members, tasks, &[], &mut seen),
            vec![]
        );
        assert_eq!(
            decide(
                t0 + GRACE + half,
                &CONFIG,
                nodes,
                &members,
                tasks,
                &[],
                &mut seen
            ),
            vec![]
        );
        assert_eq!(
            decide(
                t0 + 2 * GRACE,
                &CONFIG,
                nodes,
                &members,
                tasks,
                &[],
                &mut seen
            )
            .len(),
            1
        );
    }

    #[test]
    fn unfinished_tasks_of_a_removed_node_fail_at_once() {
        let up = node(true);
        let gone = Uuid::now_v7();
        let pending = task(TaskOp::VmStart, gone, TaskState::Pending);
        let running = task(TaskOp::VmStop, gone, TaskState::Running);
        let done = task(TaskOp::VmStop, gone, TaskState::Succeeded);
        let tasks = [pending.clone(), running.clone(), done];
        let error = format!("node {gone} was removed");
        let mut seen = Seen::default();
        assert_eq!(
            decide(
                Instant::now(),
                &CONFIG,
                std::slice::from_ref(&up),
                &BTreeSet::from([up.id]),
                &tasks,
                &[],
                &mut seen
            ),
            vec![fail(&pending, error.clone()), fail(&running, error)]
        );
        // 멤버십에 있으면 아직 노드를 등록하지 않은 새 노드다.
        assert_eq!(
            decide(
                Instant::now(),
                &CONFIG,
                std::slice::from_ref(&up),
                &BTreeSet::from([up.id, gone]),
                &tasks,
                &[],
                &mut seen
            ),
            vec![]
        );
    }

    #[test]
    fn pending_snapshots_without_a_create_task_go_after_the_orphan_grace() {
        let up = node(true);
        let nodes = std::slice::from_ref(&up);
        let members = BTreeSet::from([up.id]);
        let (orphan, busy, mut ready) =
            (pending_snapshot(), pending_snapshot(), pending_snapshot());
        ready.status.phase = SnapshotPhase::Ready;
        let create =
            |s: &Snapshot, state| task(TaskOp::SnapshotCreate { snapshot: s.id }, up.id, state);
        // 복제 Task가 레이블에 적어 둔 임시 스냅샷(계획 157)
        let cloning = pending_snapshot();
        let mut clone = task(TaskOp::VolumeDelete, up.id, TaskState::Running);
        clone.labels.insert(
            orbivisor_types::task::CLONE_SNAPSHOT_LABEL.into(),
            cloning.id.to_string(),
        );
        // 끝난 만들기 Task는 세지 않는다.
        let tasks = [
            create(&busy, TaskState::Running),
            create(&orphan, TaskState::Failed),
            clone,
        ];
        let snapshots = [orphan.clone(), busy, ready, cloning];
        let mut seen = Seen::default();
        let t0 = Instant::now();
        let mut at = |now| decide(now, &CONFIG, nodes, &members, &tasks, &snapshots, &mut seen);
        // tick이 짧아도 처음 본 뒤 유예가 지나기 전에는 지우지 않는다.
        for ms in (0..ORPHAN_GRACE.as_millis() as u64).step_by(100) {
            assert_eq!(at(t0 + Duration::from_millis(ms)), vec![], "{ms}ms");
        }
        let delete = Action::DeleteSnapshot {
            id: orphan.id,
            revision: orphan.revision,
        };
        assert_eq!(at(t0 + ORPHAN_GRACE), vec![delete]);

        // 고아로 보인 뒤 Task가 보이면 지우지 않고, 다시 고아가 된 때부터 잰다.
        let mut seen = Seen::default();
        let snapshots = std::slice::from_ref(&orphan);
        let started = [create(&orphan, TaskState::Pending)];
        let mut at = |now, tasks: &[Task]| {
            decide(now, &CONFIG, nodes, &members, tasks, snapshots, &mut seen)
        };
        assert_eq!(at(t0, &[]), vec![]);
        assert_eq!(at(t0 + ORPHAN_GRACE, &started), vec![]);
        assert_eq!(at(t0 + ORPHAN_GRACE, &[]), vec![]);
        assert_eq!(
            at(t0 + 2 * ORPHAN_GRACE - Duration::from_secs(1), &[]),
            vec![]
        );
        assert_eq!(at(t0 + 2 * ORPHAN_GRACE, &[]).len(), 1);
    }

    /// `ago` 전에 만든 끝난(`state`) Task
    fn task_made(now: SystemTime, ago: Duration, state: TaskState) -> Task {
        let at = (now - ago).duration_since(SystemTime::UNIX_EPOCH).unwrap();
        let mut t = task(TaskOp::VmStart, Uuid::now_v7(), state);
        t.id = Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            at.as_secs(),
            at.subsec_nanos(),
        ));
        t
    }

    fn delete(t: &Task) -> Action {
        Action::DeleteTask {
            id: t.id,
            revision: t.revision,
        }
    }

    /// 끝난 것을 처음 본 뒤 `finished_grace`가 지난 리더가 고르는 것
    fn expired(
        now: SystemTime,
        config: &ClusterJanitorConfig,
        tasks: &[Task],
        limit: usize,
    ) -> Vec<Action> {
        let t0 = Instant::now();
        let mut seen = Seen::default();
        expired_tasks(now, t0, config, tasks, &mut seen, limit);
        let later = t0 + config.finished_grace;
        expired_tasks(now, later, config, tasks, &mut seen, limit)
    }

    #[test]
    fn just_finished_tasks_over_the_max_count_stay_for_the_grace() {
        let now = SystemTime::now();
        let config = ClusterJanitorConfig {
            task_max_finished: 1,
            ..CONFIG
        };
        let min = Duration::from_secs(60);
        let day = Duration::from_secs(24 * 3600);
        let older = task_made(now, 2 * min, TaskState::Succeeded);
        let newer = task_made(now, min, TaskState::Succeeded);
        let mut seen = Seen::default();
        let t0 = Instant::now();
        let mut at =
            |instant, tasks: &[Task]| expired_tasks(now, instant, &config, tasks, &mut seen, 200);
        // 막 끝난 것으로 보인 Task는 개수가 넘어도 남는다.
        let tasks = [older.clone(), newer.clone()];
        assert_eq!(at(t0, &tasks), vec![]);
        assert_eq!(
            at(t0 + FINISHED_GRACE - Duration::from_secs(1), &tasks),
            vec![]
        );
        assert_eq!(at(t0 + FINISHED_GRACE, &tasks), vec![delete(&older)]);
        // 지워진 Task는 잊고, 새로 끝난 Task는 처음 본 때부터 잰다.
        let newest = task_made(now, Duration::ZERO, TaskState::Failed);
        let tasks = [newer.clone(), newest];
        assert_eq!(at(t0 + FINISHED_GRACE, &tasks), vec![delete(&newer)]);
        // 기간 기준도 끝난 것을 처음 본 뒤 유예를 기다린다(오래 꺼져 있던 노드의 Task가 늦게 실패한 경우).
        let old = task_made(now, 8 * day, TaskState::Failed);
        let tasks = std::slice::from_ref(&old);
        assert_eq!(at(t0 + FINISHED_GRACE, tasks), vec![]);
        assert_eq!(
            at(t0 + 2 * FINISHED_GRACE - Duration::from_secs(1), tasks),
            vec![]
        );
        assert_eq!(at(t0 + 2 * FINISHED_GRACE, tasks), vec![delete(&old)]);
        assert!(seen.finished.contains_key(&old.id));
        assert!(!seen.finished.contains_key(&older.id));
    }

    #[test]
    fn finished_replica_sessions_go_after_a_minute() {
        let now = SystemTime::now();
        let session = |chain: Option<&str>, state| {
            let mut t = task_made(now, Duration::from_secs(5), state);
            t.spec.op = TaskOp::BackupApiSession {
                mode: orbivisor_types::backup_api::SessionMode::Read,
                since: None,
                quiesce: false,
                lease_s: 600,
                ticket_sha256: String::new(),
                chain: chain.map(Into::into),
                firmware: false,
            };
            t
        };
        let done = session(Some("dr-1f0c2a9b7d3e"), TaskState::Succeeded);
        let tasks = [
            done.clone(),
            session(Some("dr-1f0c2a9b7d3e"), TaskState::Failed),
            session(Some("dr-1f0c2a9b7d3e"), TaskState::Running),
            session(Some("nightly"), TaskState::Succeeded),
            session(None, TaskState::Succeeded),
        ];
        let mut seen = Seen::default();
        let t0 = Instant::now();
        let mut at = |secs| {
            let instant = t0 + Duration::from_secs(secs);
            expired_tasks(now, instant, &CONFIG, &tasks, &mut seen, 200)
        };
        assert_eq!(at(0), vec![]);
        assert_eq!(at(59), vec![]);
        assert_eq!(at(60), vec![delete(&done)]);
    }

    /// 볼륨마다 마지막 디스크 이동은 개수가 넘어도 하루 동안 남는다(스토리지 균형이 방금 옮긴 디스크를 알아본다 — 계획 192).
    #[test]
    fn the_last_disk_move_of_a_volume_stays_for_a_day() {
        let now = SystemTime::now();
        let config = ClusterJanitorConfig {
            task_max_finished: 1,
            ..CONFIG
        };
        let hour = Duration::from_secs(3600);
        let volume = Uuid::now_v7();
        let moved = |ago| {
            let mut t = task_made(now, ago, TaskState::Succeeded);
            t.spec.target = volume;
            t.spec.op = TaskOp::VolumeMove { pool: "b".into() };
            t
        };
        let (old, last) = (moved(3 * hour), moved(2 * hour));
        let newest = task_made(now, hour, TaskState::Succeeded);
        let tasks = [old.clone(), last, newest.clone()];
        assert_eq!(expired(now, &config, &tasks, 200), vec![delete(&old)]);
        let stale = moved(25 * hour);
        let tasks = [stale.clone(), newest];
        assert_eq!(expired(now, &config, &tasks, 200), vec![delete(&stale)]);
    }

    #[test]
    fn finished_tasks_older_than_the_max_age_go() {
        let now = SystemTime::now();
        let day = Duration::from_secs(24 * 3600);
        let old_ok = task_made(now, 8 * day, TaskState::Succeeded);
        let old_failed = task_made(now, 9 * day, TaskState::Failed);
        let young = task_made(now, 6 * day, TaskState::Succeeded);
        // 끝나지 않은 Task는 오래됐어도 남긴다.
        let old_pending = task_made(now, 30 * day, TaskState::Pending);
        let old_running = task_made(now, 30 * day, TaskState::Running);
        let tasks = [
            old_ok.clone(),
            young,
            old_pending,
            old_failed.clone(),
            old_running,
        ];
        // 오래된 것부터 고른다.
        assert_eq!(
            expired(now, &CONFIG, &tasks, 200),
            vec![delete(&old_failed), delete(&old_ok)]
        );
    }

    #[test]
    fn finished_tasks_over_the_max_count_go_oldest_first() {
        let now = SystemTime::now();
        let config = ClusterJanitorConfig {
            task_max_finished: 2,
            ..CONFIG
        };
        let min = Duration::from_secs(60);
        let finished: Vec<Task> = (1..=4)
            .map(|i| task_made(now, i * min, TaskState::Succeeded))
            .collect();
        let pending = task_made(now, 10 * min, TaskState::Pending);
        let mut tasks = finished.clone();
        tasks.push(pending);
        // 끝나지 않은 Task는 세지 않는다.
        assert_eq!(
            expired(now, &config, &tasks, 200),
            vec![delete(&finished[3]), delete(&finished[2])]
        );
        assert_eq!(expired(now, &config, &tasks[2..], 200), vec![]);
    }

    #[test]
    fn a_task_exactly_at_the_max_age_stays_and_ties_go_by_id() {
        let now = SystemTime::now();
        // id의 시각은 밀리초까지다.
        let now = SystemTime::UNIX_EPOCH
            + Duration::from_millis(
                now.duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64,
            );
        let at_limit = task_made(now, CONFIG.task_max_age, TaskState::Succeeded);
        assert_eq!(expired(now, &CONFIG, &[at_limit], 200), vec![]);

        // 만든 시각이 같으면 id가 작은 것을 먼저 지운다.
        let config = ClusterJanitorConfig {
            task_max_finished: 1,
            ..CONFIG
        };
        let min = Duration::from_secs(60);
        let mut tied = [
            task_made(now, min, TaskState::Succeeded),
            task_made(now, min, TaskState::Failed),
        ];
        assert_ne!(tied[0].id, tied[1].id);
        tied.sort_by_key(|t| std::cmp::Reverse(t.id));
        assert_eq!(expired(now, &config, &tied, 200), vec![delete(&tied[1])]);
    }

    #[test]
    fn deletes_per_tick_are_capped() {
        let now = SystemTime::now();
        let day = Duration::from_secs(24 * 3600);
        let tasks: Vec<Task> = (0..5)
            .map(|i| task_made(now, (10 + i) * day, TaskState::Failed))
            .collect();
        // 상한까지 오래된 것부터 고르고 나머지는 다음 tick에 고른다.
        assert_eq!(
            expired(now, &CONFIG, &tasks, 2),
            vec![delete(&tasks[4]), delete(&tasks[3])]
        );
        assert_eq!(expired(now, &CONFIG, &tasks[..3], 2).len(), 2);
        assert_eq!(expired(now, &CONFIG, &tasks[..1], 2).len(), 1);
    }

    #[test]
    fn a_task_delete_that_cannot_be_written_stops_the_rest_of_the_deletes() {
        let t = task(TaskOp::VmStart, Uuid::now_v7(), TaskState::Succeeded);
        let rejected = || {
            ClusterError::Rejected(Rejection::RevisionMismatch {
                expected: 1,
                actual: 2,
            })
        };
        let not_leader = || ClusterError::NotLeader {
            leader_id: None,
            leader_addr: None,
        };
        // 쓰기를 받지 못하면 남은 지우기를 다음 tick으로 미룬다.
        for err in [
            ClusterError::Timeout,
            ClusterError::Unreachable("x".into()),
            not_leader(),
        ] {
            assert!(stops_deletes(&delete(&t), &err), "{err:?}");
        }
        // 그 Task만 바뀌었거나 없어진 것이면 다음 것을 지운다.
        assert!(!stops_deletes(&delete(&t), &rejected()));
        // 다른 동작의 실패는 지우기를 막지 않는다.
        assert!(!stops_deletes(
            &fail(&t, "x".into()),
            &ClusterError::Timeout
        ));
    }

    /// 노드 하나짜리 클러스터
    async fn one_node_cluster(dir: &std::path::Path) -> Cluster {
        use orbivisor_cluster::ClusterConfig;
        use orbivisor_cluster::memnet::MemRouter;
        use orbivisor_cluster::types::{NodeId, OrbNode};

        let router = MemRouter::default();
        let id = NodeId(Uuid::now_v7());
        let cluster = Cluster::open(ClusterConfig::new(id, dir), router.network(id))
            .await
            .unwrap();
        router.register(id, &cluster);
        cluster
            .initialize(std::collections::BTreeMap::from([(
                id,
                OrbNode::single(id.to_string()),
            )]))
            .await
            .unwrap();
        cluster
            .raft()
            .unwrap()
            .wait(Some(Duration::from_secs(10)))
            .metrics(|m| m.state == openraft::ServerState::Leader, "leader")
            .await
            .unwrap();
        cluster
    }

    #[tokio::test]
    async fn failing_a_task_the_executor_started_meanwhile_is_rejected() {
        let dir = tempfile::TempDir::new().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let mut t = task(TaskOp::VmStart, Uuid::now_v7(), TaskState::Pending);
        t.revision = cluster.create(&t).await.unwrap();
        // 정리 작업이 `pending`으로 읽은 뒤 실행기가 먼저 시작했다.
        let action = fail(&t, "node x is offline".into());
        let running = TaskStatus {
            state: TaskState::Running,
            error: None,
            progress: None,
            ..Default::default()
        };
        cluster
            .update_status_checked::<TaskSpec>(t.id, t.revision, &running)
            .await
            .unwrap();
        let err = apply(&cluster, &action).await.unwrap_err();
        assert!(
            matches!(
                err,
                ClusterError::Rejected(Rejection::RevisionMismatch { .. })
            ),
            "{err:?}"
        );
        let got = cluster.get::<TaskSpec>(t.id).unwrap().unwrap();
        assert_eq!(got.status, running);
    }

    #[tokio::test]
    async fn a_rejected_failure_that_was_already_written_counts_as_written() {
        let dir = tempfile::TempDir::new().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let mut t = task(TaskOp::VmStart, Uuid::now_v7(), TaskState::Pending);
        t.revision = cluster.create(&t).await.unwrap();
        let action = fail(&t, "node x is offline".into());
        apply(&cluster, &action).await.unwrap();
        // 응답만 잃고 다시 보낸 쓰기는 거부되지만 Task는 이 오류로 실패해 있다.
        let err = apply(&cluster, &action).await.unwrap_err();
        assert!(written_anyway(&cluster, &action, &err), "{err:?}");
        // 다른 오류로 실패해 있으면 다른 쪽이 쓴 것이다.
        let other = fail(&t, "node x was removed".into());
        let err = apply(&cluster, &other).await.unwrap_err();
        assert!(!written_anyway(&cluster, &other, &err), "{err:?}");
    }

    /// `ago` 전에 만든 `phase` 백업
    fn backup_made(now: SystemTime, ago: Duration, phase: BackupPhase) -> Backup {
        let at = (now - ago).duration_since(SystemTime::UNIX_EPOCH).unwrap();
        let spec: BackupSpec = serde_json::from_value(serde_json::json!({
            "vm": Uuid::now_v7(),
            "vm_name": "web",
            "pool": "dr",
            "vm_spec": { "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt" }
        }))
        .unwrap();
        let mut b: Backup = Resource::new("b", spec);
        b.id = Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            at.as_secs(),
            at.subsec_nanos(),
        ));
        b.status.phase = phase;
        b
    }

    #[test]
    fn backups_receiving_for_too_long_are_deleted_once() {
        let now = SystemTime::now();
        let day = Duration::from_secs(24 * 3600);
        let hour = Duration::from_secs(3600);
        let stale = backup_made(now, day + hour, BackupPhase::Receiving);
        let fresh = backup_made(now, day - hour, BackupPhase::Receiving);
        let ready = backup_made(now, 2 * day, BackupPhase::Ready);
        let deleting = backup_made(now, 2 * day, BackupPhase::Receiving);
        // 오래전에 만들었어도 마지막으로 파일을 받은 지 하루가 안 됐으면 남긴다.
        let mut active = backup_made(now, 2 * day, BackupPhase::Receiving);
        let recent = (now - hour).duration_since(SystemTime::UNIX_EPOCH).unwrap();
        active.status.received_at = Some(recent.as_secs());
        let mut idle = backup_made(now, 3 * day, BackupPhase::Receiving);
        let old = (now - day - hour)
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap();
        idle.status.received_at = Some(old.as_secs());
        let mut task = task(TaskOp::BackupDelete, Uuid::now_v7(), TaskState::Running);
        task.spec.target = deleting.id;
        // 끝난 지우기 Task는 지우는 중이 아니다.
        let mut done = task.clone();
        done.spec.target = stale.id;
        done.status.state = TaskState::Failed;
        let backups = [stale.clone(), fresh, ready, deleting, active, idle.clone()];
        let got = stale_receiving(now, &CONFIG, &backups, &[task, done]);
        let ids: Vec<Uuid> = got.iter().map(|b| b.id).collect();
        assert_eq!(ids, [stale.id, idle.id]);
    }

    fn user(epoch: u64) -> User {
        Resource::new(
            "u",
            UserSpec {
                password_hash: "h".into(),
                role: orbivisor_types::auth::Role::Viewer,
                session_epoch: epoch,
                realm: None,
                subject: None,
                external_groups: vec![],
                password: Default::default(),
                scim: None,
            },
        )
    }

    fn session(user: Uuid, epoch: u64, expires_at: u64) -> Session {
        let mut s: Session = Resource::new(
            "h",
            SessionSpec {
                user,
                epoch,
                expires_at,
                pending: None,
            },
        );
        s.revision = 5;
        s
    }

    #[test]
    fn expired_orphaned_and_old_epoch_sessions_go() {
        let alice = user(2);
        let live = session(alice.id, 2, 101);
        let expired = session(alice.id, 2, 100);
        let old_epoch = session(alice.id, 1, 200);
        let orphan = session(Uuid::now_v7(), 0, 200);
        let sessions = [live, expired.clone(), old_epoch.clone(), orphan.clone()];
        let users = [alice];
        let del = |s: &Session| Action::DeleteSession {
            id: s.id,
            revision: 5,
        };
        assert_eq!(
            stale_sessions(100, &sessions, &users, 200),
            vec![del(&expired), del(&old_epoch), del(&orphan)]
        );
        assert_eq!(
            stale_sessions(100, &sessions, &users, 1),
            vec![del(&expired)]
        );
    }

    /// 계획 88: 만료된 토큰만 지운다(만료 없음·아직은 그대로).
    #[test]
    fn expired_tokens_go() {
        let token = |expires_at| ApiToken {
            revision: 3,
            ..orbivisor_types::resource::Resource::new(
                "t",
                ApiTokenSpec {
                    user: Uuid::now_v7(),
                    secret_hash: String::new(),
                    scope: None,
                    expires_at,
                    rotation: None,
                },
            )
        };
        let (never, later, gone) = (token(None), token(Some(101)), token(Some(100)));
        assert_eq!(
            expired_tokens(100, &[never, later, gone.clone()], 200),
            vec![Action::DeleteToken {
                id: gone.id,
                revision: 3
            }]
        );
    }

    /// 로그아웃 표시(주인 nil, 표시한 때에 끝남)는 그 뒤 세션 수명이 지나야 지운다.
    #[test]
    fn logout_marks_stay_for_a_session_lifetime() {
        let ttl = SESSION_TTL.as_secs();
        let mark = session(Uuid::nil(), 0, 100);
        let sessions = [mark.clone()];
        assert!(stale_sessions(100 + ttl - 1, &sessions, &[], 200).is_empty());
        assert_eq!(
            stale_sessions(100 + ttl, &sessions, &[], 200),
            vec![Action::DeleteSession {
                id: mark.id,
                revision: 5
            }]
        );
    }

    fn catalog_made(now: SystemTime, ago: Duration, name: &str) -> CpuCatalog {
        let at = (now - ago).duration_since(SystemTime::UNIX_EPOCH).unwrap();
        let mut c: CpuCatalog = Resource::new(name, orbivisor_driver::mock_cpu_probe().catalog);
        c.id = Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            at.as_secs(),
            at.subsec_nanos(),
        ));
        c.revision = 3;
        c
    }

    /// 어느 노드도 가리키지 않고 1시간이 넘은 CPU 카탈로그만 지운다(계획 63 §7).
    #[test]
    fn unused_cpu_catalogs_go_after_an_hour() {
        let now = SystemTime::now();
        let old = Duration::from_secs(3601);
        let used = catalog_made(now, old, "used");
        let unused = catalog_made(now, old, "unused");
        let fresh = catalog_made(now, Duration::from_secs(60), "fresh");
        let mut n = node(true);
        n.status.cpu = Some(orbivisor_types::cpu::NodeCpu {
            catalog: "used".into(),
            ..Default::default()
        });
        // 카탈로그가 없는 노드(옛 노드·위트니스)는 아무것도 가리키지 않는다.
        let nodes = [n, node(false)];
        assert_eq!(
            unused_catalogs(now, &nodes, &[used, unused.clone(), fresh.clone()]),
            vec![Action::DeleteCatalog {
                id: unused.id,
                revision: 3
            }]
        );
        assert_eq!(unused_catalogs(now, &[], &[fresh]), vec![]);
    }

    /// 계획 111-2: 끝난 지 7일 넘은 무음만 지운다.
    #[test]
    fn ended_silences_are_deleted_after_a_week() {
        use orbivisor_types::alert::silence::AlertSilenceSpec;
        use orbivisor_types::resource::Resource;
        let silence = |name: &str, ends_at: i64| {
            Resource::new(
                name,
                AlertSilenceSpec {
                    rules: vec![],
                    subject_kind: None,
                    subjects: vec![],
                    nodes: vec![],
                    starts_at: 0,
                    ends_at,
                    comment: "x".into(),
                },
            )
        };
        let now = 100 * 86_400_000;
        let all = vec![
            silence("active", now + 1),
            silence("ended-yesterday", now - 86_400_000),
            silence("ended-long-ago", now - SILENCE_KEEP_MS),
        ];
        let actions = ended_silences(now, &all, 10);
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], Action::DeleteSilence { id, .. } if id == all[2].id));
    }
}
