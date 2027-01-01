//! 무중단 이중화(계획 177)의 판정: 상대를 잃은 두 노드 가운데 하나만 이어 간다.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;

use common::{Env, vm_request};
use orbivisor_api::ft::{
    BEAT_EVERY, Contact, FtDriver, FtLink, FtManager, FtPartner, FtRoom, RESTART_GRACE, RecordError,
};
use orbivisor_cluster::memnet::MemRouter;
use orbivisor_cluster::types::{NodeId, OrbNode};
use orbivisor_cluster::{Cluster, ClusterConfig};
use orbivisor_driver::DriverError;
use orbivisor_driver::ft_gate::Gate;
use orbivisor_driver::migration::MirrorOptions;
use orbivisor_driver::qemu::ft::{FtLinks, FtProgress, FtSeat};
use orbivisor_peer::{FtBeat, FtProgressReply, FtRound, FtSource};
use orbivisor_reconciler::FtGuard;
use orbivisor_types::ft::{FtEvent, FtOverlay, FtReason, FtRefusal, FtState, FtStatus};
use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus, VM_FT};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{NicBackend, RuntimeNic, VmRuntimeSpec};
use orbivisor_types::storage::{StoragePool, Volume, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::{Semaphore, mpsc};
use tokio::time::Instant;
use uuid::Uuid;

/// 보조의 볼륨
const VOL: Uuid = Uuid::from_u128(9);
/// 보조의 볼륨에 다는 레이블
const FT_VM: &str = "orbivisor.io/ft-vm";

fn id(n: u64) -> NodeId {
    NodeId::from(n)
}

/// 투표 노드 셋과 FT VM 하나. 노드 1이 주, 2가 보조다.
struct Rig {
    router: MemRouter,
    nodes: Vec<Arc<Cluster>>,
    vm: Uuid,
    /// `spec.disks`의 볼륨
    disk: Uuid,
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
        spec["ft"] = json!({ "secondary_node": id(2).0 });
        spec["disks"] = json!([{ "volume": "a", "bus": "virtio-blk" }]);
        spec["node"] = json!(id(1).0);
        let vm: Vm = Vm::new("ft", serde_json::from_value(spec).unwrap());
        let volume = json!({ "pool": "p", "size_bytes": 1 << 20, "format": "raw" });
        let volume: Volume = Volume::new("a", serde_json::from_value(volume).unwrap());
        let mut replica = Volume::new("a-ft", volume.spec.clone());
        replica.id = VOL;
        replica.labels.insert(FT_VM.into(), vm.id.to_string());
        let rig = Self {
            router,
            nodes,
            vm: vm.id,
            disk: volume.id,
            _dirs: dirs,
        };
        rig.leader(&[1, 2, 3]).await;
        rig.nodes[0].create(&volume).await.unwrap();
        rig.nodes[0].create(&replica).await.unwrap();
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
            replicas: vec![VOL],
            ..FtStatus::new(id(1).0)
        };
        self.write(ft.clone()).await;
        ft
    }

    async fn write(&self, ft: FtStatus) {
        let vm = self.nodes[0].get::<VmSpec>(self.vm).unwrap().unwrap();
        let mut status = vm.status;
        status.ft = Some(ft);
        let at = self.nodes[0]
            .update_status::<VmSpec>(self.vm, &status)
            .await
            .unwrap();
        self.all_at(at).await;
    }

    fn vm(&self, n: u64) -> Vm {
        let vm = self.nodes[n as usize - 1].get::<VmSpec>(self.vm);
        vm.unwrap().unwrap()
    }

    fn ft(&self, n: u64) -> FtStatus {
        self.ft_of(n, self.vm)
    }

    fn ft_of(&self, n: u64, vm: Uuid) -> FtStatus {
        let vm = self.nodes[n as usize - 1].get::<VmSpec>(vm);
        vm.unwrap().unwrap().status.ft.unwrap()
    }

    fn manager(&self, n: u64) -> FtManager {
        FtManager::new(
            self.nodes[n as usize - 1].clone(),
            Arc::new(Fake::default()),
        )
    }
}

fn claim(n: u64) -> FtEvent {
    FtEvent::Claim {
        node: id(n).0,
        disks: vec![],
        reason: FtReason::PeerLost,
    }
}

fn solo(n: u64, reason: FtReason) -> FtState {
    FtState::Solo {
        node: id(n).0,
        reason,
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
        .record(Uuid::now_v7(), 0, FtEvent::Pause { task: None })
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
    assert_eq!(won.state, solo(2, FtReason::PeerLost));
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

/// 옮겨 온 노드만 자기를 주로 적고, 그것은 넘어간 것이 아니다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_node_of_the_vm_rehomes() {
    let rig = Rig::start().await;
    let waiting = FtState::Unprotected {
        reason: FtReason::Waiting,
    };
    rig.put(4, waiting.clone()).await;
    let c = rig.manager(3);
    let got = c.record(rig.vm, 4, FtEvent::Rehome).await;
    assert!(
        matches!(got, Err(RecordError::Refused(FtRefusal::NotYours))),
        "{got:?}"
    );
    let vm = rig.nodes[0].get::<VmSpec>(rig.vm).unwrap().unwrap();
    let spec = VmSpec {
        node: Some(id(3).0),
        ..vm.spec
    };
    let write = rig.nodes[0].update_spec(rig.vm, Some(vm.revision), vm.labels, &spec);
    let at = write.await.unwrap();
    rig.all_at(at).await;
    let got = c.record(rig.vm, 4, FtEvent::Rehome).await.unwrap();
    assert_eq!((got.epoch, got.primary, got.state), (5, id(3).0, waiting));
    assert_eq!(got.last_failover, None);
}

fn beat(vm: Uuid, epoch: u64, seq: u64) -> [FtBeat; 1] {
    [FtBeat {
        vm,
        epoch,
        seq,
        leaving: false,
        waits: false,
    }]
}

#[tokio::test]
async fn lost_after_one_second() {
    let dir = TempDir::new().unwrap();
    let router = MemRouter::default();
    let open = async |n| {
        let config = ClusterConfig::new(id(n), dir.path().join(n.to_string()));
        Arc::new(Cluster::open(config, router.network(id(n))).await.unwrap())
    };
    let (a, b) = (
        FtManager::new(open(1).await, Arc::new(Fake::default())),
        FtManager::new(open(2).await, Arc::new(Fake::default())),
    );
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
    a.hear(id(2).0, &beat(vm, 3, next));
    a.hear(id(3).0, &beat(vm, 4, next));
    a.hear(id(2).0, &beat(Uuid::now_v7(), 4, next));
    b.hear(id(1).0, &from_a);
    assert_eq!(both(), (Contact::Claim, Contact::Claim));
    a.hear(id(2).0, &beat(vm, 4, next));
    assert_eq!(a.contact(vm), Some(Contact::Alive));
    assert!(a.beats_for(id(3).0).is_empty());

    // 상대가 더 새 회차를 말하면 기록이 이미 바뀐 것이다. 이어 가려 하지 않고 막은 채 저장소를 기다린다.
    a.hear(id(2).0, &beat(vm, 5, next + 1));
    a.hear(id(2).0, &beat(vm, 4, next + 2));
    assert_eq!(a.contact(vm), Some(Contact::Lost));

    // 새 회차는 새로 센다. 그만 보면 박동도 없다.
    a.watch(
        vm,
        &FtStatus {
            epoch: 6,
            ..ft.clone()
        },
    );
    assert_eq!(a.contact(vm), Some(Contact::Alive));
    a.unwatch(vm);
    assert_eq!(a.contact(vm), None);
    assert!(a.beats_for(id(2).0).is_empty());
    assert!(BEAT_EVERY * 4 < Duration::from_secs(1));

    // 상대의 데몬이 다시 뜨겠다고 했으면 한동안 기다린다. 돌아오면 전과 같다.
    let ft = FtStatus { epoch: 7, ..ft };
    a.watch(vm, &ft);
    b.watch(vm, &ft);
    let leaving = |seq| beat(vm, 7, seq).map(|b| FtBeat { leaving: true, ..b });
    a.hear(id(2).0, &leaving(1));
    b.hear(id(1).0, &leaving(1));
    assert!(a.beats_for(id(2).0)[0].waits && !a.beats_for(id(2).0)[0].leaving);
    pass(19_900).await;
    assert_eq!(both(), (Contact::Alive, Contact::Alive));
    a.hear(id(2).0, &beat(vm, 7, 2));
    assert!(!a.beats_for(id(2).0)[0].waits);
    pass(1000).await;
    assert_eq!(both(), (Contact::Claim, Contact::Claim));
}

#[tokio::test]
async fn ft_waits_for_every_node() {
    let env = Env::start().await;
    env.without_feature(VM_FT).await;
    let admin = env.admin().await;
    let mut body = vm_request("ft");
    body["spec"]["ft"] = json!({});
    let (status, body) = admin.post("/vms", body).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading"))
    );
}

fn runtime(vm: Uuid) -> VmRuntimeSpec {
    let spec = json!({
        "id": vm, "name": "ft", "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 64,
        "firmware": "uefi", "machine": "virt", "disks": [], "nics": [], "cdroms": [],
    });
    let mut spec: VmRuntimeSpec = serde_json::from_value(spec).unwrap();
    spec.nics.push(RuntimeNic {
        mac: "52:54:00:12:34:56".parse().unwrap(),
        model: orbivisor_types::vm::NicModel::Virtio,
        queues: 1,
        backend: NicBackend::Tap {
            ifname: format!("t{}", &vm.simple().to_string()[24..]),
            bridge: "br0".into(),
            vlan: None,
            mtu: None,
            ovn_port: None,
            qos: None,
        },
    });
    spec
}

fn seat(vm: Uuid, epoch: u64) -> FtSeat {
    FtSeat {
        epoch,
        volumes: vec![VOL],
        spec: runtime(vm),
    }
}

/// VM 하나의 한 노드 쪽
#[derive(Debug, Clone, Default)]
struct Side {
    open: bool,
    /// 데몬이 새로 고쳐야 열려 있는 문이다.
    timed: bool,
    /// 짝을 풀었다. 짝을 잃은 COLO는 풀기 전까지 손님의 말을 묶어 둔다.
    alone: bool,
    killed: bool,
    log: Vec<&'static str>,
}

impl Side {
    fn speaks(&self) -> bool {
        self.open && self.alone && !self.killed
    }
}

/// 드라이버가 하는 일의 앞뒤에서 멈춘다. 시험이 하나를 놓아줄 때마다 다음 자리까지 간다.
struct Steps {
    go: Semaphore,
    at: mpsc::UnboundedSender<()>,
}

/// 이 노드의 QEMU인 척한다.
#[derive(Default)]
struct Fake {
    sides: Mutex<HashMap<Uuid, Side>>,
    steps: Mutex<HashMap<Uuid, Arc<Steps>>>,
    left: Mutex<Vec<Uuid>>,
    dead: Mutex<Vec<Uuid>>,
    broken: Mutex<bool>,
    seats: Mutex<Vec<FtSeat>>,
    refreshed: Mutex<Vec<(String, Duration)>>,
    /// 살아 있지만 QMP로 다루지 못한다.
    unattached: Mutex<bool>,
    /// 일반 QEMU로 돈다.
    plain: Mutex<bool>,
    /// 남은 횟수만큼 짝을 풀지 못한다.
    stuck: Mutex<u32>,
    start: Mutex<Start>,
    merge_takes: Mutex<Duration>,
    /// 두 노드의 호출을 차례대로, 부른 때의 기록과 함께
    calls: Arc<Mutex<Vec<String>>>,
    cluster: Mutex<Option<Arc<Cluster>>>,
}

/// 이중화를 시작할 때 가짜 QEMU가 할 일
#[derive(Default)]
struct Start {
    vcpu_ns: u64,
    stalled: bool,
    refuses: Option<&'static str>,
    /// `protect`가 그만두라고 할 때까지 끝나지 않는다.
    hangs: bool,
    overlay_left: Option<u64>,
}

impl Fake {
    /// 부른 일과 그때의 기록
    fn call(&self, what: &str, vm: Uuid) {
        let cluster = self.cluster.lock().unwrap().clone();
        let ft = cluster.and_then(|c| c.get::<VmSpec>(vm).unwrap()?.status.ft);
        let state = ft.map(|ft| serde_json::to_value(ft.state).unwrap()["kind"].clone());
        let state = state.as_ref().and_then(|s| s.as_str()).unwrap_or("none");
        self.calls.lock().unwrap().push(format!("{what} @{state}"));
    }

    fn side(&self, vm: Uuid) -> Side {
        self.sides.lock().unwrap().entry(vm).or_default().clone()
    }

    fn edit(&self, vm: Uuid, what: &'static str, change: impl FnOnce(&mut Side)) {
        let mut sides = self.sides.lock().unwrap();
        let side = sides.entry(vm).or_default();
        side.log.push(what);
        change(side);
    }

    async fn step(&self, vm: Uuid) {
        let steps = self.steps.lock().unwrap().get(&vm).cloned();
        if let Some(steps) = steps {
            let _ = steps.at.send(());
            steps.go.acquire().await.unwrap().forget();
        }
    }
}

#[async_trait]
impl FtDriver for Fake {
    async fn gate(&self, vm: &VmRuntimeSpec, gate: Gate) -> Result<(), DriverError> {
        self.step(vm.id).await;
        let what = match gate {
            Gate::Closed => "close",
            Gate::Paired => "pair",
            Gate::Open => "open",
        };
        self.edit(vm.id, what, |s| {
            s.open = gate != Gate::Closed;
            s.timed = gate == Gate::Paired;
        });
        self.step(vm.id).await;
        Ok(())
    }

    fn has_left(&self, vm: Uuid) -> Result<bool, DriverError> {
        if self.dead.lock().unwrap().contains(&vm) || self.side(vm).killed {
            return Err(DriverError::NotRunning(vm));
        }
        if *self.unattached.lock().unwrap() {
            return Err(DriverError::NotAttached(vm));
        }
        Ok(self.left.lock().unwrap().contains(&vm))
    }

    async fn reattach(&self, _: Uuid) -> Result<(), DriverError> {
        match *self.unattached.lock().unwrap() {
            true => Err(DriverError::Timeout("reattach to running QEMU")),
            false => Ok(()),
        }
    }

    async fn take_over(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        self.step(vm.id).await;
        self.edit(vm.id, "take_over", |s| {
            s.open = true;
            s.timed = false;
        });
        {
            let mut stuck = self.stuck.lock().unwrap();
            if *stuck > 0 {
                *stuck -= 1;
                return Err(DriverError::Timeout("QMP"));
            }
        }
        self.step(vm.id).await;
        self.edit(vm.id, "alone", |s| s.alone = true);
        self.step(vm.id).await;
        Ok(())
    }

    async fn merge(&self, vm: Uuid) -> Result<(), DriverError> {
        let cluster = self.cluster.lock().unwrap().clone();
        if let Some(vm) = cluster.and_then(|c| c.get::<VmSpec>(vm).unwrap()) {
            let ft = vm.status.ft.unwrap();
            let moved = ft.overlay.is_none() || vm.spec.node == Some(ft.primary);
            assert!(moved, "옮기기 전에 합친다");
        }
        let takes = *self.merge_takes.lock().unwrap();
        tokio::time::sleep(takes).await;
        self.edit(vm, "merge", |_| {});
        Ok(())
    }

    async fn merge_offline(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        if *self.broken.lock().unwrap() {
            return Err(DriverError::InvalidSpec("bad overlay".into()));
        }
        self.edit(vm.id, "merge_offline", |_| {});
        Ok(())
    }

    fn discard_overlays(&self, vm: Uuid) -> Result<(), DriverError> {
        self.edit(vm, "discard", |_| {});
        Ok(())
    }

    async fn kill(&self, vm: Uuid) -> Result<(), DriverError> {
        self.step(vm).await;
        self.edit(vm, "kill", |s| s.killed = true);
        self.step(vm).await;
        Ok(())
    }

    async fn ungate(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        self.edit(vm.id, "ungate", |_| {});
        Ok(())
    }

    async fn refresh(&self, taps: &[String], keep: Duration) -> Result<(), DriverError> {
        let taps = taps.iter().map(|t| (t.clone(), keep));
        self.refreshed.lock().unwrap().extend(taps);
        Ok(())
    }

    fn seats(&self) -> Vec<FtSeat> {
        self.seats.lock().unwrap().clone()
    }

    async fn can_pair(&self, _: Uuid) -> Result<bool, DriverError> {
        Ok(!*self.plain.lock().unwrap())
    }

    async fn start_secondary(
        &self,
        seat: &FtSeat,
        _: Uuid,
        _: &dyn FtRoom,
    ) -> Result<FtLinks, DriverError> {
        let vm = seat.spec.id;
        self.call("start_secondary", vm);
        assert!(!self.dead.lock().unwrap().contains(&vm), "두 벌을 띄운다");
        if let Some(why) = self.start.lock().unwrap().refuses {
            return Err(DriverError::InvalidSpec(why.into()));
        }
        self.edit(vm, "start_secondary", |s| s.killed = false);
        Ok(LINKS)
    }

    async fn protect(
        &self,
        vm: Uuid,
        host: &str,
        links: &FtLinks,
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        assert_eq!((host, links), ("b", &LINKS));
        self.call("protect", vm);
        assert!(
            self.side(vm).timed,
            "tap에 시간제한이 먼저 걸려 있어야 한다"
        );
        self.edit(vm, "protect", |_| {});
        if self.start.lock().unwrap().hangs {
            let mut stop = opts.cancel.clone().unwrap();
            stop.wait_for(|stop| *stop).await.unwrap();
            return Err(DriverError::Migration("cancelled".into()));
        }
        Ok(())
    }

    async fn unprotect(&self, vm: Uuid) -> Result<(), DriverError> {
        self.edit(vm, "unprotect", |_| {});
        Ok(())
    }

    async fn progress(&self, vm: Uuid) -> Result<FtProgress, DriverError> {
        self.call("progress", vm);
        let mut start = self.start.lock().unwrap();
        start.vcpu_ns += u64::from(!start.stalled);
        Ok(FtProgress {
            colo: true,
            left: false,
            vcpu_ns: start.vcpu_ns,
            overlay_left: start.overlay_left,
        })
    }
}

const LINKS: FtLinks = FtLinks {
    migrate: 1,
    nbd: 2,
    mirror: vec![],
    compare: vec![],
};

/// 보조의 자리. 잡은 것과 놓은 것을 센다.
#[derive(Default)]
struct Room {
    taken: Mutex<Vec<Uuid>>,
    launched: Mutex<Vec<(Uuid, u64)>>,
    full: Mutex<bool>,
}

#[async_trait]
impl FtRoom for Room {
    fn listen(&self) -> (String, std::ops::RangeInclusive<u16>) {
        ("b".into(), 1..=9)
    }
    async fn take(&self, vm: &Vm, epoch: u64, volumes: &[Uuid]) -> Result<FtSeat, FtReason> {
        if *self.full.lock().unwrap() {
            return Err(FtReason::NoRoom);
        }
        self.taken.lock().unwrap().extend(volumes);
        Ok(FtSeat {
            epoch,
            volumes: volumes.to_vec(),
            spec: runtime(vm.id),
        })
    }
    fn launched(&self, vm: &Vm, seat: &FtSeat) {
        self.launched.lock().unwrap().push((vm.id, seat.epoch));
    }
    async fn give_back(&self, _: Uuid, volumes: &[Uuid]) {
        self.taken.lock().unwrap().retain(|v| !volumes.contains(v));
    }
}

/// 노드 1이 노드 2의 관리자를 RPC 없이 바로 부른다.
struct Direct(Arc<FtManager>);

#[async_trait]
impl FtPartner for Direct {
    async fn prepare(&self, _: Uuid, round: FtRound) -> Result<(String, FtLinks), FtReason> {
        let links = self.0.prepare(id(1).0, round).await?;
        Ok(("b".into(), links))
    }
    async fn progress(&self, _: Uuid, round: FtRound) -> FtProgressReply {
        FtSource::progress(&*self.0, id(1).0, round).await
    }
}

#[async_trait]
impl FtLink for Direct {
    async fn beat(&self, _: Uuid, _: Vec<FtBeat>) -> Result<Vec<FtBeat>, String> {
        unreachable!()
    }
    async fn progress(&self, _: Uuid, round: FtRound) -> FtProgressReply {
        FtSource::progress(&*self.0, id(1).0, round).await
    }
}

/// 노드 1에서 도는 VM과, 보조를 받을 노드 2
struct Two {
    rig: Rig,
    a: Arc<FtManager>,
    b: Arc<FtManager>,
    on_a: Arc<Fake>,
    on_b: Arc<Fake>,
    room: Arc<Room>,
}

impl Two {
    async fn start() -> Self {
        let rig = Rig::start().await;
        let (a, on_a) = fake(&rig, 1);
        let room = Arc::new(Room::default());
        let on_b = Arc::new(Fake {
            calls: on_a.calls.clone(),
            ..Fake::default()
        });
        for (n, driver) in [&on_a, &on_b].into_iter().enumerate() {
            *driver.cluster.lock().unwrap() = Some(rig.nodes[n].clone());
        }
        let b = FtManager::new(rig.nodes[1].clone(), on_b.clone()).with_room(room.clone());
        a.running(&runtime(rig.vm));
        Self {
            rig,
            a,
            b: Arc::new(b),
            on_a,
            on_b,
            room,
        }
    }

    async fn protect(&self, cancel: impl Future<Output = ()>) -> Result<(), FtReason> {
        let to = (id(2).0, vec![VOL]);
        let partner = Direct(self.b.clone());
        let opts = MirrorOptions {
            speed: None,
            timeout: Duration::from_secs(60),
            stall: Duration::from_secs(60),
            progress: None,
            cancel: None,
        };
        self.a
            .protect(self.rig.vm, to, &partner, opts, cancel)
            .await
    }

    /// 두 데몬이 하듯 보조가 걸으며 서로 박동을 보낸다.
    fn beating(&self) -> tokio::task::JoinSet<()> {
        let (a, b, vm) = (self.a.clone(), self.b.clone(), self.rig.vm);
        let mut beating = tokio::task::JoinSet::new();
        beating.spawn(async move {
            loop {
                b.advance(vm).await.unwrap();
                b.hear(id(1).0, &a.beats_for(id(2).0));
                a.hear(id(2).0, &b.beats_for(id(1).0));
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        beating
    }

    /// `protect`가 드라이버까지 간 뒤
    async fn until_pairing(&self) {
        while !self.on_a.side(self.rig.vm).log.contains(&"protect") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// 보조가 남지 않았고 주의 손님은 그대로 돈다.
    async fn nothing_left(&self, when: &str) {
        let vm = self.rig.vm;
        self.rig.all_at(self.rig.nodes[0].revision()).await;
        self.b.advance(vm).await.unwrap();
        assert!(!self.b.knows(vm), "{when}: 보조가 남았다");
        assert!(self.room.taken.lock().unwrap().is_empty(), "{when}: 자리");
        let log = self.on_b.side(vm).log;
        let last = |what| log.iter().rposition(|l| *l == what);
        assert!(last("kill") >= last("start_secondary"), "{when}: {log:?}");
        self.a.advance(vm).await.unwrap();
        let side = self.on_a.side(vm);
        assert!(side.open && !side.timed && !side.killed, "{when}: {side:?}");
        let log = side.log;
        let last = |what| log.iter().rposition(|l| *l == what);
        assert!(last("unprotect") >= last("protect"), "{when}: {log:?}");
    }
}

/// 기록 → tap → 보조 → 짝짓기 → 나아감 → 보호됨의 차례를 지키고, 보조가 나아가지 않으면 보호됨으로 적지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn protects_in_order() {
    let two = Two::start().await;
    let vm = two.rig.vm;
    let _beating = two.beating();
    two.protect(std::future::pending()).await.unwrap();
    let ft = two.rig.ft(1);
    assert_eq!((ft.epoch, &ft.state), (1, &FtState::Protected));
    assert_eq!(
        (ft.secondary, &ft.replicas[..]),
        (Some(id(2).0), &[VOL][..])
    );
    let calls = two.on_a.calls.lock().unwrap().clone();
    let want = [
        "start_secondary",
        "protect",
        "progress",
        "progress",
        "progress",
    ];
    assert_eq!(calls, want.map(|c| format!("{c} @seeding")));
    assert_eq!(*two.room.taken.lock().unwrap(), [VOL]);
    // 두 쪽 다 짝으로 돈다.
    two.a.advance(vm).await.unwrap();
    two.b.advance(vm).await.unwrap();
    assert_eq!(two.a.contact(vm), Some(Contact::Alive));
    assert_eq!(two.b.contact(vm), Some(Contact::Alive));
    assert!(two.on_a.side(vm).timed);

    // 이미 보호되면 다시 시작하지 않는다.
    two.protect(std::future::pending()).await.unwrap_err();
    assert_eq!(two.rig.ft(1), ft);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_secondary_that_stands_still_is_not_protection() {
    let two = Two::start().await;
    two.on_b.start.lock().unwrap().stalled = true;
    let why = two.protect(std::future::pending()).await.unwrap_err();
    assert_eq!(why, FtReason::GuestStalled);
    let state = FtState::Unprotected { reason: why };
    assert_eq!(two.rig.ft(1).state, state);
    two.nothing_left("나아가지 않음").await;
}

/// 시작하는 사이 손님이 꺼졌으면 보조를 띄우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_guest_that_stopped_is_not_paired() {
    let two = Two::start().await;
    let vm = two.rig.vm;
    // 혼자 도는 것까지 확인된 손님이 `Seed`를 적은 뒤에 꺼진다.
    *two.room.full.lock().unwrap() = true;
    two.protect(std::future::pending()).await.unwrap_err();
    two.a.advance(vm).await.unwrap();
    *two.room.full.lock().unwrap() = false;
    two.on_a.dead.lock().unwrap().push(vm);
    let why = two.protect(std::future::pending()).await.unwrap_err();
    assert!(why.to_string().contains("stopped"), "{why}");
    assert!(two.on_a.calls.lock().unwrap().is_empty());
    assert_ne!(two.rig.ft(1).state, FtState::Seeding);
}

/// 어느 단계에서 실패하거나 끊겨도 보조와 그 자리가 남지 않고, 주는 까닭과 함께 혼자 그대로 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_or_cancelled_start_leaves_nothing() {
    let two = Two::start().await;
    let vm = two.rig.vm;
    let reason = || match two.rig.ft(1).state {
        FtState::Unprotected { reason } => reason,
        other => panic!("{other:?}"),
    };

    *two.room.full.lock().unwrap() = true;
    two.protect(std::future::pending()).await.unwrap_err();
    assert_eq!(reason(), FtReason::NoRoom);
    two.nothing_left("자리 없음").await;
    *two.room.full.lock().unwrap() = false;

    two.on_b.start.lock().unwrap().refuses = Some("not enough space in /x");
    two.protect(std::future::pending()).await.unwrap_err();
    assert_eq!(reason(), FtReason::NoRoom);
    two.on_b.start.lock().unwrap().refuses = Some("bad volume");
    let why = two.protect(std::future::pending()).await.unwrap_err();
    assert!(why.to_string().contains("bad volume"), "{why}");
    assert_eq!(reason(), why);
    two.nothing_left("보조가 뜨지 않음").await;
    two.on_b.start.lock().unwrap().refuses = None;

    two.on_a.start.lock().unwrap().hangs = true;
    let why = two.protect(two.until_pairing()).await.unwrap_err();
    assert!(why.to_string().contains("cancelled"), "{why}");
    assert_eq!(reason(), why);
    two.nothing_left("취소").await;

    // 복사하는 중에 사용자가 푼다.
    two.on_a.sides.lock().unwrap().remove(&vm);
    let paused = async {
        two.until_pairing().await;
        let epoch = two.rig.ft(1).epoch;
        let pause = FtEvent::Pause { task: None };
        two.a.record(vm, epoch, pause).await.unwrap();
    };
    let (done, ()) = tokio::join!(two.protect(std::future::pending()), paused);
    done.unwrap_err();
    let ft = two.rig.ft(1);
    assert_eq!(ft.state, FtState::Paused { task: None });
    // 짝의 흔적은 기록을 본 걸음이 걷는다.
    two.a.advance(vm).await.unwrap();
    assert!(two.on_a.side(vm).log.ends_with(&["merge", "discard"]));
    two.rig.all_at(two.rig.nodes[0].revision()).await;
    two.b.advance(vm).await.unwrap();
    assert!(!two.b.knows(vm) && two.room.taken.lock().unwrap().is_empty());
    let resume = FtEvent::Resume { task: None };
    two.a.record(vm, ft.epoch, resume).await.unwrap();

    // 데몬이 다시 뜬다.
    two.on_a.sides.lock().unwrap().remove(&vm);
    tokio::select! {
        _ = two.protect(std::future::pending()) => panic!("끝나지 않아야 한다"),
        () = two.until_pairing() => {}
    }
    assert_eq!(two.rig.ft(1).state, FtState::Seeding);
    let again = Arc::new(FtManager::new(two.rig.nodes[0].clone(), two.on_a.clone()));
    again.running(&runtime(vm));
    again.advance(vm).await.unwrap();
    again.fail_start(vm, FtReason::failed("interrupted")).await;
    assert_eq!(reason(), FtReason::failed("interrupted"));
    let two = Two { a: again, ..two };
    two.nothing_left("데몬 재시작").await;

    // 그 뒤에도, 못 쓴 줄 안 시작이 늦게 적혔어도 다시 시작할 수 있다.
    two.rig.put(two.rig.ft(1).epoch + 1, FtState::Seeding).await;
    two.on_a.start.lock().unwrap().hangs = false;
    two.protect(std::future::pending()).await.unwrap();
    assert_eq!(two.rig.ft(1).state, FtState::Protected);
}

/// 기록이 주로 적은 노드가 그 회차를 말할 때만, 기록이 보조로 적은 노드가 띄운다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_recorded_primary_may_prepare() {
    let two = Two::start().await;
    let vm = two.rig.vm;
    two.rig.put(4, FtState::Seeding).await;
    let round = |epoch| FtRound { vm, epoch };
    two.b.prepare(id(3).0, round(4)).await.unwrap_err();
    two.b.prepare(id(1).0, round(3)).await.unwrap_err();
    let c = FtManager::new(two.rig.nodes[2].clone(), two.on_b.clone());
    let c = c.with_room(two.room.clone());
    c.prepare(id(1).0, round(4)).await.unwrap_err();
    FtSource::progress(&*two.b, id(3).0, round(4))
        .await
        .unwrap_err();
    assert!(two.on_b.calls.lock().unwrap().is_empty());
    for state in [
        FtState::Protected,
        FtState::Paused { task: None },
        solo(1, FtReason::PeerLost),
    ] {
        two.rig.put(4, state).await;
        two.b.prepare(id(1).0, round(4)).await.unwrap_err();
    }
    assert!(two.on_b.calls.lock().unwrap().is_empty());
    two.rig.put(4, FtState::Seeding).await;
    two.on_b.start.lock().unwrap().refuses = Some("no");
    two.b.prepare(id(1).0, round(4)).await.unwrap_err();
    two.on_b.start.lock().unwrap().refuses = None;
    two.on_b.calls.lock().unwrap().clear();
    assert!(two.room.launched.lock().unwrap().is_empty());
    assert_eq!(two.b.prepare(id(1).0, round(4)).await, Ok(LINKS));
    assert_eq!(*two.room.launched.lock().unwrap(), [(vm, 4)]);
    // 답을 잃고 다시 부른 것에 또 띄우지 않는다.
    two.b.prepare(id(1).0, round(4)).await.unwrap_err();
    assert_eq!(two.on_b.calls.lock().unwrap().len(), 1);
}

/// 진 보조를 다 치운 뒤에 새 보조를 띄운다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_secondary_waits_for_the_old_one_to_go() {
    let two = Two::start().await;
    let vm = two.rig.vm;
    two.b.take_seat(seat(vm, 2));
    two.rig.put(4, FtState::Seeding).await;
    let round = FtRound { vm, epoch: 4 };
    // 걸음과 겹쳐도 차례가 섞이지 않는다.
    let (links, stepped) = tokio::join!(two.b.prepare(id(1).0, round), two.b.advance(vm));
    links.unwrap();
    stepped.unwrap();
    two.b.advance(vm).await.unwrap();
    let side = two.on_b.side(vm);
    assert!(two.b.knows(vm) && !side.killed);
    let log = side.log;
    let at = |what| log.iter().rposition(|l| *l == what).unwrap();
    assert!(at("ungate") < at("start_secondary"), "{log:?}");
    assert!(at("kill") < at("discard") && at("discard") < at("ungate"));
}

/// 이긴 노드는 합치기 전에 VM과 디스크를 자기 것으로 옮겨 적고, 진 쪽의 디스크는 다음 보조의 것이 된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_winner_owns_the_vm_and_its_disks() {
    let two = Two::start().await;
    let (rig, vm) = (&two.rig, two.rig.vm);
    rig.put(4, FtState::Protected).await;
    let mut status = rig.vm(1).status;
    let hw = orbivisor_types::vm::RunningHardware::legacy(&rig.vm(1).spec);
    status.hardware = Some(hw);
    let write = rig.nodes[0].update_status::<VmSpec>(vm, &status).await;
    rig.all_at(write.unwrap()).await;
    two.b.take_seat(seat(vm, 4));
    two.room.taken.lock().unwrap().push(VOL);
    two.on_b.left.lock().unwrap().push(vm);
    let won = until("보조가 이어 가지 않음", || {
        two.on_b.side(vm).speaks()
    });
    let stepping = async {
        loop {
            two.b.advance(vm).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::select! { _ = won => {}, () = stepping => {} }
    two.b.advance(vm).await.unwrap();
    rig.all_at(rig.nodes[1].revision()).await;
    let now = rig.vm(1);
    let ft = now.status.ft.unwrap();
    assert_eq!((ft.primary, &ft.overlay), (id(2).0, &None));
    assert_eq!(ft.replicas, [rig.disk]);
    assert_eq!(now.spec.node, Some(id(2).0));
    assert_eq!(now.spec.disks[0].volume, "a-ft");
    assert_eq!(now.status.hardware.unwrap().disks[0].volume, "a-ft");
    assert_eq!(now.spec.ft.unwrap().secondary_node, Some(id(1).0));
    let label = |v: Uuid| {
        let v = rig.nodes[0].get::<VolumeSpec>(v).unwrap().unwrap();
        v.labels.get(FT_VM).cloned()
    };
    assert_eq!(label(VOL), None, "이제 사용자의 디스크다");
    assert_eq!(label(rig.disk), Some(vm.to_string()));
    // 이긴 쪽의 자리는 VM의 것으로 남는다.
    assert_eq!(*two.room.taken.lock().unwrap(), [VOL]);
}

/// 보호되지 않은 VM이 다른 노드로 옮겨졌으면 그 노드가 새 주가 되어 켠다. 기록이 정하는 중이면 옮겨졌어도 켜지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_moved_vm_starts_on_its_new_node() {
    let rig = Rig::start().await;
    let spec = runtime(rig.vm);
    let (c, _) = fake(&rig, 3);
    let ft = rig.put(4, FtState::Seeding).await;
    c.before_start(&spec).await.unwrap_err();
    assert_eq!(rig.ft(1), ft, "배정되지 않은 노드는 적지 못한다");
    let vm = rig.vm(1);
    let mut moved = vm.spec.clone();
    moved.node = Some(id(3).0);
    let write = rig.nodes[0].update_spec(rig.vm, Some(vm.revision), vm.labels, &moved);
    rig.all_at(write.await.unwrap()).await;
    c.before_start(&spec).await.unwrap();
    let now = rig.ft(3);
    assert_eq!((now.epoch, now.primary, now.secondary), (5, id(3).0, None));
    rig.put(8, FtState::Protected).await;
    c.before_start(&spec).await.unwrap_err();
    assert_eq!(rig.ft(1).state, FtState::Protected);
}

/// 호스트가 꺼지면 손님을 끄지 않고 상대에게 넘긴다. 넘긴 뒤에 돌아온다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_shutdown_hands_over() {
    let rig = Rig::start().await;
    rig.put(4, FtState::Protected).await;
    let ((a, on_a), (b, on_b)) = (fake(&rig, 1), fake(&rig, 2));
    let (vm, wire) = (rig.vm, Arc::new(Wire::default()));
    a.running(&runtime(vm));
    on_b.seats.lock().unwrap().push(seat(vm, 4));
    let (run_a, _run_b) = (wire.run(1, &a), wire.run(2, &b));
    until("이어지지 않음", || {
        on_a.side(vm).open && a.in_touch(vm)
    })
    .await;
    run_a.abort();
    let _ = run_a.await;
    a.hand_over().await;
    assert_eq!(rig.ft(1).primary, id(2).0);
    assert!(!rig.ft(1).last_failover.unwrap().planned);
    assert!(!on_a.side(vm).open && !on_a.side(vm).killed);
    until("보조가 이어 가지 않음", || on_b.side(vm).speaks()).await;
    until("진 쪽이 아직 이어졌다고 봄", || !a.in_touch(vm)).await;
}

/// 보조의 노드를 비우면 주가 풀고 혼자 돈다. 주의 노드를 비우면 손님을 끊지 않고 상대에게 넘기고, 못 넘기면 그대로 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn draining_moves_the_secondary_or_hands_over() {
    let rig = Rig::start().await;
    let vm = rig.vm;
    rig.put(4, FtState::Protected).await;
    let ((a, on_a), (b, on_b)) = (fake(&rig, 1), fake(&rig, 2));
    a.running(&runtime(vm));
    on_b.seats.lock().unwrap().push(seat(vm, 4));
    // 아직 상대를 듣지 못했다.
    a.yield_to_partner(vm).await.unwrap_err();
    let wire = Arc::new(Wire::default());
    let (_run_a, _run_b) = (wire.run(1, &a), wire.run(2, &b));
    until("이어지지 않음", || {
        on_a.side(vm).open && a.in_touch(vm)
    })
    .await;
    let maintenance = |n| {
        let node = json!({ "address": "127.0.0.1:1", "maintenance": true });
        let mut node: Node =
            Resource::new(format!("node-{n}"), serde_json::from_value(node).unwrap());
        node.id = id(n).0;
        node
    };
    let node = rig.nodes[0].create(&maintenance(1)).await.unwrap();
    rig.all_at(node).await;
    a.yield_to_partner(vm).await.unwrap();
    assert_eq!(
        (rig.ft(1).primary, rig.vm(1).spec.node),
        (id(2).0, Some(id(2).0))
    );
    assert!(rig.ft(1).last_failover.unwrap().planned);
    // 장애로 잃은 것이 아니다.
    assert_eq!(rig.ft(1).state, solo(2, FtReason::Drained));
    until("보조가 이어 가지 않음", || on_b.side(vm).speaks()).await;
    until("진 쪽이 남음", || on_a.side(vm).killed).await;

    let rig = Rig::start().await;
    let vm = rig.vm;
    rig.put(4, FtState::Protected).await;
    let ((a, on_a), (b, on_b)) = (fake(&rig, 1), fake(&rig, 2));
    a.running(&runtime(vm));
    on_b.seats.lock().unwrap().push(seat(vm, 4));
    let wire = Arc::new(Wire::default());
    let (_run_a, _run_b) = (wire.run(1, &a), wire.run(2, &b));
    until("이어지지 않음", || {
        on_a.side(vm).open && a.in_touch(vm)
    })
    .await;
    rig.nodes[0].create(&maintenance(2)).await.unwrap();
    until("풀지 않음", || {
        matches!(rig.ft(1).state, FtState::Solo { .. })
    })
    .await;
    let ft = rig.ft(1);
    let reason = FtReason::Drained;
    assert_eq!(
        ft.state,
        FtState::Solo {
            node: id(1).0,
            reason
        }
    );
    until("주가 혼자 돌지 않음", || on_a.side(vm).open).await;
    until("보조가 남음", || on_b.side(vm).killed).await;
    assert!(!on_a.side(vm).killed);
    assert_eq!(rig.vm(1).spec.node, Some(id(1).0));
}

/// 이중화를 끄면 손님은 끊기지 않고 보조는 물러나며, 보조의 볼륨은 놓인 뒤에야 지울 수 있다. 회차는 남는다. 다시 켜면 새 회차로 이어진다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_off_lets_the_pair_go() {
    let two = Two::start().await;
    let vm = two.rig.vm;
    let beating = two.beating();
    two.protect(std::future::pending()).await.unwrap();
    drop(beating);
    two.a.turn_off(vm).await.unwrap();
    two.rig.all_at(two.rig.nodes[0].revision()).await;
    assert_eq!(two.rig.vm(1).spec.ft, None);
    let clean = FtStatus {
        epoch: 1,
        ..FtStatus::new(id(1).0)
    };
    assert_eq!(two.rig.ft(1), clean);
    let mut free = Box::pin(two.b.until_free(vm, VOL));
    let early = tokio::time::timeout(Duration::from_millis(200), &mut free).await;
    assert!(early.is_err(), "보조가 아직 도는데 볼륨이 비었다고 한다");
    two.b.advance(vm).await.unwrap();
    free.await.unwrap();
    assert!(two.on_b.side(vm).killed && two.room.taken.lock().unwrap().is_empty());
    let side = two.on_a.side(vm);
    assert!(side.speaks() && side.alone && !side.killed, "{side:?}");
    let _beating = two.beating();
    two.protect(std::future::pending()).await.unwrap();
    assert_eq!(two.rig.ft(1).epoch, 2);
}

/// 합치기가 기다리는 시간보다 오래 걸려도 끝까지 해냈으면 껐다고 답한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_off_waits_for_a_long_merge() {
    let two = Two::start().await;
    let vm = two.rig.vm;
    let _beating = two.beating();
    two.protect(std::future::pending()).await.unwrap();
    *two.on_a.merge_takes.lock().unwrap() = Duration::from_secs(31);
    two.a.turn_off(vm).await.unwrap();
    assert_eq!(two.rig.vm(1).spec.ft, None);
}

/// 진 주의 디스크는 스펙에서 빠져 작업자가 찾지 못하므로, 물러난 관리자가 놓는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_loser_lets_go_of_its_disks() {
    let rig = Rig::start().await;
    rig.put(4, FtState::Protected).await;
    let room = Arc::new(Room::default());
    room.taken.lock().unwrap().push(rig.disk);
    let on_a = Arc::new(Fake::default());
    let a = FtManager::new(rig.nodes[0].clone(), on_a.clone()).with_room(room.clone());
    a.running(&runtime(rig.vm));
    let mut won = rig.manager(2).record(rig.vm, 4, claim(2)).await.unwrap();
    won.replicas = vec![rig.disk];
    rig.write(won).await;
    a.advance(rig.vm).await.unwrap();
    assert!(on_a.side(rig.vm).killed);
    assert!(room.taken.lock().unwrap().is_empty());
}

/// 이기자마자, 스펙을 옮기기 전에 이긴 노드도 죽었다. 옛 주는 옛 디스크로 켜지 않고, 이긴 노드가 돌아와 옮기고 합친 뒤에만 켠다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_die_right_after_a_failover() {
    let rig = Rig::start().await;
    rig.put(4, FtState::Protected).await;
    let spec = runtime(rig.vm);
    let (a, _) = fake(&rig, 1);
    let won = rig.manager(2).record(rig.vm, 4, claim(2)).await.unwrap();
    assert_eq!(won.overlay.as_ref().map(|o| o.node), Some(id(2).0));
    a.before_start(&spec).await.unwrap_err();
    // 옮기기 전에는 합쳤다고 적지 못한다.
    let early = rig.manager(2).record(rig.vm, 5, FtEvent::Merged).await;
    assert!(
        matches!(early, Err(RecordError::Refused(FtRefusal::NotYours))),
        "{early:?}"
    );

    let (b, on_b) = fake(&rig, 2);
    let _run = Arc::new(Wire::default()).run(2, &b);
    until("돌아온 노드가 옮기지 않음", || {
        rig.vm(2).spec.node == Some(id(2).0)
    })
    .await;
    let moved = rig.vm(2);
    assert_eq!(moved.spec.disks[0].volume, "a-ft");
    assert!(moved.status.ft.unwrap().overlay.is_some());
    assert!(on_b.side(rig.vm).log.is_empty(), "손님이 없다");
    b.before_start(&spec).await.unwrap();
    assert_eq!(on_b.side(rig.vm).log, ["merge_offline", "discard"]);
    assert_eq!(rig.ft(2).overlay, None);
}

/// 끄기 전에 짝을 풀면 보조는 이어 가지 않고 치워진다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_does_not_fail_over() {
    let two = Two::start().await;
    let (rig, vm) = (&two.rig, two.rig.vm);
    two.a.before_stop(vm).await.unwrap();
    rig.put(4, FtState::Protected).await;
    two.b.take_seat(seat(vm, 4));
    // 꺼졌는지와 상관없다. 손님이 스스로 꺼지면 QEMU가 이미 없다.
    two.a.before_stop(vm).await.unwrap();
    let ft = rig.ft(1);
    assert_eq!(ft.state, solo(1, FtReason::Stopped));
    assert_eq!((ft.epoch, &ft.last_failover), (5, &None));
    assert!(two.on_a.side(vm).speaks(), "짝의 흔적을 걷었다");
    two.a.before_stop(vm).await.unwrap();
    assert_eq!(rig.ft(1), ft, "한 번이면 된다");
    rig.all_at(rig.nodes[0].revision()).await;
    two.b.advance(vm).await.unwrap();
    assert!(two.on_b.side(vm).killed && !two.b.knows(vm));

    // 짝짓는 중이면 시작이 손을 뗀 뒤에 돌아온다.
    two.on_a.start.lock().unwrap().hangs = true;
    let done = Mutex::new(false);
    let start = async {
        two.protect(std::future::pending()).await.unwrap_err();
        *done.lock().unwrap() = true;
    };
    let stop = async {
        two.until_pairing().await;
        two.a.before_stop(vm).await.unwrap();
    };
    tokio::join!(start, stop);
    let state = FtState::Unprotected {
        reason: FtReason::Stopped,
    };
    assert_eq!(rig.ft(1).state, state);

    // 상대가 먼저 이어 갔으면 아무것도 쓰지 않는다. 기록할 수 없으면 끄지 못하게 한다.
    let ft = rig.put(20, FtState::Protected).await;
    rig.router.isolate(id(1));
    two.a.before_stop(vm).await.unwrap_err();
    rig.router.heal(id(1));
    rig.leader(&[1, 2, 3]).await;
    let now = rig.manager(2).record(vm, ft.epoch, claim(2)).await;
    if let Ok(won) = now {
        rig.all_at(rig.nodes[1].revision()).await;
        two.a.before_stop(vm).await.unwrap();
        assert_eq!(rig.ft(1), won);
    }
}

/// `n`번 노드의 관리자와 가짜 드라이버
fn fake(rig: &Rig, n: u64) -> (Arc<FtManager>, Arc<Fake>) {
    let driver = Arc::new(Fake::default());
    let cluster = rig.nodes[n as usize - 1].clone();
    (Arc::new(FtManager::new(cluster, driver.clone())), driver)
}

/// 두 관리자를 드라이버를 부르는 앞뒤마다 멈추고, 어느 쪽이 먼저 나아가는지의 모든 순서로 돌린다. 어느 때에도 밖에 말하는 쪽은 하나뿐이고,
/// 끝에는 이긴 쪽만 열려 있고 진 쪽의 QEMU는 없다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn never_two_open_gates() {
    const DECISIONS: u32 = 9;
    let rig = Arc::new(Rig::start().await);
    let sides = Arc::new([fake(&rig, 1), fake(&rig, 2)]);
    let at_once = Arc::new(Semaphore::new(12));
    let mut runs = tokio::task::JoinSet::new();
    for order in 0..1u32 << DECISIONS {
        let (rig, sides, at_once) = (rig.clone(), sides.clone(), at_once.clone());
        runs.spawn(async move {
            let _turn = at_once.acquire().await.unwrap();
            one_order(&rig, &sides, order, DECISIONS).await
        });
    }
    let mut won = [0, 0];
    while let Some(run) = runs.join_next().await {
        won[run.unwrap()] += 1;
    }
    assert!(
        won[0] > 0 && won[1] > 0,
        "두 쪽이 다 이겨 보아야 한다: {won:?}"
    );
}

async fn one_order(
    rig: &Rig,
    sides: &[(Arc<FtManager>, Arc<Fake>); 2],
    order: u32,
    decisions: u32,
) -> usize {
    let mut spec = vm_request("ft")["spec"].clone();
    spec["ft"] = json!({});
    let mut vm: Vm = Vm::new(format!("ft-{order}"), serde_json::from_value(spec).unwrap());
    let ft = FtStatus {
        epoch: 4,
        state: FtState::Protected,
        secondary: Some(id(2).0),
        replicas: vec![VOL],
        ..FtStatus::new(id(1).0)
    };
    vm.status.ft = Some(ft.clone());
    let vm_id = vm.id;
    rig.all_at(rig.nodes[0].create(&vm).await.unwrap()).await;

    let mut stops = Vec::new();
    for (n, (manager, driver)) in sides.iter().enumerate() {
        let (at, reached) = mpsc::unbounded_channel();
        let steps = Arc::new(Steps {
            go: Semaphore::new(0),
            at,
        });
        driver.steps.lock().unwrap().insert(vm_id, steps.clone());
        driver.left.lock().unwrap().push(vm_id);
        driver.edit(vm_id, "start", |s| s.open = n == 0);
        match n {
            0 => manager.running(&runtime(vm_id)),
            _ => manager.take_seat(seat(vm_id, 4)),
        }
        let (manager, driver) = (manager.clone(), driver.clone());
        let done = tokio::spawn(async move {
            driver.step(vm_id).await;
            loop {
                // 수백 개가 한꺼번에 묻느라 늦으면 데몬처럼 다시 한다.
                if let Err(e) = manager.advance(vm_id).await {
                    println!("다시: {e}");
                }
                let side = driver.side(vm_id);
                if side.killed || side.log.contains(&"discard") {
                    driver.steps.lock().unwrap().remove(&vm_id);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        stops.push((steps, reached, done));
    }
    let check = |when: &str| {
        let both = [sides[0].1.side(vm_id), sides[1].1.side(vm_id)];
        assert!(
            both.iter().filter(|s| s.speaks()).count() <= 1,
            "순서 {order:b}, {when}: {both:?}"
        );
    };
    // 첫 자리에 닿기를 기다린다.
    let mut running = [true, true];
    for (_, reached, _) in &mut stops {
        reached.recv().await.unwrap();
    }
    let mut taken = 0;
    while running != [false, false] {
        let want = if taken < decisions {
            (order >> taken & 1) as usize
        } else {
            usize::from(!running[0])
        };
        taken += 1;
        let n = if running[want] { want } else { 1 - want };
        let (steps, reached, done) = &mut stops[n];
        steps.go.add_permits(1);
        // 다음 자리나 끝까지
        let next = tokio::select! {
            biased;
            Some(()) = reached.recv() => true,
            r = done => {
                r.unwrap();
                false
            }
        };
        running[n] = next;
        check(&format!("걸음 {taken}"));
    }
    let winner = usize::from(rig.ft_of(1, vm_id).primary == id(2).0);
    let (w, l) = (
        &sides[winner].1.side(vm_id),
        &sides[1 - winner].1.side(vm_id),
    );
    assert!(w.speaks() && l.killed && !l.open, "{w:?} {l:?}");
    let now = rig.ft_of(winner as u64 + 1, vm_id);
    let node = id(winner as u64 + 1).0;
    assert_eq!(now.epoch, 5);
    assert!(matches!(now.state, FtState::Solo { node: n, .. } if n == node));
    assert_eq!(now.overlay, None, "합친 뒤에는 남은 것이 없다");
    assert_eq!(
        now.last_failover.map(|f| f.to),
        (winner == 1).then_some(node)
    );
    winner
}

/// 잠깐 끊겼다 이어진 주는 다시 열고, 기록을 쓸 수 없는 동안은 이기지 못하고 막혀 있다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_short_cut_opens_again() {
    let rig = Rig::start().await;
    rig.put(4, FtState::Protected).await;
    let (a, driver) = fake(&rig, 1);
    driver.edit(rig.vm, "start", |s| s.open = true);
    a.running(&runtime(rig.vm));
    a.advance(rig.vm).await.unwrap();
    rig.router.isolate(id(1));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    a.advance(rig.vm).await.unwrap_err();
    assert!(!driver.side(rig.vm).open, "상대를 잃으면 먼저 막는다");
    a.hear(id(2).0, &beat(rig.vm, 4, 5));
    a.advance(rig.vm).await.unwrap();
    assert!(driver.side(rig.vm).open);
    assert!(!driver.side(rig.vm).alone);
    // 답을 받지 못한 기록이 늦게 이길 수 있으므로, 이제는 상대가 다시 떠도 기다린다고 하지 않는다.
    let leaving = beat(rig.vm, 4, 6).map(|b| FtBeat { leaving: true, ..b });
    a.hear(id(2).0, &leaving);
    assert!(!a.beats_for(id(2).0)[0].waits);
}

/// 자기 QEMU가 죽은 쪽은 이어 가겠다고 쓰지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_guest_does_not_claim() {
    let rig = Rig::start().await;
    let ft = rig.put(4, FtState::Protected).await;
    let (b, driver) = fake(&rig, 2);
    b.take_seat(seat(rig.vm, 4));
    b.advance(rig.vm).await.unwrap();
    assert_eq!(b.beats_for(id(1).0).len(), 1);
    driver.dead.lock().unwrap().push(rig.vm);
    tokio::time::sleep(Duration::from_millis(1600)).await;
    b.advance(rig.vm).await.unwrap();
    assert_eq!(rig.ft(2), ft);
    assert!(b.beats_for(id(1).0).is_empty(), "박동도 멈춘다");
}

/// 꺼진 FT VM을 켜기 전: 기록이 이 노드의 것일 때만, 남은 덧씌움을 합치고 그것을 기록한 뒤에만 켠다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starting_needs_the_record() {
    let rig = Rig::start().await;
    let spec = runtime(rig.vm);
    let (a, driver) = fake(&rig, 1);
    a.before_start(&spec).await.unwrap();
    let base = rig.put(4, solo(1, FtReason::PeerLost)).await;
    a.before_start(&spec).await.unwrap();
    let (b, _) = fake(&rig, 2);
    b.before_start(&spec).await.unwrap_err();

    let overlay = Some(FtOverlay {
        node: id(1).0,
        disks: vec![VOL],
    });
    let replicas = vec![rig.disk];
    let won = FtStatus {
        overlay,
        replicas,
        ..base
    };
    rig.write(won).await;
    *driver.broken.lock().unwrap() = true;
    let why = a.before_start(&spec).await.unwrap_err();
    assert!(why.contains("bad overlay"), "{why}");
    assert!(rig.ft(1).overlay.is_some(), "못 합쳤으면 기록이 남는다");
    assert!(!driver.side(rig.vm).log.contains(&"discard"));
    *driver.broken.lock().unwrap() = false;
    a.before_start(&spec).await.unwrap();
    assert_eq!(rig.ft(1).overlay, None);
    assert!(
        driver
            .side(rig.vm)
            .log
            .ends_with(&["merge_offline", "discard"])
    );

    // 이중화하는 중에 꺼졌으면 보통 VM으로 켠다.
    rig.put(6, FtState::Seeding).await;
    a.before_start(&spec).await.unwrap();
    assert!(matches!(
        rig.ft(1).state,
        FtState::Unprotected {
            reason: FtReason::Failed { .. }
        }
    ));
}

/// 보호되던 주가 꺼졌으면 보조가 이어 갈 틈을 준 뒤에만 스스로 이어 간다고 쓰고 켠다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cold_start_lets_the_other_side_win() {
    let rig = Rig::start().await;
    let spec = runtime(rig.vm);
    let ft = rig.put(4, FtState::Protected).await;
    let (a, _) = fake(&rig, 1);
    a.before_start(&spec).await.unwrap_err();
    assert_eq!(rig.ft(1), ft);
    tokio::time::sleep(Duration::from_secs(10)).await;
    a.before_start(&spec).await.unwrap();
    assert_eq!(rig.ft(1).state, solo(1, FtReason::Restarted));
    // 보조가 이겼으면 아무리 기다려도 켜지 않는다.
    rig.write(FtStatus {
        primary: id(2).0,
        secondary: Some(id(1).0),
        ..ft
    })
    .await;
    a.before_start(&spec).await.unwrap_err();
}

/// 데몬이 다시 뜨면 맡았던 보조의 자리로 돌아가고, 기록이 가리키지 않는 것은 치운다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_orphan_secondary_is_removed() {
    let rig = Rig::start().await;
    let solo = |n| solo(n, FtReason::PeerLost);
    let failed = FtState::Unprotected {
        reason: FtReason::PeerLost,
    };
    // (기록의 회차와 상태, 자리의 회차, 남는지)
    for (epoch, state, held, stays) in [
        (4, FtState::Protected, 4, true),
        (4, FtState::Seeding, 4, true),
        (3, failed.clone(), 4, true),
        (4, failed, 4, false),
        (4, FtState::Paused { task: None }, 4, false),
        (5, solo(1), 4, false),
        (6, FtState::Protected, 4, false),
    ] {
        let (b, driver) = fake(&rig, 2);
        let ft = rig.put(epoch, state).await;
        driver.seats.lock().unwrap().push(seat(rig.vm, held));
        b.resume().await;
        b.advance(rig.vm).await.unwrap();
        let side = driver.side(rig.vm);
        assert_eq!(side.killed, !stays, "{ft:?}: {side:?}");
        assert_eq!(b.knows(rig.vm), stays, "{ft:?}");
        assert!(
            stays || side.log.ends_with(&["kill", "discard", "ungate"]),
            "{side:?}"
        );
        assert!(!side.open);
        assert_eq!(rig.ft(2), ft);
    }
    // 지운 VM의 보조
    let gone = Uuid::now_v7();
    let (b, driver) = fake(&rig, 2);
    driver.seats.lock().unwrap().push(seat(gone, 4));
    b.resume().await;
    b.advance(gone).await.unwrap();
    assert!(driver.side(gone).killed);

    // 두 쪽이 다 꺼졌다. 관리자가 이 노드로 이어 가게 할 수 있으므로 자리를 지우지 않는다. 기록이 옮겨 갔으면 지운다.
    for (epoch, state, stays) in [
        (4, FtState::Protected, true),
        (5, FtState::Protected, false),
        (5, solo(1), false),
    ] {
        rig.put(epoch, state).await;
        let (b, driver) = fake(&rig, 2);
        driver.seats.lock().unwrap().push(seat(rig.vm, 4));
        driver.dead.lock().unwrap().push(rig.vm);
        b.resume().await;
        let log = driver.side(rig.vm).log;
        assert_eq!(!log.contains(&"discard"), stays, "{epoch}: {log:?}");
    }

    // 이긴 뒤 다 합치기 전에 꺼졌으면 덧씌움을 남긴다. 돌고 있으면 이어서 합친다.
    let won = FtStatus {
        overlay: Some(FtOverlay {
            node: id(2).0,
            disks: vec![VOL],
        }),
        primary: id(2).0,
        secondary: Some(id(1).0),
        epoch: 5,
        state: solo(2),
        replicas: vec![],
        last_failover: None,
    };
    let paused = FtState::Paused { task: None };
    for (state, runs) in [(solo(2), false), (solo(2), true), (paused, true)] {
        rig.write(FtStatus {
            state,
            ..won.clone()
        })
        .await;
        let (b, driver) = fake(&rig, 2);
        driver.seats.lock().unwrap().push(seat(rig.vm, 4));
        if !runs {
            driver.dead.lock().unwrap().push(rig.vm);
        }
        b.resume().await;
        b.advance(rig.vm).await.unwrap();
        let log = driver.side(rig.vm).log;
        match runs {
            true => assert_eq!(log, ["take_over", "alone", "merge", "discard"]),
            false => assert!(log.is_empty(), "{log:?}"),
        }
        assert_eq!(rig.ft(2).overlay.is_none(), runs);
    }
}

/// 두 쪽이 다 꺼진 뒤 관리자가 보조로 이어 가게 했다: 보조의 노드가 VM과 디스크를 맡고, 합칠 것을 본 뒤 켠다. 돌아온 옛 주는 켜지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_secondary_starts_when_an_administrator_says_so() {
    let k = Keeping::start().await;
    let (rig, spec) = (&k.two.rig, runtime(k.two.rig.vm));
    let ft = rig.put(4, FtState::Protected).await;
    let (b, on_b) = (&k.two.b, &k.two.on_b);
    on_b.seats.lock().unwrap().push(seat(rig.vm, 4));
    on_b.dead.lock().unwrap().push(rig.vm);
    b.resume().await;
    b.before_start(&spec).await.unwrap_err();
    let taken = orbivisor_types::ft::step(&ft, id(2).0, 4, &{
        FtEvent::Claim {
            node: id(2).0,
            disks: vec![rig.disk],
            reason: FtReason::Restarted,
        }
    });
    rig.write(taken.unwrap()).await;
    b.before_start(&spec).await.unwrap();
    let log = on_b.side(rig.vm).log;
    assert!(log.ends_with(&["merge_offline", "discard"]), "{log:?}");
    assert_eq!(rig.vm(1).spec.node, Some(id(2).0));
    assert_eq!(rig.ft(1).overlay, None);
    let (a, _) = fake(rig, 1);
    // 옮겨진 뒤에는 옛 노드가 켤 VM이 아니다. 물어도 자기 것으로 적지 못한다.
    a.before_start(&spec).await.unwrap_err();
    assert_eq!(rig.ft(1).primary, id(2).0);
}

/// 두 관리자를 바로 잇는다. `cut`이면 서로 듣지 못한다.
#[derive(Default)]
struct Wire {
    ends: Mutex<HashMap<Uuid, Arc<FtManager>>>,
    cut: Mutex<bool>,
}

struct End(Arc<Wire>, Uuid);

#[async_trait]
impl FtLink for End {
    async fn beat(&self, to: Uuid, beats: Vec<FtBeat>) -> Result<Vec<FtBeat>, String> {
        use orbivisor_peer::FtSource;
        let peer = self.0.ends.lock().unwrap().get(&to).cloned();
        match peer {
            Some(peer) if !*self.0.cut.lock().unwrap() => Ok(peer.beat(self.1, beats).await),
            _ => Err("cut".into()),
        }
    }
    async fn progress(&self, _: Uuid, _: FtRound) -> FtProgressReply {
        unreachable!()
    }
}

impl Wire {
    fn run(self: &Arc<Self>, n: u64, m: &Arc<FtManager>) -> tokio::task::JoinHandle<()> {
        let me = id(n).0;
        self.ends.lock().unwrap().insert(me, m.clone());
        tokio::spawn(m.clone().run(Arc::new(End(self.clone(), me))))
    }
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) -> Duration {
    let from = tokio::time::Instant::now();
    while !ok() {
        assert!(from.elapsed() < Duration::from_secs(10), "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    from.elapsed()
}

/// 주의 데몬이 멈춘 사이 보조가 이긴다. 멈춘 데몬이 깨어나면 다시 말하지 않고 자기 QEMU를 죽인다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loser_that_wakes_up_dies() {
    let rig = Rig::start().await;
    let ft = rig.put(4, FtState::Protected).await;
    let ((a, on_a), (b, on_b)) = (fake(&rig, 1), fake(&rig, 2));
    let (vm, wire) = (rig.vm, Arc::new(Wire::default()));
    a.running(&runtime(vm));
    on_b.seats.lock().unwrap().push(seat(vm, 4));
    let (run_a, _run_b) = (wire.run(1, &a), wire.run(2, &b));
    // 이어져 있는 동안은 아무 일도 없다.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(rig.ft(1), ft);
    assert!(on_a.side(vm).open && !on_b.side(vm).open);
    assert!(on_a.refreshed.lock().unwrap().len() >= 5);
    assert!(on_b.refreshed.lock().unwrap().is_empty());

    run_a.abort();
    wire.ends.lock().unwrap().remove(&id(1).0);
    let took = until("보조가 이어 가지 않음", || on_b.side(vm).speaks()).await;
    println!("데몬이 멈춘 뒤 {took:?}에 이어 감");
    assert!(
        took >= Duration::from_millis(1200),
        "너무 일찍 이어 감: {took:?}"
    );
    assert!(on_a.side(vm).open, "멈춘 데몬은 막지 못한다");
    // 혼자가 된 쪽의 문은 데몬이 새로 고치지 않아도 열려 있다.
    assert!(!on_b.side(vm).timed && on_a.side(vm).timed);
    // 진 쪽의 디스크가 다음 보조의 디스크다.
    assert_eq!(rig.ft(2).replicas, [rig.disk]);
    tokio::time::sleep(BEAT_EVERY * 3).await;
    assert!(on_b.refreshed.lock().unwrap().is_empty());

    // 멈췄다 깨어난 같은 데몬: 듣지 못한 지 오래이므로 새로 고치지 않고 물러난다.
    let refreshed = on_a.refreshed.lock().unwrap().len();
    let run_a = wire.run(1, &a);
    until("진 쪽이 죽지 않음", || on_a.side(vm).killed).await;
    until("다 놓지 않음", || !a.knows(vm)).await;
    assert_eq!(on_a.refreshed.lock().unwrap().len(), refreshed);
    assert!(
        on_a.side(vm)
            .log
            .ends_with(&["close", "kill", "discard", "ungate"])
    );
    run_a.abort();

    // 새로 뜬 데몬: reconciler가 다시 붙은 QEMU를 알려도 같다.
    let (a, on_a) = fake(&rig, 1);
    on_a.edit(vm, "start", |s| s.open = true);
    a.running(&runtime(vm));
    let _run_a = wire.run(1, &a);
    until("진 쪽이 죽지 않음", || on_a.side(vm).killed).await;
    assert!(on_a.refreshed.lock().unwrap().is_empty());
    assert!(on_b.side(vm).speaks());
    assert_eq!(rig.ft(1).state, solo(2, FtReason::PeerLost));
}

/// 과반이 아는 기록을 볼 수 없으면 켜지도 죽이지도 않는다. 뒤처진 저장소에는 상대가 이긴 것이 보이지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lagging_store_neither_starts_nor_kills() {
    let rig = Rig::start().await;
    rig.put(4, solo(1, FtReason::PeerLost)).await;
    let (a, on_a) = fake(&rig, 1);
    let (b, on_b) = fake(&rig, 2);
    rig.router.isolate(id(1));
    let why = a.before_start(&runtime(rig.vm)).await.unwrap_err();
    assert!(why.contains("cannot confirm"), "{why}");
    assert!(on_a.side(rig.vm).log.is_empty());
    rig.router.heal(id(1));
    rig.leader(&[1, 2, 3]).await;
    a.before_start(&runtime(rig.vm)).await.unwrap();

    rig.router.isolate(id(2));
    b.take_seat(seat(rig.vm, 4));
    b.advance(rig.vm).await.unwrap_err();
    assert_eq!(on_b.side(rig.vm).log, ["close"], "막은 채 기다린다");
    rig.router.heal(id(2));
    rig.leader(&[1, 2, 3]).await;
    b.advance(rig.vm).await.unwrap();
    assert!(on_b.side(rig.vm).killed);
}

/// 데몬이 다시 뜨는 동안 보호는 그대로다: 떠난다는 말을 들은 상대가 기다리고, 주의 ARP는 상대가 기다림을 그만두기 전까지만 살아 있다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_planned_restart_keeps_the_protection() {
    planned_restart(false).await;
}

/// 그 사이 QEMU가 끊겼다고 해도 주의 ARP가 살아 있는 동안은 보조가 이기지 않고, 주의 데몬이 돌아온 뒤에 이긴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pair_that_ends_during_a_restart_waits_for_the_daemon() {
    planned_restart(true).await;
}

async fn planned_restart(ends: bool) {
    let rig = Rig::start().await;
    let ft = rig.put(4, FtState::Protected).await;
    let ((a, on_a), (b, on_b)) = (fake(&rig, 1), fake(&rig, 2));
    let (vm, wire) = (rig.vm, Arc::new(Wire::default()));
    a.running(&runtime(vm));
    on_b.seats.lock().unwrap().push(seat(vm, 4));
    let (run_a, _run_b) = (wire.run(1, &a), wire.run(2, &b));
    until("이어지지 않음", || on_a.side(vm).open).await;

    run_a.abort();
    let _ = run_a.await;
    a.leave(&End(wire.clone(), id(1).0)).await;
    let (_, keep) = on_a.refreshed.lock().unwrap().last().unwrap().clone();
    assert!(
        keep > Duration::from_secs(10) && keep < RESTART_GRACE,
        "{keep:?}"
    );
    wire.ends.lock().unwrap().remove(&id(1).0);
    if ends {
        on_b.left.lock().unwrap().push(vm);
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(rig.ft(1), ft);
    assert!(!on_b.side(vm).open);

    let (a, on_a) = fake(&rig, 1);
    a.running(&runtime(vm));
    let _run_a = wire.run(1, &a);
    if ends {
        until("보조가 이어 가지 않음", || on_b.side(vm).speaks()).await;
        until("진 쪽이 죽지 않음", || on_a.side(vm).killed).await;
        assert_eq!(rig.ft(2).state, solo(2, FtReason::LinkLost));
        return;
    }
    until("돌아온 주가 열지 않음", || on_a.side(vm).open).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(rig.ft(1), ft);
    assert!(!on_b.side(vm).open && !on_a.side(vm).killed);
}

/// 보조의 데몬이 다시 뜨는 중이면 주는 박동을 기다려 주지만, QEMU가 끊겼다고 알리면 곧바로 이어 간다. 까닭도 남긴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_primary_goes_on_when_its_qemu_ends_the_pair() {
    let rig = Rig::start().await;
    let ft = rig.put(4, FtState::Protected).await;
    let (a, on_a) = fake(&rig, 1);
    a.running(&runtime(rig.vm));
    a.advance(rig.vm).await.unwrap();
    // 새로 뜬 데몬은 상대가 같은 회차임을 듣기 전에 열지 않는다.
    assert!(!on_a.side(rig.vm).open);
    let leaving = beat(rig.vm, 4, 1).map(|b| FtBeat { leaving: true, ..b });
    a.hear(id(2).0, &leaving);
    a.advance(rig.vm).await.unwrap();
    assert!(on_a.side(rig.vm).open && on_a.side(rig.vm).timed);
    assert_eq!(rig.ft(1), ft);
    on_a.left.lock().unwrap().push(rig.vm);
    a.advance(rig.vm).await.unwrap();
    assert_eq!(rig.ft(1).state, solo(1, FtReason::LinkLost));
    assert!(on_a.side(rig.vm).speaks() && !on_a.side(rig.vm).timed);
}

/// QEMU를 다루지 못하는 쪽은 박동하지 않아 상대가 이어 가게 한다. 다시 붙으면 자리로 돌아간다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_guest_out_of_reach_does_not_beat() {
    let rig = Rig::start().await;
    let ft = rig.put(4, FtState::Protected).await;
    let (b, on_b) = fake(&rig, 2);
    on_b.seats.lock().unwrap().push(seat(rig.vm, 4));
    *on_b.unattached.lock().unwrap() = true;
    b.resume().await;
    for _ in 0..2 {
        b.advance(rig.vm).await.unwrap_err();
        assert!(b.beats_for(id(1).0).is_empty());
    }
    *on_b.unattached.lock().unwrap() = false;
    b.advance(rig.vm).await.unwrap();
    assert_eq!(b.beats_for(id(1).0).len(), 1);

    // 도는 중에 놓친 주는 막고 멈춘다. 상대가 이겼으면 다루지 못해도 죽인다.
    let (a, on_a) = fake(&rig, 1);
    a.running(&runtime(rig.vm));
    a.advance(rig.vm).await.unwrap();
    a.hear(id(2).0, &beat(rig.vm, 4, 1));
    a.advance(rig.vm).await.unwrap();
    assert!(on_a.side(rig.vm).open);
    *on_a.unattached.lock().unwrap() = true;
    a.advance(rig.vm).await.unwrap_err();
    assert!(!on_a.side(rig.vm).open && a.beats_for(id(2).0).is_empty());
    assert_eq!(rig.ft(1), ft);
    let won = b.record(rig.vm, 4, claim(2)).await.unwrap();
    assert_eq!(won.epoch, 5);
    a.advance(rig.vm).await.unwrap();
    assert!(on_a.side(rig.vm).killed);
}

/// 풀거나 실패한 뒤 주의 QEMU에 남은 짝은 풀릴 때까지 다시 푼다. 짝 없는 COLO는 손님의 말을 붙잡는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn letting_go_is_finished_even_after_a_failure() {
    let rig = Rig::start().await;
    let failed = FtState::Unprotected {
        reason: FtReason::NoRoom,
    };
    for state in [FtState::Paused { task: None }, failed] {
        rig.put(4, state.clone()).await;
        let (a, on_a) = fake(&rig, 1);
        a.running(&runtime(rig.vm));
        *on_a.stuck.lock().unwrap() = 1;
        a.advance(rig.vm).await.unwrap_err();
        assert!(!on_a.side(rig.vm).speaks(), "{state:?}");
        a.advance(rig.vm).await.unwrap();
        let side = on_a.side(rig.vm);
        assert!(side.speaks() && !side.timed, "{state:?}: {side:?}");
        a.advance(rig.vm).await.unwrap();
        assert_eq!(on_a.side(rig.vm).log, side.log, "한 번이면 된다");
        assert_eq!(rig.ft(1).state, state);
    }
}

/// 관리자가 VM을 다시 이중화할 수 있는 클러스터: 보조를 받을 수 있는 노드 셋과 켜져 있는 VM. 이중화 Task는 만들어지기만 한다.
struct Keeping {
    two: Two,
    link: Direct,
    now: Instant,
}

impl Keeping {
    async fn start() -> Self {
        let two = Two::start().await;
        let rig = &two.rig;
        let pool = json!({ "backend": { "kind": "dir", "path": "/p" } });
        let pool: StoragePool = Resource::new("p", serde_json::from_value(pool).unwrap());
        rig.nodes[0].create(&pool).await.unwrap();
        for n in 1..=3 {
            let spec = json!({ "address": "127.0.0.1:1" });
            let mut node: Node =
                Resource::new(format!("node-{n}"), serde_json::from_value(spec).unwrap());
            node.id = id(n).0;
            rig.nodes[0].create(&node).await.unwrap();
            let status = json!({
                "online": true, "cpus": 8, "memory_mib": 65536, "hypervisor": "mock", "bridges": [], "arch": "aarch64",
                "pools": { "p": { "pool_id": pool.id, "ready": true } }, "ft": { "ready": true, "qemu": "q" },
            });
            let mut status: NodeStatus = serde_json::from_value(status).unwrap();
            status.features = FEATURES.iter().map(|f| f.to_string()).collect();
            let write = rig.nodes[0].update_status::<NodeSpec>(node.id, &status);
            write.await.unwrap();
        }
        let mut vm = rig.vm(1);
        vm.spec.ft = Some(Default::default());
        vm.spec.power = PowerState::Running;
        let write = rig.nodes[0].update_spec(rig.vm, None, vm.labels, &vm.spec);
        write.await.unwrap();
        vm.status.phase = VmPhase::Running;
        let write = rig.nodes[0].update_status::<VmSpec>(rig.vm, &vm.status);
        rig.all_at(write.await.unwrap()).await;
        Self {
            link: Direct(two.b.clone()),
            now: Instant::now(),
            two,
        }
    }

    /// `n`번 노드의 관리자가 시작한 뒤 `secs`초에 할 일을 한다.
    async fn keep(&self, n: u64, secs: u64) {
        let rig = &self.two.rig;
        let m = [&self.two.a, &self.two.b][n as usize - 1];
        rig.all_at(rig.nodes[0].revision()).await;
        let at = self.now + Duration::from_secs(secs);
        m.keep(&self.link, at).await;
        rig.all_at(rig.nodes[n as usize - 1].revision()).await;
    }

    /// 만들어진 이중화 Task(만든 차례)와 그 노드
    fn starts(&self) -> Vec<(Uuid, Uuid)> {
        let (_, mut tasks) = self.two.rig.nodes[0].list::<TaskSpec>().unwrap();
        tasks.retain(|t| t.spec.op == TaskOp::VmFtProtect);
        tasks.sort_by_key(|t| t.id);
        assert!(tasks.iter().all(|t| t.spec.target == self.two.rig.vm));
        tasks.iter().map(|t| (t.id, t.spec.node)).collect()
    }

    async fn finish(&self, task: Uuid, state: TaskState, secs: u64) {
        let ahead = self.now + Duration::from_secs(secs) - Instant::now();
        let status = TaskStatus {
            finished_at: Some(orbivisor_types::task::now_ms() + ahead.as_millis() as u64),
            ..TaskStatus::finished(state, None, None)
        };
        let rig = &self.two.rig;
        let write = rig.nodes[0].update_status::<TaskSpec>(task, &status).await;
        rig.all_at(write.unwrap()).await;
    }

    async fn node(&self, n: u64, change: impl Fn(&mut Node)) {
        let rig = &self.two.rig;
        let mut node = rig.nodes[0].get::<NodeSpec>(id(n).0).unwrap().unwrap();
        change(&mut node);
        let write = rig.nodes[0].update_status::<NodeSpec>(node.id, &node.status);
        rig.all_at(write.await.unwrap()).await;
    }

    fn why(&self) -> String {
        match self.two.rig.ft(1).state {
            FtState::Unprotected { reason } | FtState::Solo { reason, .. } => reason.to_string(),
            state => panic!("{state:?}"),
        }
    }

    /// 보호되던 VM의 주가 죽어 노드 2가 이어 간다.
    async fn fail_over(&self) {
        let two = &self.two;
        let beating = two.beating();
        two.protect(std::future::pending()).await.unwrap();
        drop(beating);
        two.on_a.dead.lock().unwrap().push(two.rig.vm);
        let deadline = Instant::now() + Duration::from_secs(10);
        while two.rig.vm(2).spec.node != Some(id(2).0) || !two.on_b.side(two.rig.vm).speaks() {
            assert!(Instant::now() < deadline, "이어 가지 않음");
            two.b.advance(two.rig.vm).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        two.b.advance(two.rig.vm).await.unwrap();
    }
}

/// 켜진 VM은 첫 기록을 쓰고 저절로 이중화를 시작한다. 도는 Task가 있으면 더 만들지 않는다. 넘어간 뒤에는 이긴 노드가 다시 시작한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn protects_itself_after_boot_and_after_a_failover() {
    let k = Keeping::start().await;
    let vm = k.two.rig.vm;
    k.two.a.advance(vm).await.unwrap();
    k.keep(1, 0).await;
    assert_eq!(k.two.rig.ft(1), FtStatus::new(id(1).0));
    // 혼자 도는 것이 확인되기 전에는 시작하지 않는다.
    k.keep(1, 1).await;
    assert_eq!(k.starts(), []);
    k.two.a.advance(vm).await.unwrap();
    for secs in [5, 10] {
        k.keep(1, secs).await;
        assert_eq!(k.starts().len(), 1);
    }
    let first = k.starts()[0];
    assert_eq!(first.1, id(1).0);
    k.finish(first.0, TaskState::Succeeded, 10).await;
    k.fail_over().await;
    k.keep(1, 100).await;
    assert_eq!(k.starts().len(), 1, "진 노드가 시작한다");
    // 100초에 처음 보고, 막 죽은 노드가 온라인으로 보이는 동안을 기다린다.
    k.keep(2, 100).await;
    assert_eq!(k.starts().len(), 1);
    k.keep(2, 116).await;
    assert_eq!(k.starts()[1].1, id(2).0);
}

/// 도는 VM에 켰으면 이중화용 QEMU로 다시 뜰 때까지 기다린다. 디스크를 헛되이 복사하지 않고, 앞서 적힌 실패도 기다림으로 바로잡는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waits_for_the_restart_of_a_vm_on_the_normal_qemu() {
    let k = Keeping::start().await;
    let vm = k.two.rig.vm;
    let reason = FtReason::Failed {
        message: "migration failed".into(),
    };
    k.two.rig.put(3, FtState::Unprotected { reason }).await;
    k.two.a.advance(vm).await.unwrap();
    *k.two.on_a.plain.lock().unwrap() = true;
    for secs in [5, 10] {
        k.keep(1, secs).await;
        assert_eq!(k.starts(), []);
        assert_eq!(k.why(), FtReason::Waiting.to_string());
    }
    *k.two.on_a.plain.lock().unwrap() = false;
    k.keep(1, 15).await;
    assert_eq!(k.starts().len(), 1);
}

/// 실패가 이어지면 1분, 2분으로 늦춘다. 사용자가 되돌리면 곧 한다. 둘 노드가 없으면 Task를 만들지 않고 까닭을 적고, 생기면 곧 시작한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backs_off_and_says_why() {
    let k = Keeping::start().await;
    let vm = k.two.rig.vm;
    k.keep(1, 0).await;
    k.two.a.advance(vm).await.unwrap();
    for n in [2, 3] {
        k.node(n, |node| node.status.ft.as_mut().unwrap().ready = false)
            .await;
    }
    k.keep(1, 5).await;
    assert_eq!(k.starts(), []);
    assert!(
        k.why().contains("cannot run fault tolerant VMs"),
        "{}",
        k.why()
    );
    let noted = k.two.rig.nodes[0].revision();
    k.keep(1, 10).await;
    assert_eq!(
        k.two.rig.nodes[0].revision(),
        noted,
        "같은 까닭을 또 적는다"
    );
    k.node(3, |node| node.status.ft.as_mut().unwrap().ready = true)
        .await;
    k.keep(1, 15).await;
    assert_eq!(k.starts().len(), 1);

    let fail = async |secs| {
        let last = k.starts().last().unwrap().0;
        k.two.a.note(vm, FtReason::failed("disk full")).await;
        k.finish(last, TaskState::Failed, secs).await;
    };
    fail(20).await;
    assert_eq!(k.why(), "disk full");
    k.keep(1, 75).await;
    assert_eq!(k.starts().len(), 1, "1분이 안 됐다");
    k.keep(1, 82).await;
    assert_eq!(k.starts().len(), 2);
    fail(90).await;
    k.keep(1, 200).await;
    assert_eq!(k.starts().len(), 2, "2분이 안 됐다");
    k.keep(1, 212).await;
    assert_eq!(k.starts().len(), 3);
    fail(220).await;
    let (a, epoch) = (&k.two.a, k.two.rig.ft(1).epoch);
    let pause = FtEvent::Pause { task: None };
    a.record(vm, epoch, pause).await.unwrap();
    let resume = FtEvent::Resume { task: None };
    a.record(vm, epoch, resume).await.unwrap();
    k.two.a.advance(vm).await.unwrap();
    k.keep(1, 221).await;
    assert_eq!(k.starts().len(), 4, "되돌렸는데 기다린다");
}

/// 꺼진 옛 짝을 1분 기다린다. 그 사이 돌아오면 곧, 아니면 1분 뒤에 다른 노드로 시작한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waits_for_the_old_partner_first() {
    for returns in [true, false] {
        let k = Keeping::start().await;
        k.fail_over().await;
        k.node(1, |node| node.status.online = false).await;
        for secs in [0, 20, 55] {
            k.keep(2, secs).await;
            assert_eq!(k.starts(), [], "{secs}초");
        }
        if returns {
            k.node(1, |node| node.status.online = true).await;
        }
        k.keep(2, 56).await;
        assert_eq!(k.starts().len(), usize::from(returns));
        k.keep(2, 61).await;
        assert_eq!(k.starts().len(), 1);
    }
}

/// 못 쓴 줄 안 `Seeding`이 늦게 적혀 도는 Task가 없으면, 실패로 적고 다시 시작한다. 도는 Task가 있으면 두고 본다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_without_its_task_is_not_left_behind() {
    let k = Keeping::start().await;
    let vm = k.two.rig.vm;
    k.two.rig.put(3, FtState::Seeding).await;
    let spec = TaskSpec {
        op: TaskOp::VmFtProtect,
        target: vm,
        node: id(1).0,
    };
    let task: Task = Resource::new("start", spec);
    k.two.rig.nodes[0].create(&task).await.unwrap();
    k.keep(1, 0).await;
    assert_eq!(k.two.rig.ft(1).state, FtState::Seeding);
    k.finish(task.id, TaskState::Failed, 1).await;
    k.keep(1, 5).await;
    assert!(k.why().contains("interrupted"), "{}", k.why());
    k.two.a.advance(vm).await.unwrap();
    k.keep(1, 70).await;
    assert_eq!(k.starts().len(), 2);
}

/// 보호된 뒤 한쪽만 15초 동안 그대로면 나아가는 쪽이 이어 간다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_guest_ends_the_pair() {
    for primary in [false, true] {
        let k = Keeping::start().await;
        let two = &k.two;
        let _beating = two.beating();
        two.protect(std::future::pending()).await.unwrap();
        k.keep(1, 0).await;
        k.keep(1, 60).await;
        let driver = [&two.on_b, &two.on_a][usize::from(primary)];
        driver.start.lock().unwrap().stalled = true;
        for secs in [65, 70, 75] {
            k.keep(1, secs).await;
            assert_eq!(two.rig.ft(1).state, FtState::Protected, "{secs}초");
        }
        k.keep(1, 80).await;
        if primary {
            let ft = two.rig.ft(1);
            assert!(matches!(ft.state, FtState::Solo { node, .. } if node == id(2).0));
            assert_eq!(two.rig.vm(1).spec.node, Some(id(2).0));
            assert!(two.on_b.side(two.rig.vm).speaks());
            continue;
        }
        assert_eq!(two.rig.ft(1).state, solo(1, FtReason::GuestStalled));
        assert!(two.on_a.side(two.rig.vm).speaks());
        // 짝 자체가 문제였으니 곧바로 다시 하지 않는다.
        k.keep(1, 85).await;
        k.keep(1, 140).await;
        assert_eq!(k.starts(), []);
        k.keep(1, 146).await;
        assert_eq!(k.starts().len(), 1);
    }
}

/// 두 쪽 다 그대로면 쉬는 손님이다. 오래 쉬다 깨어날 때 한쪽을 먼저 보아도 멈춘 것이 아니다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_idle_guest_does_not() {
    let k = Keeping::start().await;
    let two = &k.two;
    let _beating = two.beating();
    two.protect(std::future::pending()).await.unwrap();
    let still = |a: bool, b: bool| {
        two.on_a.start.lock().unwrap().stalled = a;
        two.on_b.start.lock().unwrap().stalled = b;
    };
    k.keep(1, 0).await;
    still(true, true);
    for secs in [5, 30, 60] {
        k.keep(1, secs).await;
    }
    still(false, true);
    k.keep(1, 65).await;
    still(false, false);
    k.keep(1, 70).await;
    k.keep(1, 90).await;
    // 한 번 뒤처졌다가 따라잡았으면 다시 뒤처질 때 처음부터 센다.
    still(false, true);
    k.keep(1, 95).await;
    k.keep(1, 100).await;
    assert_eq!(two.rig.ft(1).state, FtState::Protected);
}

/// 보조의 덧씌움에 남은 자리가 1GiB 아래면 다 차기 전에 푼다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_filling_overlay_ends_the_pair() {
    let k = Keeping::start().await;
    let two = &k.two;
    let _beating = two.beating();
    two.protect(std::future::pending()).await.unwrap();
    let left = |bytes| two.on_b.start.lock().unwrap().overlay_left = Some(bytes);
    left(1 << 30);
    k.keep(1, 0).await;
    assert_eq!(two.rig.ft(1).state, FtState::Protected);
    left((1 << 30) - 1);
    k.keep(1, 5).await;
    assert_eq!(two.rig.ft(1).state, solo(1, FtReason::NoRoom));
}

/// 계획 205: 신뢰된 노드에서만 돌 VM의 보조 노드가 신뢰를 잃으면 짝을 풀고, 주의 노드가 잃으면 보조에게 넘긴다. 요구가 없는 VM은 그대로다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_untrusted_node_leaves_the_pair() {
    use orbivisor_types::host_trust::{NodeTrust, NodeTrustSpec, TrustVerdict};
    use orbivisor_types::settings::{SETTINGS_NAME, Settings, SettingsSpec};
    for lost in [1, 2] {
        let k = Keeping::start().await;
        let (two, rig) = (&k.two, &k.two.rig);
        let _beating = two.beating();
        two.protect(std::future::pending()).await.unwrap();
        let settings = json!({ "host_trust": { "mode": "audit" } });
        let settings: SettingsSpec = serde_json::from_value(settings).unwrap();
        let settings: Settings = Resource::new(SETTINGS_NAME, settings);
        rig.nodes[0].create(&settings).await.unwrap();
        for n in 1..=2 {
            let mut t: NodeTrust = Resource::new(format!("node-{n}"), NodeTrustSpec::default());
            t.id = id(n).0;
            t.status.verdict = match n == lost {
                true => TrustVerdict::Untrusted,
                false => TrustVerdict::Trusted,
            };
            rig.nodes[0].create(&t).await.unwrap();
        }
        k.keep(1, 0).await;
        assert_eq!(rig.ft(1).state, FtState::Protected);

        let mut spec = rig.vm(1).spec;
        spec.placement = Some(serde_json::from_value(json!({ "trusted_host": true })).unwrap());
        let write = rig.nodes[0].update_spec(rig.vm, None, Default::default(), &spec);
        rig.all_at(write.await.unwrap()).await;
        k.keep(1, 5).await;
        let ft = rig.ft(1);
        if lost == 2 {
            assert_eq!(k.why(), "the node of the standby is not trusted");
            assert_eq!(ft.primary, id(1).0);
            assert!(two.on_a.side(rig.vm).speaks());
        } else {
            assert_eq!(ft.primary, id(2).0);
            assert_eq!(rig.vm(1).spec.node, Some(id(2).0));
            assert!(two.on_b.side(rig.vm).speaks());
        }
    }
}

/// 백업 Task는 이중화를 풀고 손님이 혼자 돌 때까지 기다린다. 도는 동안 풀려 있고, 끝나거나 없어지면 관리자가 되돌린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_pauses_and_resumes() {
    let k = Keeping::start().await;
    let (two, vm) = (&k.two, k.two.rig.vm);
    let _beating = two.beating();
    two.protect(std::future::pending()).await.unwrap();
    let backup = TaskSpec {
        op: TaskOp::VmBackup {
            backup: Uuid::nil(),
        },
        target: vm,
        node: id(1).0,
    };
    let task: Task = Resource::new("backup", backup);
    two.rig.nodes[0].create(&task).await.unwrap();
    two.a.pause_for(vm, task.id).await.unwrap();
    let held = FtState::Paused {
        task: Some(task.id),
    };
    assert_eq!(two.rig.ft(1).state, held);
    assert!(two.on_a.side(vm).speaks());
    k.keep(1, 0).await;
    assert_eq!(two.rig.ft(1).state, held);
    k.finish(task.id, TaskState::Failed, 1).await;
    k.keep(1, 5).await;
    assert_eq!(k.why(), FtReason::Waiting.to_string());
    two.a.advance(vm).await.unwrap();
    k.keep(1, 10).await;
    assert_eq!(k.starts().len(), 1);
}

/// 기록에 적힌 Task가 지워졌어도 되돌린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_backup_task_does_not_leave_it_paused() {
    let k = Keeping::start().await;
    let gone = FtState::Paused {
        task: Some(Uuid::from_u128(77)),
    };
    k.two.rig.put(3, gone).await;
    k.keep(1, 0).await;
    assert_eq!(k.why(), FtReason::Waiting.to_string());
}

/// 사용자가 푼 것은 백업이 끝나도 풀린 채다. 이중화하지 않는 VM의 백업은 기록을 건드리지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_user_pause_stays() {
    let k = Keeping::start().await;
    let (two, vm) = (&k.two, k.two.rig.vm);
    let user = two.rig.put(3, FtState::Paused { task: None }).await;
    two.a.pause_for(vm, Uuid::from_u128(77)).await.unwrap();
    k.keep(1, 0).await;
    k.keep(1, 100).await;
    assert_eq!(two.rig.ft(1), user);
    assert_eq!(k.starts(), []);

    let held = Some(Uuid::from_u128(77));
    // 백업하는 사이 사용자가 풀었다.
    two.rig.put(3, FtState::Paused { task: held }).await;
    let pause = FtEvent::Pause { task: None };
    two.a.record(vm, 3, pause).await.unwrap();
    k.keep(1, 105).await;
    assert_eq!(two.rig.ft(1), user);

    two.rig.put(3, FtState::Protected).await;
    let mut plain = two.rig.vm(1);
    plain.spec.ft = None;
    let write = two.rig.nodes[0].update_spec(vm, None, plain.labels, &plain.spec);
    two.rig.all_at(write.await.unwrap()).await;
    let before = two.rig.ft(1);
    two.a.pause_for(vm, Uuid::from_u128(77)).await.unwrap();
    assert_eq!(two.rig.ft(1), before);
}

/// 데몬이 막 다시 떠 아직 맡지 않은 손님이 돌면, 짝이 치워지기 전에 백업을 시작하지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_waits_for_a_guest_the_daemon_does_not_know_yet() {
    let rig = Rig::start().await;
    let vm = rig.vm;
    rig.put(4, FtState::Protected).await;
    let (a, on_a) = fake(&rig, 1);
    let mut paused = Box::pin(a.pause_for(vm, Uuid::from_u128(77)));
    let early = tokio::time::timeout(Duration::from_secs(1), &mut paused).await;
    assert!(early.is_err(), "짝과 함께 도는 손님을 백업한다");
    a.running(&runtime(vm));
    paused.await.unwrap();
    assert!(on_a.side(vm).speaks());
}
