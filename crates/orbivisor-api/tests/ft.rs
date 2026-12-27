//! 무중단 이중화(계획 177)의 판정: 상대를 잃은 두 노드 가운데 하나만 이어 간다.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Env, vm_request};
use orbivisor_api::ft::{BEAT_EVERY, Contact, FtManager, RecordError};
use orbivisor_cluster::memnet::MemRouter;
use orbivisor_cluster::types::{NodeId, OrbNode};
use orbivisor_cluster::{Cluster, ClusterConfig};
use orbivisor_peer::FtBeat;
use orbivisor_types::ft::{FtEvent, FtRefusal, FtState, FtStatus};
use orbivisor_types::vm::{Vm, VmSpec};
use reqwest::StatusCode;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

const VOL: Uuid = Uuid::from_u128(9);

fn id(n: u64) -> NodeId {
    NodeId::from(n)
}

/// 투표 노드 셋과 FT VM 하나. 노드 1이 주, 2가 보조다.
struct Rig {
    router: MemRouter,
    nodes: Vec<Arc<Cluster>>,
    vm: Uuid,
    _dirs: Vec<TempDir>,
}

impl Rig {
    async fn start() -> Self {
        let router = MemRouter::default();
        let (mut nodes, mut dirs) = (Vec::new(), Vec::new());
        for n in 1..=3 {
            let dir = TempDir::new().unwrap();
            let mut config = ClusterConfig::new(id(n), dir.path());
            config.raft = openraft::Config {
                heartbeat_interval: 50,
                election_timeout_min: 500,
                election_timeout_max: 1000,
                ..Default::default()
            };
            config.write_timeout = Duration::from_secs(2);
            let cluster = Cluster::open(config, router.network(id(n))).await.unwrap();
            let cluster = cluster.with_forwarder(router.forwarder(id(n)));
            router.register(id(n), &cluster);
            nodes.push(Arc::new(cluster));
            dirs.push(dir);
        }
        let members = (1..=3).map(|n| (id(n), OrbNode::single(format!("node-{n}"))));
        nodes[0].initialize(members.collect()).await.unwrap();
        let mut spec = vm_request("ft")["spec"].clone();
        spec["ft"] = json!({});
        let vm: Vm = Vm::new("ft", serde_json::from_value(spec).unwrap());
        let rig = Self {
            router,
            nodes,
            vm: vm.id,
            _dirs: dirs,
        };
        rig.leader(&[1, 2, 3]).await;
        let at = rig.nodes[0].create(&vm).await.unwrap();
        rig.all_at(at).await;
        rig
    }

    async fn leader(&self, among: &[u64]) -> u64 {
        for _ in 0..400 {
            let seen = |n: &u64| self.nodes[*n as usize - 1].health().leader;
            let first = seen(&among[0]);
            if let Some(l) = among.iter().find(|n| Some(id(**n)) == first)
                && among.iter().all(|n| seen(n) == first)
            {
                return *l;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no leader among {among:?}");
    }

    async fn all_at(&self, revision: u64) {
        for n in &self.nodes {
            n.wait_revision(revision, Duration::from_secs(10))
                .await
                .unwrap();
        }
    }

    async fn put(&self, epoch: u64, state: FtState) -> FtStatus {
        let ft = FtStatus {
            epoch,
            state,
            secondary: Some(id(2).0),
            ..FtStatus::new(id(1).0)
        };
        let vm = self.nodes[0].get::<VmSpec>(self.vm).unwrap().unwrap();
        let mut status = vm.status;
        status.ft = Some(ft.clone());
        let at = self.nodes[0]
            .update_status::<VmSpec>(self.vm, &status)
            .await
            .unwrap();
        self.all_at(at).await;
        ft
    }

    fn ft(&self, n: u64) -> FtStatus {
        let vm = self.nodes[n as usize - 1].get::<VmSpec>(self.vm);
        vm.unwrap().unwrap().status.ft.unwrap()
    }

    fn manager(&self, n: u64) -> FtManager {
        FtManager::new(self.nodes[n as usize - 1].clone())
    }
}

fn claim(n: u64) -> FtEvent {
    FtEvent::Claim {
        node: id(n).0,
        disks: if n == 2 { vec![VOL] } else { vec![] },
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_winner_when_both_claim() {
    let rig = Rig::start().await;
    let (a, b) = (rig.manager(1), rig.manager(2));
    let mut won = [0, 0];
    for round in 0..100u64 {
        let epoch = round * 10;
        rig.put(epoch, FtState::Protected).await;
        // 어느 쪽이 먼저 떠나는지를 번갈아 바꾼다.
        let (first, second) = if round % 2 == 0 {
            tokio::join!(
                a.record(rig.vm, epoch, claim(1)),
                b.record(rig.vm, epoch, claim(2))
            )
        } else {
            let (y, x) = tokio::join!(
                b.record(rig.vm, epoch, claim(2)),
                a.record(rig.vm, epoch, claim(1))
            );
            (x, y)
        };
        let (winner, loser) = match (first, second) {
            (Ok(w), Err(l)) => (w, l),
            (Err(l), Ok(w)) => (w, l),
            both => panic!("round {round}: {both:?}"),
        };
        assert!(
            matches!(loser, RecordError::Refused(FtRefusal::Stale { current }) if current == epoch + 1),
            "{loser:?}"
        );
        assert_eq!(winner.epoch, epoch + 1);
        won[usize::from(winner.primary == id(2).0)] += 1;
    }
    assert_eq!(won[0] + won[1], 100);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_cannot_claim_for_another() {
    let rig = Rig::start().await;
    let before = rig.put(4, FtState::Protected).await;
    for (by, node) in [(1, 2), (2, 1), (3, 3), (3, 1)] {
        let got = rig.manager(by).record(rig.vm, 4, claim(node)).await;
        assert!(
            matches!(got, Err(RecordError::Refused(FtRefusal::NotYours))),
            "{by} {node}: {got:?}"
        );
    }
    assert_eq!(rig.ft(1), before);
    let none = rig
        .manager(1)
        .record(Uuid::now_v7(), 0, FtEvent::Pause)
        .await;
    assert!(matches!(none, Err(RecordError::NoRecord)), "{none:?}");
}

/// 과반을 잃은 쪽은 이기지 못하고, 돌아온 뒤에는 상대가 이긴 것을 안다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_quorum_means_no_claim() {
    let rig = Rig::start().await;
    rig.put(4, FtState::Protected).await;
    rig.router.isolate(id(1));
    let alone = rig.manager(1).record(rig.vm, 4, claim(1)).await;
    assert!(matches!(alone, Err(RecordError::Cluster(_))), "{alone:?}");
    rig.leader(&[2, 3]).await;
    let won = rig.manager(2).record(rig.vm, 4, claim(2)).await.unwrap();
    assert_eq!(won.state, FtState::Solo { node: id(2).0 });
    rig.router.heal(id(1));
    rig.leader(&[1, 2, 3]).await;
    let late = rig.manager(1).record(rig.vm, 4, claim(1)).await;
    assert!(
        matches!(
            late,
            Err(RecordError::Refused(FtRefusal::Stale { current: 5 }))
        ),
        "{late:?}"
    );
    assert_eq!(rig.ft(1), won);
}

/// 이긴 기록의 답을 못 받은 쪽이 다시 물으면 진 것이 아니라 이긴 것으로 안다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn asking_again_after_a_lost_reply_still_wins() {
    let rig = Rig::start().await;
    rig.put(4, FtState::Protected).await;
    let b = rig.manager(2);
    let won = b.record(rig.vm, 4, claim(2)).await.unwrap();
    assert_eq!(b.record(rig.vm, 4, claim(2)).await.unwrap(), won);
}

fn beat(vm: Uuid, epoch: u64, seq: u64) -> [FtBeat; 1] {
    [FtBeat { vm, epoch, seq }]
}

#[tokio::test]
async fn lost_after_one_second() {
    let dir = TempDir::new().unwrap();
    let router = MemRouter::default();
    let open = async |n| {
        let config = ClusterConfig::new(id(n), dir.path().join(n.to_string()));
        Arc::new(Cluster::open(config, router.network(id(n))).await.unwrap())
    };
    let (a, b) = (FtManager::new(open(1).await), FtManager::new(open(2).await));
    tokio::time::pause();
    let vm = Uuid::now_v7();
    let ft = FtStatus {
        epoch: 4,
        state: FtState::Protected,
        secondary: Some(id(2).0),
        ..FtStatus::new(id(1).0)
    };
    assert_eq!(a.contact(vm), None);
    a.watch(vm, &ft);
    b.watch(vm, &ft);
    let pass = |ms| tokio::time::advance(Duration::from_millis(ms));
    let both = || (a.contact(vm).unwrap(), b.contact(vm).unwrap());
    pass(800).await;
    assert_eq!(both(), (Contact::Alive, Contact::Alive));
    // 서로 주고받으면 다시 1초가 있다.
    let from_a = a.beats_for(id(2).0);
    assert_eq!((from_a.len(), from_a[0].epoch), (1, 4));
    b.hear(id(1).0, &from_a);
    a.hear(id(2).0, &b.beats_for(id(1).0));
    pass(800).await;
    assert_eq!(both(), (Contact::Alive, Contact::Alive));
    pass(200).await;
    assert_eq!(both(), (Contact::Claim, Contact::Lost), "주가 먼저 쓴다");
    pass(400).await;
    assert_eq!(b.contact(vm), Some(Contact::Lost));
    pass(100).await;
    assert_eq!(b.contact(vm), Some(Contact::Claim));

    // 살아 있는 것으로 보지 않는 박동: 이미 들은 것, 다른 회차, 짝이 아닌 노드, 모르는 VM
    let next = b.beats_for(id(1).0)[0].seq;
    a.hear(id(2).0, &beat(vm, 5, next));
    a.hear(id(3).0, &beat(vm, 4, next));
    a.hear(id(2).0, &beat(Uuid::now_v7(), 4, next));
    b.hear(id(1).0, &from_a);
    assert_eq!(both(), (Contact::Claim, Contact::Claim));
    a.hear(id(2).0, &beat(vm, 4, next));
    assert_eq!(a.contact(vm), Some(Contact::Alive));
    assert!(a.beats_for(id(3).0).is_empty());

    // 새 회차는 새로 센다. 그만 보면 박동도 없다.
    a.watch(vm, &FtStatus { epoch: 6, ..ft });
    assert_eq!(a.contact(vm), Some(Contact::Alive));
    a.unwatch(vm);
    assert_eq!(a.contact(vm), None);
    assert!(a.beats_for(id(2).0).is_empty());
    assert!(BEAT_EVERY * 4 < Duration::from_secs(1));
}

#[tokio::test]
async fn ft_waits_for_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut body = vm_request("ft");
    body["spec"]["ft"] = json!({});
    let (status, body) = admin.post("/vms", body).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading"))
    );
}
