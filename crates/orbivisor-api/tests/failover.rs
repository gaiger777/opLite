//! 노드 2대 자동 넘겨받기(계획 142): 대기 노드가 답하지 않는 주 노드의 전원을 끄고 확인한 뒤에만 올라감 표시를 쓰고
//! 다시 시작하며, 펜싱이 없으면 올라가지 않고 손으로 올리기를 받는다. 붙잡힌 주 노드는 상대가 따르면 선거를 켠다.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_api::audit::AuditLog;
use orbivisor_api::failover::{AskError, Failover, FailoverTiming, PeerAsk, PromoteRefusal};
use orbivisor_api::power_fence::PowerFence;
use orbivisor_cluster::memnet::MemRouter;
use orbivisor_cluster::twonode::{PROMOTE_FILE, PromoteMark, REJOIN_FILE};
use orbivisor_cluster::types::{FailoverView, NodeId, OrbNode};
use orbivisor_cluster::{Cluster, ClusterConfig};
use orbivisor_types::failover::{FailoverProblem, FailoverRole};
use orbivisor_types::fence::{CommandFence, FenceMethod, NodeFenceSpec, Power};
use orbivisor_types::node::{Fencing, Node, NodeHa, NodeSpec};
use orbivisor_types::resource::Resource;
use tempfile::TempDir;

fn id(n: u64) -> NodeId {
    NodeId::from(n)
}

fn raft(elect: bool) -> openraft::Config {
    openraft::Config {
        heartbeat_interval: 50,
        election_timeout_min: 300,
        election_timeout_max: 600,
        enable_elect: elect,
        ..Default::default()
    }
}

/// 노드 1(단독 투표)·2(learner)와 노드 기록
struct Pair {
    router: MemRouter,
    nodes: Vec<Arc<Cluster>>,
    dirs: Vec<TempDir>,
}

async fn open(router: &MemRouter, n: u64, dir: &TempDir, elect: bool) -> Arc<Cluster> {
    let mut config = ClusterConfig::new(id(n), dir.path());
    config.raft = raft(elect);
    let cluster = Cluster::open(config, router.network(id(n))).await.unwrap();
    router.register(id(n), &cluster);
    Arc::new(cluster)
}

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out: {what}");
}

impl Pair {
    /// `fence`면 노드 1에 명령 펜싱을 둔다.
    async fn start(fence: bool) -> Self {
        let router = MemRouter::default();
        let dirs = vec![TempDir::new().unwrap(), TempDir::new().unwrap()];
        let a = open(&router, 1, &dirs[0], true).await;
        let b = open(&router, 2, &dirs[1], true).await;
        a.initialize([(id(1), OrbNode::single("node-1"))].into())
            .await
            .unwrap();
        eventually("leader", || a.health().leader == Some(id(1))).await;
        a.add_learner(id(2), OrbNode::single("node-2"))
            .await
            .unwrap();
        let mut last = 0;
        for (n, name) in [(1, "n1"), (2, "n2")] {
            let mut node: Node = Resource::new(
                name,
                NodeSpec {
                    folder: None,
                    sdn: None,
                    host_resources: None,
                    address: format!("node-{n}"),
                    maintenance: false,
                    witness: false,
                    roles: None,
                    gpu: None,
                },
            );
            node.id = id(n).0;
            // 넘겨받기 기다림 = fence_after(0) + 여유(0), 아무리 짧아도 min_takeover
            node.status.ha = Some(NodeHa::from_times(Fencing::Process, 0, 0, None));
            last = a.create(&node).await.unwrap();
        }
        if fence {
            let mut f = Resource::new(
                "n1",
                NodeFenceSpec {
                    methods: vec![FenceMethod::Command(CommandFence {
                        off: "off".into(),
                        status: "status".into(),
                        on: None,
                    })],
                },
            );
            f.id = id(1).0;
            last = a.create(&f).await.unwrap();
        }
        b.wait_revision(last, Duration::from_secs(10))
            .await
            .unwrap();
        Pair {
            router,
            nodes: vec![a, b],
            dirs,
        }
    }
}

#[derive(Default)]
struct FakeFence {
    off: Mutex<Vec<String>>,
}

#[async_trait]
impl PowerFence for FakeFence {
    async fn off(&self, node: &Node, _: &FenceMethod) -> Result<(), String> {
        self.off.lock().unwrap().push(node.name.clone());
        Ok(())
    }
    async fn status(&self, node: &Node, _: &FenceMethod) -> Result<Power, String> {
        Ok(if self.off.lock().unwrap().contains(&node.name) {
            Power::Off
        } else {
            Power::On
        })
    }
    async fn on(&self, _: &Node, _: &FenceMethod) -> Result<(), String> {
        Err("unused".into())
    }
}

/// 상대가 답하면 그 자리, `error`가 있으면 그 오류(옛 버전·거절), 아니면 답 없음
#[derive(Default)]
struct FakeAsk {
    answer: Mutex<Option<FailoverView>>,
    error: Mutex<Option<AskError>>,
}

#[async_trait]
impl PeerAsk for FakeAsk {
    async fn view(&self, _: NodeId, _: &str) -> Result<FailoverView, AskError> {
        if let Some(e) = self.error.lock().unwrap().clone() {
            return Err(e);
        }
        self.answer
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| AskError::Down("unreachable".into()))
    }
}

fn timing() -> FailoverTiming {
    FailoverTiming {
        check_every: Duration::from_millis(20),
        margin: Duration::ZERO,
        min_takeover: Duration::from_millis(200),
        fence_retry: Duration::from_secs(60),
        confirm: Duration::from_secs(1),
        promote_after: Duration::ZERO,
    }
}

struct Keeper {
    failover: Failover,
    fence: Arc<FakeFence>,
    ask: Arc<FakeAsk>,
    restarts: Arc<Mutex<Vec<String>>>,
}

fn keeper(cluster: &Arc<Cluster>, dir: &TempDir) -> Keeper {
    let fence = Arc::new(FakeFence::default());
    let ask = Arc::new(FakeAsk::default());
    let restarts = Arc::new(Mutex::new(Vec::new()));
    let r = restarts.clone();
    let failover = Failover::new(
        cluster.clone(),
        dir.path().to_path_buf(),
        fence.clone(),
        ask.clone(),
        Arc::new(AuditLog::disabled()),
        Box::new(move |why| r.lock().unwrap().push(why)),
        timing(),
    );
    Keeper {
        failover,
        fence,
        ask,
        restarts,
    }
}

fn mark(dir: &TempDir) -> Option<PromoteMark> {
    std::fs::read(dir.path().join(PROMOTE_FILE))
        .ok()
        .map(|b| serde_json::from_slice(&b).unwrap())
}

#[tokio::test]
async fn the_standby_powers_off_a_silent_primary_then_takes_over() {
    let pair = Pair::start(true).await;
    let k = keeper(&pair.nodes[1], &pair.dirs[1]);
    // 주 노드가 답하는 동안은 아무것도 하지 않는다.
    *k.ask.answer.lock().unwrap() = Some(pair.nodes[0].failover_view());
    k.failover.tick().await;
    let s = k.failover.status();
    assert_eq!(s.role, FailoverRole::Standby);
    assert_eq!(s.peer.as_deref(), Some("n1"));
    assert_eq!(s.peer_reachable, Some(true));
    assert!(!s.can_promote);
    assert_eq!(
        k.failover.promote("admin", "n1"),
        Err(PromoteRefusal::NotNow(
            "the other node answers; nothing to take over".into()
        ))
    );

    // 답이 끊기면 기다림 뒤 끄고 확인하고 표시를 쓰고 다시 시작한다.
    *k.ask.answer.lock().unwrap() = None;
    pair.router.unregister(id(1));
    k.failover.tick().await;
    assert!(
        k.fence.off.lock().unwrap().is_empty(),
        "not before takeover_after"
    );
    assert!(k.failover.status().can_promote);
    tokio::time::sleep(Duration::from_millis(250)).await;
    k.failover.tick().await;
    assert_eq!(*k.fence.off.lock().unwrap(), ["n1"]);
    let m = mark(&pair.dirs[1]).unwrap();
    assert_eq!(
        (m.peer, m.how.as_str(), m.by),
        (id(1), "power:command", None)
    );
    assert_eq!(k.restarts.lock().unwrap().len(), 1);
    // 다시 시작하는 동안은 더 하지 않는다.
    k.failover.tick().await;
    assert_eq!(k.restarts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn without_fencing_the_standby_waits_for_a_manual_promote() {
    let pair = Pair::start(false).await;
    let k = keeper(&pair.nodes[1], &pair.dirs[1]);
    *k.ask.answer.lock().unwrap() = Some(pair.nodes[0].failover_view());
    k.failover.tick().await;
    *k.ask.answer.lock().unwrap() = None;
    pair.router.unregister(id(1));
    k.failover.tick().await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    k.failover.tick().await;
    let s = k.failover.status();
    assert_eq!(s.problem, Some(FailoverProblem::NoFencing));
    assert!(s.can_promote && s.unreachable_secs.is_some());
    assert!(mark(&pair.dirs[1]).is_none());
    assert!(k.restarts.lock().unwrap().is_empty());

    assert_eq!(
        k.failover.promote("admin", "n2"),
        Err(PromoteRefusal::Confirm)
    );
    k.failover.promote("admin", "n1").unwrap();
    let m = mark(&pair.dirs[1]).unwrap();
    assert_eq!((m.how.as_str(), m.by.as_deref()), ("manual", Some("admin")));
    assert_eq!(k.restarts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_held_primary_elects_once_the_standby_follows_it() {
    let pair = Pair::start(false).await;
    let a = pair.nodes[0].clone();
    a.shutdown().await.unwrap();
    pair.router.unregister(id(1));
    drop(a);
    let mut nodes = pair.nodes;
    nodes.remove(0);
    // 다시 켜진 주 노드: 커밋된 투표를 낮추고 선거를 끈 채 연다.
    let dir = &pair.dirs[0];
    let mut held = None;
    for _ in 0..100 {
        match orbivisor_cluster::twonode::hold_leadership(dir.path(), id(1)) {
            Ok(h) => {
                held = Some(h);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    assert_eq!(held, Some(true));
    let a = open(&pair.router, 1, dir, false).await;
    let k = keeper(&a, dir);
    for _ in 0..100 {
        k.failover.tick().await;
        if k.failover.status().role == FailoverRole::Held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(k.failover.status().role, FailoverRole::Held);
    assert_eq!(a.health().leader, None);
    // 답이 없는 동안은 붙잡힌 채다(강제 차단 없음 → 끄지 못함).
    k.failover.tick().await;
    assert_eq!(a.health().leader, None);
    // 대기 노드가 이 노드를 투표 멤버로 안다 → 선거를 켠다.
    *k.ask.answer.lock().unwrap() = Some(nodes[0].failover_view());
    k.failover.tick().await;
    eventually("primary elected again", || a.health().leader == Some(id(1))).await;
    k.failover.tick().await;
    assert_eq!(k.failover.status().role, FailoverRole::Primary);
    assert!(k.restarts.lock().unwrap().is_empty());
}

/// 롤링 업그레이드 중 옛 버전 상대(`failover_view`를 모름)는 살아 있다: 대기 노드는 끄지 않고, 붙잡힌 주 노드는 선거를 켠다.
#[tokio::test]
async fn an_older_peer_is_alive_and_never_powered_off() {
    let pair = Pair::start(true).await;
    let k = keeper(&pair.nodes[1], &pair.dirs[1]);
    *k.ask.error.lock().unwrap() = Some(AskError::Old);
    k.failover.tick().await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    k.failover.tick().await;
    let s = k.failover.status();
    assert_eq!(s.role, FailoverRole::Standby);
    assert_eq!(s.peer_reachable, Some(true));
    assert!(!s.can_promote && s.unreachable_secs.is_none());
    assert!(k.fence.off.lock().unwrap().is_empty());
    assert!(mark(&pair.dirs[1]).is_none());
    assert!(k.restarts.lock().unwrap().is_empty());
}

/// 켜진 뒤 주 노드의 답을 받은 적이 없는 대기 노드(옛 버전 주 노드, 오래 꺼졌던 대기 노드)는 저절로 넘겨받지 않는다.
#[tokio::test]
async fn a_standby_that_never_heard_the_primary_waits_for_a_manual_promote() {
    let pair = Pair::start(true).await;
    let k = keeper(&pair.nodes[1], &pair.dirs[1]);
    pair.router.unregister(id(1));
    k.failover.tick().await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    k.failover.tick().await;
    let s = k.failover.status();
    assert_eq!(s.problem, Some(FailoverProblem::NotSeen));
    assert!(s.can_promote);
    assert!(k.fence.off.lock().unwrap().is_empty());
    assert!(k.restarts.lock().unwrap().is_empty());
}

/// 거절로 답하는 상대(이 노드가 빠졌거나 주소가 다른 노드)는 살아 있다: 끄지도, 손으로 올리게 하지도 않는다.
#[tokio::test]
async fn a_refusing_peer_is_alive() {
    let pair = Pair::start(true).await;
    let k = keeper(&pair.nodes[1], &pair.dirs[1]);
    *k.ask.answer.lock().unwrap() = Some(pair.nodes[0].failover_view());
    k.failover.tick().await;
    *k.ask.error.lock().unwrap() = Some(AskError::Refused("not a member".into()));
    k.failover.tick().await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    k.failover.tick().await;
    let s = k.failover.status();
    assert_eq!(s.peer_reachable, Some(true));
    assert!(!s.can_promote);
    assert!(k.fence.off.lock().unwrap().is_empty());
    assert!(k.restarts.lock().unwrap().is_empty());
}

/// 연결 실패·시간 초과만 답 없음이다.
#[test]
fn only_transport_failures_count_as_down() {
    use tonic::Code;
    assert_eq!(
        AskError::from_status(Code::Unimplemented, ""),
        AskError::Old
    );
    for code in [
        Code::Unavailable,
        Code::DeadlineExceeded,
        Code::Cancelled,
        Code::Unknown,
    ] {
        assert!(
            matches!(AskError::from_status(code, ""), AskError::Down(_)),
            "{code:?}"
        );
    }
    for code in [
        Code::PermissionDenied,
        Code::Unauthenticated,
        Code::FailedPrecondition,
        Code::NotFound,
    ] {
        assert!(
            matches!(AskError::from_status(code, ""), AskError::Refused(_)),
            "{code:?}"
        );
    }
}

/// 상대가 이미 단독 투표 노드라고 답하면(넘겨받은 뒤) 주 노드는 다시 시작해 켜질 때 확인으로 물러난다.
#[tokio::test]
async fn a_primary_restarts_when_the_peer_took_over() {
    let pair = Pair::start(false).await;
    let k = keeper(&pair.nodes[0], &pair.dirs[0]);
    *k.ask.answer.lock().unwrap() = Some(pair.nodes[1].failover_view());
    k.failover.tick().await;
    assert_eq!(k.failover.status().role, FailoverRole::Primary);
    assert!(k.restarts.lock().unwrap().is_empty());
    let mut took_over = pair.nodes[1].failover_view();
    took_over.voters = vec![id(2)];
    took_over.learners = vec![id(1)];
    took_over.leader = Some(id(2));
    *k.ask.answer.lock().unwrap() = Some(took_over);
    k.failover.tick().await;
    assert_eq!(k.restarts.lock().unwrap().len(), 1);
}

/// 저장소를 옆으로 옮기고 돌아오는 노드: 옛 멤버십(단독 투표)으로 보여도 끄거나 물러나지 않고, 다른 노드를 리더로
/// 따르는 learner로 리더의 멤버십까지 따라잡으면 표시를 지운다.
#[tokio::test]
async fn a_rejoining_node_does_nothing_until_it_follows() {
    let pair = Pair::start(true).await;
    // 단독 투표 노드로 보이는 돌아오는 노드: 상대가 답하지 않아도 아무것도 하지 않는다.
    std::fs::write(pair.dirs[0].path().join(REJOIN_FILE), "1").unwrap();
    let a = keeper(&pair.nodes[0], &pair.dirs[0]);
    a.failover.tick().await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    a.failover.tick().await;
    assert!(a.fence.off.lock().unwrap().is_empty());
    assert!(a.restarts.lock().unwrap().is_empty());
    assert!(pair.dirs[0].path().join(REJOIN_FILE).exists());
    // learner로 리더를 따르는 노드는 표시를 지운다.
    std::fs::write(pair.dirs[1].path().join(REJOIN_FILE), "1").unwrap();
    let b = keeper(&pair.nodes[1], &pair.dirs[1]);
    eventually("the standby knows the leader", || {
        pair.nodes[1].members().leader == Some(id(1))
    })
    .await;
    // 리더가 답하지 않으면 모른다.
    b.failover.tick().await;
    assert!(pair.dirs[1].path().join(REJOIN_FILE).exists());
    // 리더의 멤버십 로그 위치까지 왔다.
    *b.ask.answer.lock().unwrap() = Some(pair.nodes[0].failover_view());
    b.failover.tick().await;
    assert!(!pair.dirs[1].path().join(REJOIN_FILE).exists());
}

/// 돌아오는 노드가 따르는 리더가 옛 버전이면(따라잡았는지 알려 주지 못함) 선거를 끈 채 기다리되 까닭을 알린다. 표시를
/// 지우지 못하면 선거를 켜지 않는다.
#[tokio::test]
async fn a_rejoining_node_explains_an_old_leader_and_keeps_a_mark_it_cannot_remove() {
    let pair = Pair::start(true).await;
    let b = keeper(&pair.nodes[1], &pair.dirs[1]);
    eventually("the standby knows the leader", || {
        pair.nodes[1].members().leader == Some(id(1))
    })
    .await;
    std::fs::write(pair.dirs[1].path().join(REJOIN_FILE), "1").unwrap();
    *b.ask.error.lock().unwrap() = Some(AskError::Old);
    b.failover.tick().await;
    let s = b.failover.status();
    assert_eq!(s.problem, Some(FailoverProblem::RejoinOldLeader));
    assert_eq!(s.role, FailoverRole::Standby);
    assert!(pair.dirs[1].path().join(REJOIN_FILE).exists());
    // 리더가 답하지 않으면 옛 버전 알림을 거둔다.
    *b.ask.error.lock().unwrap() = Some(AskError::Down("unreachable".into()));
    b.failover.tick().await;
    assert_eq!(b.failover.status().problem, None);

    // 표시를 지우지 못함(디렉터리라 remove_file이 실패): 따라잡았어도 선거를 켜지 않고 표시가 남는다.
    std::fs::remove_file(pair.dirs[1].path().join(REJOIN_FILE)).unwrap();
    std::fs::create_dir_all(pair.dirs[1].path().join(REJOIN_FILE).join("x")).unwrap();
    *b.ask.error.lock().unwrap() = None;
    *b.ask.answer.lock().unwrap() = Some(pair.nodes[0].failover_view());
    b.failover.tick().await;
    assert!(pair.dirs[1].path().join(REJOIN_FILE).exists());
    assert!(pair.nodes[1].failover_view().rejoining);
}
