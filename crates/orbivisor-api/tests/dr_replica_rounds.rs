//! 복제 회차(계획 196 2부): 진짜 API로 이은 두 클러스터에서 운영 쪽 VM의 디스크가 시점마다 그대로 옮겨지는지, 증분·해시 견주기·끊김·찬 풀·
//! 의심스러운 변경에서 시점을 지키는지, 그 시점으로 시험·장애 조치한 VM(3부)이 맞는지 본다. 저장소는 두 쪽 모두 가짜다.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::StatusCode as Http;
use axum::response::IntoResponse;
use common::{Client, Env, FakeStorage, TlsServer, WAIT, vm_request};
use orbivisor_api::{ReplicaAgent, ReplicaAgentConfig, ReplicaKeeper, ReplicaKeeperConfig};
use orbivisor_driver::{Storage, tpm_state_path, uefi_vars_path};
use orbivisor_types::backup_api::{checkpoint_name, parse_checkpoint};
use orbivisor_types::dr::replica::{
    ReplicaFailover, ReplicaPhase, VmReplica, VmReplicaSpec, VmReplicaStatus, point_tag,
};
use orbivisor_types::dr::{DrPhase, DrRun, DrRunSpec, DrRunState, RecoveryPlanSpec};
use orbivisor_types::folder::{Folder, FolderSpec};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, Volume, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;

/// 앞 64 KiB만 채운 디스크
fn image(seed: u8, len: usize) -> Vec<u8> {
    let mut v = vec![0; len];
    for (i, b) in v.iter_mut().take(64 * KIB).enumerate() {
        *b = seed.wrapping_add(i as u8) | 1;
    }
    v
}

async fn ok(got: (StatusCode, Value)) -> Value {
    assert!(got.0.is_success(), "{} {}", got.0, got.1);
    got.1
}

async fn env_with(storage: Arc<FakeStorage>, pool: &str, backend: PoolBackend) -> Env {
    let mut env = Env::start().await;
    env.stop_runner().await;
    storage.enable_sources();
    env.start_runner_with(storage).await;
    let spec = StoragePoolSpec {
        shared: true,
        backend,
        nodes: vec![],
        backups: false,
        folder: None,
        backup_lock_days: None,
        wipe_on_delete: Default::default(),
    };
    env.cluster
        .create(&Resource::new(pool, spec))
        .await
        .unwrap();
    env.pool_ready(pool).await;
    env
}

/// 운영 클러스터: 꺼진 VM `web`의 디스크 둘(4 MiB, 2 MiB)
struct Prod {
    env: Env,
    admin: Client,
    storage: Arc<FakeStorage>,
    server: TlsServer,
    disks: [Uuid; 2],
}

/// 복구 클러스터: `web`을 1분마다 복제하는 계획 `web-tier`
struct Dr {
    env: Env,
    admin: Client,
    storage: Arc<FakeStorage>,
    _keeper: ReplicaKeeper,
}

impl Prod {
    async fn start(backend: PoolBackend) -> Self {
        Self::start_with(backend, |app| app).await
    }

    async fn start_with(
        backend: PoolBackend,
        tweak: impl FnOnce(axum::Router) -> axum::Router,
    ) -> Self {
        let storage = Arc::new(FakeStorage::default());
        let env = env_with(storage.clone(), "ceph", backend).await;
        let admin = env.admin().await;
        let server = env.serve_tls_with(tweak).await;
        // 세션 노드의 주소는 노드 기록에서 온다.
        let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
        node.spec.address = server.url["https://".len()..].to_string();
        env.cluster
            .update_spec(node.id, None, node.labels.clone(), &node.spec)
            .await
            .unwrap();
        let mut disks = [Uuid::nil(); 2];
        for (i, (name, size)) in [("root", 4 * MIB), ("data", 2 * MIB)]
            .into_iter()
            .enumerate()
        {
            let spec = json!({ "pool": "ceph", "size_bytes": size, "format": "raw" });
            let task = ok(admin
                .post("/volumes", json!({ "name": name, "spec": spec }))
                .await)
            .await;
            assert_eq!(admin.wait_task(&task).await["status"]["state"], "succeeded");
            disks[i] = task["spec"]["target"].as_str().unwrap().parse().unwrap();
            storage.seed(disks[i], image(i as u8 + 1, size));
        }
        let prod = Self {
            env,
            admin,
            storage,
            server,
            disks,
        };
        prod.create_vm().await;
        prod
    }

    async fn create_vm(&self) {
        let mut req = vm_request("web");
        req["spec"]["disks"] = json!([
            { "volume": "root", "bus": "virtio-blk" },
            { "volume": "data", "bus": "virtio-blk" }
        ]);
        req["spec"]["cloud_init"] = json!({ "user": "ops", "password": "correct horse" });
        ok(self.admin.post("/vms", req).await).await;
    }

    fn contents(&self) -> [Vec<u8>; 2] {
        self.disks.map(|d| self.storage.contents(d).unwrap())
    }

    fn sessions(&self) -> usize {
        let (_, tasks) = self.env.cluster.list::<TaskSpec>().unwrap();
        tasks
            .iter()
            .filter(|t| t.spec.op.needs_backup_api())
            .count()
    }

    /// 백업을 뜨는 것만 되는 토큰
    async fn token(&self) -> String {
        let scope = json!({ "privileges": ["backup.create"], "targets": [{ "type": "root" }] });
        let made = ok(self
            .admin
            .post("/tokens", json!({ "name": "dr", "scope": scope }))
            .await)
        .await;
        made["secret"].as_str().unwrap().to_string()
    }
}

impl Dr {
    async fn start(prod: &Prod, replication: Value) -> Self {
        let dr = Self::empty(prod).await;
        ok(dr.plan("", replication).await).await;
        dr.wait("the replica", |_| true).await;
        dr
    }

    /// 계획 `web-tier`를 만든다. `query`는 요청의 질의다.
    async fn plan(&self, query: &str, replication: Value) -> (StatusCode, Value) {
        let spec = json!({
            "source": "prod", "pool": "shared", "rpo_target_secs": 300, "replication": replication,
            "groups": [{ "name": "web", "vms": [{ "vm": "web" }] }]
        });
        let body = json!({ "name": "web-tier", "spec": spec });
        self.admin.post(&format!("/dr-plans{query}"), body).await
    }

    /// 운영 클러스터를 등록했고 계획은 없는 복구 클러스터
    async fn empty(prod: &Prod) -> Self {
        let storage = Arc::new(FakeStorage::default());
        let path = std::env::temp_dir();
        let env = env_with(storage.clone(), "shared", PoolBackend::Dir { path }).await;
        let admin = env.admin().await;
        let remote = RemoteSpec {
            url: prod.server.url.clone(),
            ca_fingerprint: prod.env.ca_fingerprint(),
            token: prod.token().await,
            ca_pem: prod.env.ca_pem(),
            cluster_identity: None,
            next_ca_fingerprint: None,
        };
        env.cluster
            .create(&Resource::new("prod", remote))
            .await
            .unwrap();
        let config = ReplicaKeeperConfig {
            tick: Duration::from_millis(20),
            ..Default::default()
        };
        let keeper = ReplicaKeeper::spawn(env.state.clone(), config);
        Self {
            env,
            admin,
            storage,
            _keeper: keeper,
        }
    }

    /// 돌아온 운영 클러스터처럼, 디스크에 `contents`가 든 꺼진 VM `web`을 둔다.
    async fn old_vm(&self, contents: [Vec<u8>; 2]) -> [Uuid; 2] {
        let mut ids = [Uuid::nil(); 2];
        for (i, data) in contents.into_iter().enumerate() {
            let spec = json!({ "pool": "shared", "size_bytes": data.len(), "format": "qcow2" });
            let body = json!({ "name": format!("old-{i}"), "spec": spec });
            let task = ok(self.admin.post("/volumes", body).await).await;
            self.admin.wait_task(&task).await;
            ids[i] = task["spec"]["target"].as_str().unwrap().parse().unwrap();
            self.storage.seed(ids[i], data);
        }
        let mut req = vm_request("web");
        req["spec"]["disks"] = json!([
            { "volume": "old-0", "bus": "virtio-blk" }, { "volume": "old-1", "bus": "virtio-blk" }
        ]);
        ok(self.admin.post("/vms", req).await).await;
        ids
    }

    fn agent(&self) -> ReplicaAgent {
        let config = ReplicaAgentConfig {
            tick: Duration::from_millis(20),
            fence: Duration::from_millis(50),
            ..ReplicaAgentConfig::new("qemu-nbd".into(), "/tmp".into())
        };
        ReplicaAgent::spawn(self.env.state.clone(), self.storage.clone(), config)
    }

    fn replica(&self) -> Option<VmReplica> {
        self.env.cluster.list::<VmReplicaSpec>().unwrap().1.pop()
    }

    async fn wait(&self, what: &str, done: impl Fn(&VmReplica) -> bool) -> VmReplica {
        let until = tokio::time::Instant::now() + WAIT;
        loop {
            let now = self.replica();
            if let Some(r) = now.as_ref().filter(|r| done(r)) {
                return r.clone();
            }
            assert!(tokio::time::Instant::now() < until, "{what}: {now:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn change(&self, change: impl Fn(&mut VmReplicaStatus)) {
        loop {
            let r = self.replica().unwrap();
            let mut status = r.status.clone();
            change(&mut status);
            let cluster = &self.env.cluster;
            let done = cluster
                .update_status_checked::<VmReplicaSpec>(r.id, r.revision, &status)
                .await;
            if done.is_ok() {
                return;
            }
        }
    }

    /// 회차 하나를 지금 돌려 그 뒤의 복제를 돌려준다.
    async fn round(&self) -> VmReplica {
        self.change(|s| s.last_try = None).await;
        self.wait("a round", |r| r.status.last_try.is_some()).await
    }

    async fn good_round(&self) -> VmReplica {
        let r = self.round().await;
        assert_eq!(r.status.error, None, "{r:?}");
        assert_eq!(r.status.phase, ReplicaPhase::Ready);
        r
    }

    /// 운영 쪽 볼륨 `source`의 머리
    fn head(&self, r: &VmReplica, source: Option<Uuid>) -> Option<Uuid> {
        let disk = r.spec.volumes.iter().find(|d| d.source == source);
        disk.map(|d| d.volume)
    }

    /// 마지막 시점의 내용이 `want`와 같다.
    fn assert_last_point(&self, prod: &Prod, r: &VmReplica, want: &[Vec<u8>; 2]) {
        let point = r.status.points.last().expect("a point").id;
        self.assert_point(prod, r, point, want);
    }

    fn assert_point(&self, prod: &Prod, r: &VmReplica, point: Uuid, want: &[Vec<u8>; 2]) {
        for (source, want) in prod.disks.iter().zip(want) {
            let head = self.head(r, Some(*source)).expect("a head");
            let got = self.storage.snapshot_contents(head, &point_tag(point));
            assert!(got.as_ref() == Some(want), "disk {source} of point {point}");
        }
    }
}

fn rbd() -> PoolBackend {
    PoolBackend::Rbd {
        pool: "vms".into(),
        namespace: None,
        user: None,
        conf: None,
    }
}

fn dir() -> PoolBackend {
    PoolBackend::Dir {
        path: std::env::temp_dir(),
    }
}

/// 회차마다 다르게 쓴 디스크가 시점마다 맞고, 처음 말고는 바뀐 곳만 받는다. 운영 쪽에는 기준 하나만 남는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rounds_make_points_with_the_content_of_the_source() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({ "interval_secs": 60 })).await;
    let _agent = dr.agent();
    let r = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    assert_eq!(r.status.error, None);
    // 쓰인 곳만 받는다.
    assert_eq!(r.status.last_bytes, Some(128 * KIB as u64));
    let mut history = vec![prod.contents()];
    for i in 1..5u8 {
        prod.storage
            .poke(prod.disks[0], usize::from(i) * 512 * KIB, &[i; 5000]);
        // 버린 곳은 0이 된다.
        prod.storage
            .poke(prod.disks[1], usize::from(i) * 8 * KIB, &[0; 4096]);
        history.push(prod.contents());
        let r = dr.good_round().await;
        assert_eq!(r.status.full_reason, None);
        assert!(r.status.last_bytes < Some(32 * KIB as u64), "{r:?}");
    }
    let r = dr.replica().unwrap();
    assert_eq!(r.status.points.len(), history.len());
    for (point, want) in r.status.points.iter().zip(&history) {
        dr.assert_point(&prod, &r, point.id, want);
        assert!(!point.suspicious, "{point:?}");
    }
    let last = r.status.points.last().unwrap();
    assert_eq!(last.changed_bytes, 8192 + 4096);
    let checkpoint = r.status.checkpoint.expect("a checkpoint");
    assert_eq!(r.status.pending, None);
    // 설정은 바뀌지 않았으므로 하나만 있다.
    assert_eq!(r.status.settings.len(), 1);
    let settings = &r.status.settings[&last.settings];
    // 디스크는 이 클러스터의 머리를 가리킨다.
    let head = dr.head(&r, Some(prod.disks[0])).unwrap();
    let head = dr.env.cluster.get::<VolumeSpec>(head).unwrap().unwrap();
    assert_eq!(settings["disks"][0]["volume"], head.name);
    // 되살린 VM이 그대로 쓰도록 비밀번호의 해시를 가리지 않은 채 받고, API로는 내보내지 않는다.
    let hash = settings["cloud_init"]["password"].as_str().unwrap();
    assert!(hash.starts_with("$6$"), "{hash}");
    let shown = ok(dr.admin.get(&format!("/dr-replicas/{}", r.name)).await).await;
    assert!(!shown.to_string().contains("$6$"), "{shown}");
    for d in prod.disks {
        let tags = prod.storage.tags(d);
        let left: Vec<_> = tags.iter().filter_map(|t| parse_checkpoint(t)).collect();
        let [(Some(chain), id)] = &left[..] else {
            panic!("{left:?}")
        };
        assert!(chain.starts_with("dr-") && *id == checkpoint, "{left:?}");
    }
}

/// 기준이 없어지면 해시를 견주어 다른 조각만 받는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_checkpoint_sends_only_different_chunks() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    dr.wait("the first round", |r| r.status.last_try.is_some())
        .await;
    for d in prod.disks {
        prod.storage.set_tags(d, &[]);
    }
    prod.storage.poke(prod.disks[0], 2 * MIB + 7, &[3; 100]);
    let r = dr.good_round().await;
    assert!(r.status.full_reason.is_some());
    // 다른 1 MiB 조각에서 쓰인 64 KiB만 받는다.
    assert_eq!(r.status.last_bytes, Some(64 * KIB as u64));
    dr.assert_last_point(&prod, &r, &prod.contents());
    // 다시 증분이다.
    let r = dr.good_round().await;
    assert_eq!((r.status.full_reason, r.status.last_bytes), (None, Some(0)));
}

/// 기준을 남길 수 없는 꺼진 VM(Ceph가 아닌 풀)은 바뀐 것이 없으면 다시 견주지 않고, VM이 바뀌면 견준다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_vm_is_compared_only_after_it_changed() {
    let prod = Prod::start(dir()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    dr.wait("the first round", |r| r.status.last_try.is_some())
        .await;
    dr.good_round().await;
    // VM을 켜지 않고 몰래 바꾼 것은 아직 보지 않는다(그래서 견주지 않은 것을 안다).
    let before = prod.contents();
    prod.storage.poke(prod.disks[0], MIB, &[4; 10]);
    let r = dr.good_round().await;
    assert_eq!(r.status.last_bytes, Some(0));
    dr.assert_last_point(&prod, &r, &before);
    let vm = prod.env.cluster.get_by_name::<VmSpec>("web").unwrap();
    let vm = vm.unwrap();
    prod.env
        .cluster
        .update_spec(vm.id, None, vm.labels.clone(), &vm.spec)
        .await
        .unwrap();
    let r = dr.good_round().await;
    assert_eq!(r.status.last_bytes, Some(64 * KIB as u64));
    dr.assert_last_point(&prod, &r, &prod.contents());
    assert_eq!(r.status.points.len(), 4);
}

/// 디스크를 늘리면 머리도 늘고, 뺀 디스크는 그것을 담은 시점이 다 지난 뒤에 없어진다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grown_and_removed_disks_keep_the_points() {
    let prod = Prod::start(rbd()).await;
    let keep = json!({ "keep": { "last": 2, "hourly": 0, "daily": 0 } });
    let dr = Dr::start(&prod, keep).await;
    let _agent = dr.agent();
    let first = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    let old = prod.contents();

    let [root, data] = prod.disks;
    let mut bigger = prod.storage.contents(root).unwrap();
    bigger.resize(6 * MIB, 0);
    bigger[5 * MIB..5 * MIB + 9].fill(8);
    prod.storage.seed(root, bigger);
    let volume = prod.env.cluster.get::<VolumeSpec>(root).unwrap().unwrap();
    let mut spec = volume.spec.clone();
    spec.size_bytes = 6 * MIB as u64;
    prod.env
        .cluster
        .update_spec(root, None, volume.labels.clone(), &spec)
        .await
        .unwrap();
    let r = dr.good_round().await;
    dr.assert_last_point(&prod, &r, &prod.contents());
    dr.assert_point(&prod, &r, first.status.points[0].id, &old);

    let vm = prod.env.cluster.get_by_name::<VmSpec>("web").unwrap();
    let vm = vm.unwrap();
    let mut spec = vm.spec.clone();
    spec.disks.pop();
    prod.env
        .cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    let r = dr.good_round().await;
    // 뺀 디스크를 담은 시점이 아직 하나 있다.
    assert!(dr.head(&r, Some(data)).is_some());
    assert_eq!(r.status.settings.len(), 2);
    dr.good_round().await;
    let r = dr
        .wait("the head of the removed disk", |r| {
            r.spec.volumes.iter().all(|d| d.source != Some(data))
        })
        .await;
    assert_eq!(r.status.points.len(), 2);
    let until = tokio::time::Instant::now() + WAIT;
    while dr.env.cluster.list::<VolumeSpec>().unwrap().1.len() > 1 {
        assert!(tokio::time::Instant::now() < until, "its volume is left");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 같은 이름의 다른 VM은 앞 VM의 시점을 밀어내지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_vm_with_the_same_name_stops_the_replica() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    let first = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    ok(prod.admin.delete("/vms/web").await).await;
    let until = tokio::time::Instant::now() + WAIT;
    while prod
        .env
        .cluster
        .get_by_name::<VmSpec>("web")
        .unwrap()
        .is_some()
    {
        assert!(tokio::time::Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let r = dr.round().await;
    assert_eq!(r.status.phase, ReplicaPhase::Failed);
    assert!(r.status.error.unwrap().contains("has no VM"));
    // VM을 지우면 디스크 볼륨은 남으므로 그대로 다시 쓴다.
    prod.create_vm().await;
    let r = dr.round().await;
    assert_eq!(
        (r.status.phase, r.status.failures),
        (ReplicaPhase::Failed, 2)
    );
    assert!(r.status.error.unwrap().contains("another VM has its name"));
    assert_eq!(r.status.points, first.status.points);
}

/// 85%부터 새 시점을 만들지 않고, 95%부터 회차를 돌지 않는다. 있는 시점은 그대로다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_pool_stops_new_points() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    let first = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    dr.storage.fill(86);
    prod.storage.poke(prod.disks[0], MIB, &[4; 10]);
    let r = dr.good_round().await;
    assert_eq!(r.status.points, first.status.points);
    assert!(
        r.status.warning.as_ref().unwrap().contains("86% full"),
        "{r:?}"
    );
    let head = dr.head(&r, Some(prod.disks[0])).unwrap();
    assert!(dr.storage.contents(head) == prod.storage.contents(prod.disks[0]));

    dr.storage.fill(96);
    let sessions = prod.sessions();
    let r = dr.round().await;
    assert!(r.status.error.unwrap().contains("96% full"));
    assert_eq!(r.status.phase, ReplicaPhase::Ready);
    assert_eq!(
        (r.status.points, prod.sessions()),
        (first.status.points, sessions)
    );

    dr.storage.fill(10);
    let r = dr.good_round().await;
    assert_eq!((r.status.points.len(), r.status.warning), (2, None));
}

/// 옮기는 동안 풀이 차면 그 회차를 멈춘다: 시작할 때만 보면 첫 복사가 풀을 가득 채운다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pool_that_fills_up_stops_the_running_round() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({ "bandwidth_mib": 1 })).await;
    let _agent = dr.agent();
    let began = std::time::Instant::now();
    dr.wait("the first head", |r| !r.spec.volumes.is_empty())
        .await;
    dr.storage.fill(97);
    let r = dr.wait("the round", |r| r.status.last_try.is_some()).await;
    // 1 MiB/s로 6 MiB를 다 받기 전이다.
    assert!(began.elapsed() < Duration::from_secs(4));
    let error = r.status.error.unwrap();
    assert!(error.contains("97% full"), "{error}");
    assert!(r.status.points.is_empty());
}

/// 30% 넘게 바뀐 시점에 표시를 달고 그 앞 시점을 7일 지킨다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_change_is_marked_and_protects_the_point_before_it() {
    let prod = Prod::start(rbd()).await;
    let keep = json!({ "keep": { "last": 1, "hourly": 0, "daily": 0 } });
    let dr = Dr::start(&prod, keep).await;
    let _agent = dr.agent();
    let first = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    let clean = prod.contents();
    // 6 MiB의 33%
    prod.storage.poke(prod.disks[0], MIB, &vec![0xe5; 2 * MIB]);
    dr.good_round().await;
    let r = dr.good_round().await;
    let points = &r.status.points;
    assert_eq!(points[0].id, first.status.points[0].id, "{points:?}");
    let days = (points[0].keep_until.unwrap() - points[0].at) / 86_400;
    assert_eq!((points.len(), days), (2, 7), "{points:?}");
    dr.assert_point(&prod, &r, points[0].id, &clean);
}

/// 운영 쪽 디스크를 새 볼륨으로 바꿔 온 것도 바뀐 양에 든다. VM 설정이 끝없이 쌓이면 새 시점을 만들지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_disk_is_a_large_change_and_settings_do_not_pile_up() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    dr.wait("the first round", |r| r.status.last_try.is_some())
        .await;
    let spec = json!({ "pool": "ceph", "size_bytes": 4 * MIB, "format": "raw" });
    let task = ok(prod
        .admin
        .post("/volumes", json!({ "name": "other", "spec": spec }))
        .await)
    .await;
    prod.admin.wait_task(&task).await;
    let id = task["spec"]["target"].as_str().unwrap().parse().unwrap();
    prod.storage.seed(id, vec![9; 4 * MIB]);
    let cluster = &prod.env.cluster;
    let vm = cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    let mut spec = vm.spec.clone();
    spec.disks[0].volume = "other".into();
    cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    let r = dr.good_round().await;
    let points = &r.status.points;
    assert!(points[1].suspicious, "{points:?}");
    assert!(points[0].keep_until.is_some(), "{points:?}");

    dr.change(|s| {
        for i in 0..17 {
            let text = "x".repeat(256 << 10);
            s.settings.insert(i.to_string(), json!({ "text": text }));
        }
    })
    .await;
    spec.memory_mib += 1;
    cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    let r = dr.round().await;
    let error = r.status.error.unwrap();
    assert!(error.contains("settings"), "{error}");
    assert_eq!(r.status.points.len(), 2);
}

/// VM이 많아도 노드마다 네 회차만 함께 돌고, 기다린 것도 다 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_four_rounds_run_at_once() {
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let seen = most.clone();
    let prod = Prod::start_with(rbd(), |app| {
        app.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let open = req.uri().path().ends_with("/backup-sessions");
                let (now, seen) = (now.clone(), seen.clone());
                async move {
                    if open {
                        seen.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        now.fetch_sub(1, Ordering::SeqCst);
                    }
                    next.run(req).await
                }
            },
        ))
    })
    .await;
    let mut vms = vec![json!({ "vm": "web" })];
    for i in 0..5 {
        let (disk, name) = (format!("disk-{i}"), format!("app-{i}"));
        let spec = json!({ "pool": "ceph", "size_bytes": MIB, "format": "raw" });
        let made = prod
            .admin
            .post("/volumes", json!({ "name": disk, "spec": spec }));
        let task = ok(made.await).await;
        assert_eq!(
            prod.admin.wait_task(&task).await["status"]["state"],
            "succeeded"
        );
        let id = task["spec"]["target"].as_str().unwrap().parse().unwrap();
        prod.storage.seed(id, image(i, MIB));
        let mut req = vm_request(&name);
        req["spec"]["disks"] = json!([{ "volume": disk, "bus": "virtio-blk" }]);
        ok(prod.admin.post("/vms", req).await).await;
        vms.push(json!({ "vm": name }));
    }
    let dr = Dr::start(&prod, json!({})).await;
    let plan = ok(dr.admin.get("/dr-plans/web-tier").await).await;
    let mut spec = plan["spec"].clone();
    spec["groups"][0]["vms"] = json!(vms);
    ok(dr
        .admin
        .put("/dr-plans/web-tier", json!({ "spec": spec }), None)
        .await)
    .await;
    let replicas = || dr.env.cluster.list::<VmReplicaSpec>().unwrap().1;
    let until = tokio::time::Instant::now() + WAIT;
    while replicas().len() < 6 {
        assert!(tokio::time::Instant::now() < until, "six replicas");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _agent = dr.agent();
    let until = tokio::time::Instant::now() + 2 * WAIT;
    while replicas().iter().any(|r| r.status.points.is_empty()) {
        assert!(
            tokio::time::Instant::now() < until,
            "every VM has a point: {:?}",
            replicas()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(most.load(Ordering::SeqCst), 4);
}

/// commit의 답을 잃어도 시점은 남고, 다음 회차는 그 세션을 기준으로 증분이 된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_finish_answer_continues_from_pending() {
    let lost = Arc::new(AtomicUsize::new(0));
    let seen = lost.clone();
    let prod = Prod::start_with(rbd(), |app| {
        app.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let lose = req.uri().path().ends_with("/finish")
                    && seen.fetch_add(1, Ordering::SeqCst) == 1;
                async move {
                    let answer = next.run(req).await;
                    match lose {
                        true => Http::BAD_GATEWAY.into_response(),
                        false => answer,
                    }
                }
            },
        ))
    })
    .await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    let first = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    prod.storage.poke(prod.disks[0], MIB, &[4; 10]);
    let r = dr.round().await;
    assert!(r.status.error.is_some(), "{r:?}");
    dr.assert_last_point(&prod, &r, &prod.contents());
    assert_eq!(r.status.points.len(), 2);
    assert!(
        r.status
            .pending
            .is_some_and(|p| Some(p) != r.status.checkpoint)
    );
    assert_eq!(r.status.checkpoint, first.status.checkpoint);

    prod.storage.poke(prod.disks[0], 3 * MIB, &[5; 10]);
    let r = dr.good_round().await;
    assert_eq!(
        (&r.status.full_reason, r.status.last_bytes),
        (&None, Some(4096))
    );
    dr.assert_last_point(&prod, &r, &prod.contents());
    assert_eq!(r.status.pending, None);
}

/// 쓰는 도중 에이전트가 멈춰도 앞 시점은 그대로이고, 다음 회차의 시점은 운영 쪽과 같다. 대역 한도도 지킨다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_round_leaves_the_last_point_intact() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({ "bandwidth_mib": 1 })).await;
    let agent = dr.agent();
    let first = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    let old = prod.contents();
    prod.storage.poke(prod.disks[0], 0, &vec![6; 4 * MIB]);
    prod.storage.poke(prod.disks[1], 0, &vec![7; 2 * MIB]);
    let head = dr.head(&first, Some(prod.disks[0])).unwrap();
    let opened = dr.storage.opened_targets(head);
    let began = std::time::Instant::now();
    dr.change(|s| s.last_try = None).await;
    let until = tokio::time::Instant::now() + WAIT;
    while dr.storage.opened_targets(head) == opened {
        assert!(tokio::time::Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    agent.shutdown().await;
    let r = dr.replica().unwrap();
    assert_eq!(r.status.points, first.status.points);
    assert_eq!(r.status.error, None, "stopping is not a failure");
    dr.assert_last_point(&prod, &r, &old);

    let _agent = dr.agent();
    let r = dr
        .wait("the next round", |r| r.status.last_try.is_some())
        .await;
    assert_eq!((&r.status.error, r.status.points.len()), (&None, 2));
    dr.assert_last_point(&prod, &r, &prod.contents());
    dr.assert_point(&prod, &r, first.status.points[0].id, &old);
    // 1 MiB/s로 6 MiB
    assert!(
        began.elapsed() > Duration::from_secs(4),
        "{:?}",
        began.elapsed()
    );
}

/// 멈춘 복제는 돌지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_replica_does_not_run() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let r = dr.replica().unwrap();
    let mut spec = r.spec.clone();
    spec.paused = true;
    let cluster = &dr.env.cluster;
    cluster
        .update_spec(r.id, None, r.labels.clone(), &spec)
        .await
        .unwrap();
    let _agent = dr.agent();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        (prod.sessions(), dr.replica().unwrap().status.last_try),
        (0, None)
    );
}

/// 암호화한 디스크의 머리는 이 클러스터의 키로 암호화한다. 키 제공자가 없으면 할 일을 말하고 멈춘다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_source_makes_an_encrypted_replica() {
    let prod = Prod::start(dir()).await;
    let provider = json!({ "name": "main", "kind": { "builtin": {} } });
    ok(prod.admin.post("/key-providers", provider.clone()).await).await;
    let encrypted =
        json!({ "pool": "ceph", "size_bytes": MIB, "format": "qcow2", "encryption": {} });
    let task = ok(prod
        .admin
        .post("/volumes", json!({ "name": "secret", "spec": encrypted }))
        .await)
    .await;
    prod.admin.wait_task(&task).await;
    let vm = prod.env.cluster.get_by_name::<VmSpec>("web").unwrap();
    let vm = vm.unwrap();
    let mut spec = vm.spec.clone();
    spec.disks[1].volume = "secret".into();
    let cluster = &prod.env.cluster;
    cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    let source: Uuid = task["spec"]["target"].as_str().unwrap().parse().unwrap();

    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    let r = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    assert_eq!(r.status.phase, ReplicaPhase::Failed);
    let error = r.status.error.unwrap();
    assert!(error.contains("set up a default key provider"), "{error}");
    ok(dr.admin.post("/key-providers", provider).await).await;
    let r = dr.good_round().await;
    let volume = |source| -> Volume {
        let id = dr.head(&r, Some(source)).unwrap();
        dr.env.cluster.get::<VolumeSpec>(id).unwrap().unwrap()
    };
    let head = volume(source);
    assert!(head.spec.encryption.is_some());
    let theirs = prod.storage.key(source).unwrap();
    assert!(dr.storage.key(head.id).is_some_and(|ours| ours != theirs));
    assert!(volume(prod.disks[0]).spec.encryption.is_none());
}

/// 디스크를 나중에 암호화하면 펌웨어 상태(TPM 비밀)를 담는 볼륨도 암호화한 새 볼륨으로 바꾼다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_firmware_moves_to_an_encrypted_volume() {
    let prod = Prod::start(dir()).await;
    put_firmware(&prod, b"vars", b"guest-secret").await;
    let provider = json!({ "name": "main", "kind": { "builtin": {} } });
    ok(prod.admin.post("/key-providers", provider.clone()).await).await;
    let dr = Dr::start(&prod, json!({})).await;
    ok(dr.admin.post("/key-providers", provider).await).await;
    let _agent = dr.agent();
    let r = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    let plain = dr.head(&r, None).unwrap();

    let encrypted =
        json!({ "pool": "ceph", "size_bytes": MIB, "format": "qcow2", "encryption": {} });
    let task = ok(prod
        .admin
        .post("/volumes", json!({ "name": "secret", "spec": encrypted }))
        .await)
    .await;
    prod.admin.wait_task(&task).await;
    let cluster = &prod.env.cluster;
    let vm = cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    let mut spec = vm.spec.clone();
    spec.disks[1].volume = "secret".into();
    cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    let r = dr.good_round().await;
    let firmware = r.spec.volumes.iter().filter(|d| d.source.is_none());
    let firmware: Vec<Uuid> = firmware.map(|d| d.volume).collect();
    let [old, now] = firmware[..] else {
        panic!("{firmware:?}");
    };
    let volume = dr.env.cluster.get::<VolumeSpec>(now).unwrap().unwrap();
    assert!(volume.spec.encryption.is_some());
    // 앞 시점의 것은 그 시점과 함께 남고, 새 시점의 것은 평문 볼륨에 들지 않는다.
    let tag = |i: usize| vec![point_tag(r.status.points[i].id)];
    assert_eq!((old, dr.storage.tags(old)), (plain, tag(0)));
    assert_eq!(dr.storage.tags(now), tag(1));
    let vm = recovered(
        &dr,
        &recover(&dr, r.status.points[1].id, false, json!({})).await,
    )
    .await;
    let state = dr.env.dir.path().join("state");
    let tpm = std::fs::read(tpm_state_path(&state, vm.id)).unwrap();
    assert_eq!(tpm, b"guest-secret");
}

/// 시점 `point`로 VM `web-dr`을 만드는 Task를 넣는다. `extra`는 `folder`·`remap`이다.
async fn recover(dr: &Dr, point: Uuid, test: bool, extra: Value) -> Task {
    let mut op = json!({
        "kind": "replica-recover", "replica": dr.replica().unwrap().id, "point": point, "name": "web-dr", "test": test
    });
    let extra = extra.as_object().unwrap().clone();
    op.as_object_mut().unwrap().extend(extra);
    let op: TaskOp = serde_json::from_value(op).unwrap();
    let id = Uuid::now_v7();
    let spec = TaskSpec {
        op,
        target: Uuid::now_v7(),
        node: dr.env.node,
    };
    let mut task: Task = Resource::new(id.to_string(), spec);
    task.id = id;
    dr.env.cluster.create(&task).await.unwrap();
    task
}

/// Task를 기다려 만든 VM을 돌려준다.
async fn recovered(dr: &Dr, task: &Task) -> Vm {
    let done = dr.admin.wait_task(&json!({ "id": task.id })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let vm = dr.env.cluster.get::<VmSpec>(task.spec.target).unwrap();
    vm.expect("the recovered VM")
}

fn disks(dr: &Dr, vm: &Vm) -> Vec<Volume> {
    let of = |name: &str| dr.env.cluster.get_by_name::<VolumeSpec>(name);
    let disks = vm.spec.disks.iter();
    disks.map(|d| of(&d.volume).unwrap().unwrap()).collect()
}

fn disk_contents(dr: &Dr, vm: &Vm) -> Vec<Vec<u8>> {
    let volumes = disks(dr, vm);
    let of = |v: &Volume| dr.storage.contents(v.id).unwrap();
    volumes.iter().map(of).collect()
}

/// 회차 `n`번. 회차마다 첫 디스크에 쓰고 그때의 내용을 남긴다.
async fn history(prod: &Prod, dr: &Dr, n: u8) -> (VmReplica, Vec<[Vec<u8>; 2]>) {
    let r = dr.wait("the first round", |r| r.status.last_try.is_some());
    let mut r = r.await;
    let mut history = vec![prod.contents()];
    for i in 1..n {
        prod.storage.poke(prod.disks[0], MIB, &[i; 5000]);
        history.push(prod.contents());
        r = dr.good_round().await;
    }
    (r, history)
}

/// 시험은 시점의 스냅샷을 새 볼륨으로 복사하고, 복제는 그대로 이어 간다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_copies_the_point_and_replication_goes_on() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    let (r, _) = history(&prod, &dr, 2).await;
    let point = r.status.points[0].id;
    let labels = json!({ "remap": { "labels": { "orbivisor.io/dr-run": "x" } } });
    let vm = recovered(&dr, &recover(&dr, point, true, labels).await).await;
    let volumes = disks(&dr, &vm);
    let copies = dr.storage.copy_sources();
    for (source, v) in prod.disks.iter().zip(&volumes) {
        let head = dr.head(&r, Some(*source)).unwrap();
        assert!(copies.contains(&(v.id, head, Some(point_tag(point)), true)));
        assert_eq!(v.spec.replica_of, None);
    }
    assert_eq!(volumes[1].name, "web-dr-disk1");
    assert_eq!(vm.labels["orbivisor.io/dr-run"], "x");
    let password = &vm.spec.cloud_init.as_ref().unwrap().password;
    assert!(password.as_ref().is_some_and(|p| p.starts_with("$6$")));
    let r = dr.good_round().await;
    assert_eq!((r.spec.paused, r.status.points.len()), (false, 3));
    assert_eq!(r.status.failover, None);
}

/// 장애 조치는 복사 없이 머리를 되돌려 쓰고, 고른 시점까지를 VM의 스냅샷으로 남긴다. 더 새 시점은 버린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failover_reuses_the_disks_and_keeps_older_points() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    let (r, history) = history(&prod, &dr, 4).await;
    let points: Vec<Uuid> = r.status.points.iter().map(|p| p.id).collect();
    let vm = recovered(&dr, &recover(&dr, points[2], false, json!({})).await).await;
    assert_eq!(disk_contents(&dr, &vm), history[2]);
    assert!(dr.storage.copy_sources().is_empty());
    // 넘겨받은 디스크에는 그 VM을 백업하던 비트맵이 남아 있을 수 있고, 비트맵이 있는 qcow2는 되돌릴 수 없다.
    for v in disks(&dr, &vm) {
        let calls = dr.storage.calls();
        let calls: Vec<&str> = calls
            .iter()
            .filter(|(call, id)| *id == v.id && ["drop_bitmaps", "revert"].contains(call))
            .map(|(call, _)| *call)
            .collect();
        assert_eq!(calls, ["drop_bitmaps", "revert"]);
    }
    for (source, v) in prod.disks.iter().zip(disks(&dr, &vm)) {
        assert_eq!(dr.head(&r, Some(*source)), Some(v.id));
        assert_eq!(v.spec.replica_of, None);
        let kept: Vec<String> = points[..3].iter().map(|p| point_tag(*p)).collect();
        assert_eq!(dr.storage.tags(v.id), kept);
    }
    let (_, mut snapshots) = dr.env.cluster.list::<SnapshotSpec>().unwrap();
    snapshots.sort_by_key(|s| s.id);
    let chain: Vec<_> = snapshots.iter().map(|s| (s.id, s.spec.parent)).collect();
    let want = [
        (points[0], None),
        (points[1], Some(points[0])),
        (points[2], Some(points[1])),
    ];
    assert_eq!(chain, want);
    assert_eq!(vm.status.snapshot, Some(points[2]));

    // 그 스냅샷으로 되돌릴 수 있다.
    let path = format!("/vms/web-dr/snapshots/{}/revert", snapshots[0].spec.name);
    let task = ok(dr.admin.post(&path, json!({})).await).await;
    let done = dr.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(disk_contents(&dr, &vm), history[0]);

    let r = dr.replica().unwrap();
    assert_eq!(r.status.phase, ReplicaPhase::Recovered);
    assert!(r.spec.paused && r.spec.volumes.is_empty());
    let left: Vec<Uuid> = r.status.points.iter().map(|p| p.id).collect();
    assert_eq!(left, [points[2]]);
    // 되살린 VM이 있는 동안은 다시 돌릴 수 없다. 덮어쓰라고 하면 그 VM을 지우고 그 디스크에 이어 받는다.
    let resume = format!("/dr-replicas/{}/actions/resume", r.name);
    let (status, e) = dr.admin.post(&resume, json!({})).await;
    assert_eq!(
        (status, &e["code"]),
        (StatusCode::CONFLICT, &json!("dr_recovered"))
    );
    // 남긴 시점의 스냅샷은 VM과 함께 지우지만, 사용자가 만든 스냅샷이 있으면 거절한다.
    let mine = json!({ "name": "before-patch" });
    let task = ok(dr.admin.post("/vms/web-dr/snapshots", mine).await).await;
    dr.admin.wait_task(&task).await;
    let overwrite = format!("{resume}?overwrite=true");
    let (status, e) = dr.admin.post(&overwrite, json!({})).await;
    assert_eq!(
        (status, &e["code"]),
        (StatusCode::CONFLICT, &json!("vm_has_snapshots"))
    );
    assert!(e["message"].as_str().unwrap().contains("1 snapshot"), "{e}");
    let task = ok(dr.admin.delete("/vms/web-dr/snapshots/before-patch").await).await;
    dr.admin.wait_task(&task).await;
    let heads: Vec<Uuid> = disks(&dr, &vm).iter().map(|v| v.id).collect();
    ok(dr.admin.post(&overwrite, json!({})).await).await;
    let r = dr.good_round().await;
    assert!(dr.env.cluster.list::<SnapshotSpec>().unwrap().1.is_empty());
    assert_eq!((r.status.points.len(), r.status.failover), (1, None));
    let again: Vec<Uuid> = r.spec.volumes.iter().map(|d| d.volume).collect();
    assert_eq!(again, heads);
    assert!(dr.env.cluster.get::<VmSpec>(vm.id).unwrap().is_none());
    dr.assert_last_point(&prod, &r, &prod.contents());
}

/// 쓰는 중인 회차는 곧 머리를 놓고, 되돌린 뒤에는 쓰지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_round_lets_go_first() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({ "bandwidth_mib": 1 })).await;
    let _agent = dr.agent();
    let (first, history) = history(&prod, &dr, 1).await;
    prod.storage.poke(prod.disks[0], 0, &vec![6; 4 * MIB]);
    prod.storage.poke(prod.disks[1], 0, &vec![7; 2 * MIB]);
    let head = dr.head(&first, Some(prod.disks[0])).unwrap();
    let opened = dr.storage.opened_targets(head);
    dr.change(|s| s.last_try = None).await;
    let until = tokio::time::Instant::now() + WAIT;
    while dr.storage.opened_targets(head) == opened {
        assert!(tokio::time::Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let began = std::time::Instant::now();
    let point = first.status.points[0].id;
    let vm = recovered(&dr, &recover(&dr, point, false, json!({})).await).await;
    let took = began.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(disk_contents(&dr, &vm), history[0]);
}

/// 운영 쪽이 세션을 열다 말고 답하지 않아도 장애 조치는 기다리지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_source_does_not_hold_a_failover() {
    let silent = Arc::new(AtomicUsize::new(0));
    let seen = silent.clone();
    let prod = Prod::start_with(rbd(), |app| {
        app.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let seen = seen.clone();
                async move {
                    if seen.load(Ordering::SeqCst) > 0 {
                        seen.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_secs(8)).await;
                    }
                    next.run(req).await
                }
            },
        ))
    })
    .await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    let (first, history) = history(&prod, &dr, 1).await;
    silent.store(1, Ordering::SeqCst);
    dr.change(|s| s.last_try = None).await;
    let until = tokio::time::Instant::now() + WAIT;
    while silent.load(Ordering::SeqCst) < 2 {
        assert!(tokio::time::Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let began = std::time::Instant::now();
    let point = first.status.points[0].id;
    let vm = recovered(&dr, &recover(&dr, point, false, json!({})).await).await;
    let took = began.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert_eq!(disk_contents(&dr, &vm), history[0]);
}

/// VM을 만들지 못한 장애 조치는 고른 시점보다 앞의 시점을 하나도 지우지 않는다. 만들면 다섯만 스냅샷으로 남는다. 디스크를
/// 건드리기 전에 실패하면 복제도 그대로 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_failover_keeps_every_older_point() {
    let prod = Prod::start(rbd()).await;
    let keep = json!({ "keep": { "last": 20, "hourly": 0, "daily": 0 } });
    let dr = Dr::start(&prod, keep).await;
    let _agent = dr.agent();
    let (r, history) = history(&prod, &dr, 9).await;
    let points: Vec<Uuid> = r.status.points.iter().map(|p| p.id).collect();
    let head = dr.head(&r, Some(prod.disks[0])).unwrap();
    let tags = |n: std::ops::Range<usize>| -> Vec<String> {
        points[n].iter().map(|p| point_tag(*p)).collect()
    };
    let fail = async |extra: Value| {
        let task = recover(&dr, points[7], false, extra).await;
        let done = dr.admin.wait_task(&json!({ "id": task.id })).await;
        assert_eq!(done["status"]["state"], "failed", "{done}");
        dr.replica().unwrap()
    };
    // 이 클러스터가 받지 않는 VM 설정
    let settings = r.status.settings.clone();
    dr.change(|s| {
        for v in s.settings.values_mut() {
            v["memory_mib"] = 0.into();
        }
    })
    .await;
    let r = fail(json!({})).await;
    assert_eq!((r.spec.paused, r.status.failover), (false, None));
    assert_eq!(dr.storage.tags(head), tags(0..9));
    dr.change(|s| s.settings = settings.clone()).await;

    let r = fail(json!({ "folder": Uuid::now_v7() })).await;
    assert!(r.spec.paused && r.status.failover.is_some());
    assert_eq!(dr.storage.tags(head), tags(0..8));
    let vm = recovered(&dr, &recover(&dr, points[7], false, json!({})).await).await;
    assert_eq!(disk_contents(&dr, &vm), history[7]);
    assert_eq!(dr.storage.tags(head), tags(2..8));
    let (_, snapshots) = dr.env.cluster.list::<SnapshotSpec>().unwrap();
    assert_eq!(snapshots.len(), 6);
}

/// 되돌린 뒤 VM을 만들지 못하면 시점이 남아 있어, 다시 해도 되고 복제를 다시 돌려도 된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_failover_can_be_repeated_or_undone() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    let (r, history) = history(&prod, &dr, 3).await;
    let point = r.status.points[1].id;
    let no_folder = json!({ "folder": Uuid::now_v7() });
    let failed = async |extra: &Value| {
        let task = recover(&dr, point, false, extra.clone()).await;
        let done = dr.admin.wait_task(&json!({ "id": task.id })).await;
        assert_eq!(done["status"]["state"], "failed", "{done}");
        let r = dr.replica().unwrap();
        let at = r.status.failover.map(|f| f.point);
        assert_eq!((r.spec.paused, at), (true, Some(point)));
        assert_eq!(r.status.points.last().map(|p| p.id), Some(point));
        assert_eq!(r.spec.volumes.len(), 2);
        r
    };
    failed(&no_folder).await;
    // 복제를 다시 돌리면 되돌아간 디스크를 견주어 지금과 같게 맞춘다.
    let resume = format!("/dr-replicas/{}/actions/resume", r.name);
    ok(dr.admin.post(&resume, json!({})).await).await;
    let r = dr.good_round().await;
    assert_eq!((r.status.points.len(), r.status.failover), (3, None));
    dr.assert_last_point(&prod, &r, &prod.contents());

    failed(&no_folder).await;
    let vm = recovered(&dr, &recover(&dr, point, false, json!({})).await).await;
    assert_eq!(disk_contents(&dr, &vm), history[1]);
}

/// 운영 쪽 VM에 TPM을 달고 UEFI 변수와 TPM 상태를 둔다.
async fn put_firmware(prod: &Prod, vars: &[u8], tpm: &[u8]) {
    let cluster = &prod.env.cluster;
    let mut web = cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    web.spec.tpm = true;
    cluster
        .update_spec(web.id, None, web.labels.clone(), &web.spec)
        .await
        .unwrap();
    let state = prod.env.dir.path().join("state");
    for (path, bytes) in [
        (uefi_vars_path(&state, web.id), vars),
        (tpm_state_path(&state, web.id), tpm),
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

/// VM을 만든 뒤 끊긴 장애 조치는 리더가 마저 하고, VM의 디스크를 남은 볼륨으로 보지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_leader_finishes_an_interrupted_failover() {
    let prod = Prod::start(rbd()).await;
    put_firmware(&prod, b"vars", b"guest-secret").await;
    let dr = Dr::start(&prod, json!({})).await;
    let agent = dr.agent();
    let (r, _) = history(&prod, &dr, 2).await;
    agent.shutdown().await;
    let point = r.status.points[1].clone();
    let spec: VmSpec = serde_json::from_value(r.status.settings[&point.settings].clone()).unwrap();
    let vm: Vm = Resource::new("web-dr", spec);
    let to = ReplicaFailover {
        vm: vm.id,
        point: point.id,
    };
    dr.change(|s| s.failover = Some(to)).await;
    dr.env.cluster.create(&vm).await.unwrap();
    let r = dr
        .wait("the handover", |r| {
            r.status.phase == ReplicaPhase::Recovered
        })
        .await;
    assert!(r.spec.paused && r.spec.volumes.is_empty());
    let left = || dr.env.cluster.list::<VolumeSpec>().unwrap().1.len();
    let until = tokio::time::Instant::now() + WAIT;
    // 펌웨어 상태를 담던 볼륨은 치운다.
    while left() > 2 {
        assert!(tokio::time::Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(disks(&dr, &vm).iter().all(|v| v.spec.replica_of.is_none()));
    let vm = dr.env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(vm.status.snapshot, Some(point.id));
    let (_, snapshots) = dr.env.cluster.list::<SnapshotSpec>().unwrap();
    assert_eq!(snapshots.len(), 2);
}

/// 그 시점의 UEFI 변수와 TPM 상태가 새 VM의 자리에 놓이고, 네트워크와 폴더는 요청대로다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_firmware_state_comes_back_and_the_spec_is_mapped() {
    let prod = Prod::start(rbd()).await;
    put_firmware(&prod, b"vars-1", b"guest-secret-1").await;
    let dr = Dr::start(&prod, json!({})).await;
    let spec: FolderSpec = serde_json::from_value(json!({ "name": "dr", "kind": "vm" })).unwrap();
    let folder: Folder = Resource::new("dr", spec);
    dr.env.cluster.create(&folder).await.unwrap();
    let _agent = dr.agent();
    dr.wait("the first round", |r| r.status.last_try.is_some())
        .await;
    put_firmware(&prod, b"vars-2", b"guest-secret-2").await;
    let r = dr.good_round().await;
    let extra = json!({ "folder": folder.id });
    let vm = recovered(
        &dr,
        &recover(&dr, r.status.points[0].id, false, extra).await,
    )
    .await;
    let state = dr.env.dir.path().join("state");
    let read = |p| std::fs::read(p).unwrap();
    assert_eq!(read(uefi_vars_path(&state, vm.id)), b"vars-1");
    assert_eq!(read(tpm_state_path(&state, vm.id)), b"guest-secret-1");
    assert_eq!(vm.status.tpm_node, Some(dr.env.node));
    assert_eq!(vm.spec.folder, Some(folder.id));
}

/// NIC가 없는 VM `web`(시험망 없이 시험할 수 있다)을 복제하는 두 클러스터와 엔진
async fn with_engine() -> (Prod, Dr, orbivisor_api::DrScheduler) {
    let prod = Prod::start(rbd()).await;
    let cluster = &prod.env.cluster;
    let mut web = cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    web.spec.nics.clear();
    cluster
        .update_spec(web.id, None, web.labels.clone(), &web.spec)
        .await
        .unwrap();
    let dr = Dr::start(&prod, json!({ "interval_secs": 3600 })).await;
    let config = orbivisor_api::DrSchedulerConfig {
        tick: Duration::from_millis(50),
    };
    let engine = orbivisor_api::DrScheduler::spawn(dr.env.state.clone(), config);
    (prod, dr, engine)
}

impl Dr {
    /// 실행을 시작해 끝나고 계획에 적힐 때까지 기다린다.
    async fn run(&self, action: &str, body: Value) -> DrRun {
        let path = format!("/dr-plans/web-tier/actions/{action}");
        let run = ok(self.admin.post(&path, body).await).await;
        let id: Uuid = run["id"].as_str().unwrap().parse().unwrap();
        let until = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let run = self.env.cluster.get::<DrRunSpec>(id).unwrap().unwrap();
            let plan = self.env.cluster.get::<RecoveryPlanSpec>(run.spec.plan);
            if run.status.state.is_finished() && plan.unwrap().unwrap().status.run.is_none() {
                return run;
            }
            assert!(tokio::time::Instant::now() < until, "{run:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn vm(&self, name: &str) -> Vm {
        let vm = self.env.cluster.get_by_name::<VmSpec>(name).unwrap();
        vm.unwrap_or_else(|| panic!("no VM {name}"))
    }
}

/// 시험은 복제를 멈추지 않고, 재해 장애 조치는 마지막 시점의 디스크로 켠다. 다시 돌리면 되살린 VM을 그대로 둔다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_then_a_disaster_failover_from_points() {
    let (prod, dr, _engine) = with_engine().await;
    let _agent = dr.agent();
    let (r, _) = history(&prod, &dr, 2).await;
    let run = dr.run("test", json!({})).await;
    assert_eq!(run.status.state, DrRunState::Succeeded, "{run:?}");
    let step = &run.status.steps[0];
    assert_eq!(step.backup_id, r.status.points.last().map(|p| p.id));
    let copy = dr.vm(step.new_vm.as_deref().unwrap());
    let heads: Vec<Uuid> = r.spec.volumes.iter().map(|d| d.volume).collect();
    assert!(disks(&dr, &copy).iter().all(|v| !heads.contains(&v.id)));
    assert!(!dr.replica().unwrap().spec.paused);

    let disaster = json!({ "mode": "disaster", "confirm": "web-tier" });
    let run = dr.run("failover", disaster.clone()).await;
    assert_eq!(run.status.state, DrRunState::Succeeded, "{run:?}");
    let web = dr.vm("web");
    let used: Vec<Uuid> = disks(&dr, &web).iter().map(|v| v.id).collect();
    assert_eq!(used, heads);
    assert_eq!(dr.replica().unwrap().status.phase, ReplicaPhase::Recovered);
    // 돌아온 운영 쪽에서 끌 VM은 그쪽의 id로 적는다.
    let source = prod.env.cluster.get_by_name::<VmSpec>("web").unwrap();
    let plan = dr.env.cluster.get_by_name::<RecoveryPlanSpec>("web-tier");
    let pending = plan.unwrap().unwrap().status.source_fence_pending;
    assert_eq!(pending[0].source_id, source.map(|v| v.id));

    let again = dr.run("failover", disaster).await;
    let step = &again.status.steps[0];
    assert_eq!((step.phase, step.vm_id), (DrPhase::Skipped, Some(web.id)));
}

/// 계획된 이전은 꺼진 뒤의 시점을 받아 켠다: 마지막 쓰기까지 있다. 토큰에는 백업과 끄기 권한만 있으면 된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_planned_failover_takes_the_last_writes_without_an_admin_token() {
    let (prod, dr, _engine) = with_engine().await;
    let _agent = dr.agent();
    history(&prod, &dr, 1).await;
    prod.storage.poke(prod.disks[1], MIB, &[9; 700]);
    let planned = json!({ "mode": "planned", "confirm": "web-tier" });
    let path = "/dr-plans/web-tier/actions/failover";
    let (status, e) = dr.admin.post(path, planned.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
    let problems = e["details"]["problems"].as_array();
    let problems = problems.unwrap_or_else(|| panic!("{e}"));
    let codes: Vec<&Value> = problems.iter().map(|p| &p["code"]).collect();
    assert_eq!(codes, [&json!("token_privilege")], "{e}");

    let scope =
        json!({ "privileges": ["backup.create", "vm.power"], "targets": [{ "type": "root" }] });
    let body = json!({ "name": "dr-planned", "scope": scope });
    let made = ok(prod.admin.post("/tokens", body).await).await;
    let cluster = &dr.env.cluster;
    let mut remote = cluster.get_by_name::<RemoteSpec>("prod").unwrap().unwrap();
    remote.spec.token = made["secret"].as_str().unwrap().into();
    cluster
        .update_spec(remote.id, None, remote.labels.clone(), &remote.spec)
        .await
        .unwrap();
    let run = dr.run("failover", planned).await;
    assert_eq!(run.status.state, DrRunState::Succeeded, "{run:?}");
    assert_eq!(disk_contents(&dr, &dr.vm("web")), prod.contents());
}

/// 되돌리기: 옛 VM을 지우고 그 디스크에 달라진 조각만 받는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reverse_plan_reuses_the_old_disks() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::empty(&prod).await;
    let old = dr.old_vm(prod.contents()).await;
    // 옛 VM을 백업 API로 받던 도구가 남긴 기준 스냅샷은 지워진다. 그 이름이 아닌 것은 둔다.
    let checkpoint = checkpoint_name(Some("dr"), Uuid::now_v7());
    let pool = dr.env.cluster.get_by_name::<StoragePoolSpec>("shared");
    let pool = pool.unwrap().unwrap();
    for tag in [checkpoint.as_str(), "by-hand"] {
        let format = ImageFormat::Qcow2;
        let made = dr.storage.snapshot_create(&pool, old[0], format, tag);
        made.await.unwrap();
    }
    prod.storage.poke(prod.disks[0], 3 * MIB, &[5; 200]);
    let (status, e) = dr.plan("?overwrite_vms=db", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{e}");
    ok(dr.plan("?overwrite_vms=web", json!({})).await).await;
    let _agent = dr.agent();
    let r = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    assert_eq!((&r.status.error, &r.status.warning), (&None, &None));
    assert_eq!(prod.disks.map(|d| dr.head(&r, Some(d)).unwrap()), old);
    assert_eq!(r.status.last_bytes, Some(64 * KIB as u64));
    assert_eq!((r.spec.reuse, r.status.points[0].suspicious), (None, false));
    dr.assert_last_point(&prod, &r, &prod.contents());
    let web = dr.env.cluster.get_by_name::<VmSpec>("web").unwrap();
    assert!(web.is_none());
    for id in old {
        let v = dr.env.cluster.get::<VolumeSpec>(id).unwrap().unwrap();
        assert_eq!(v.spec.replica_of, Some(r.id));
    }
    let tags = dr.storage.snapshot_tags(&pool, old[0], ImageFormat::Qcow2);
    let point = point_tag(r.status.points[0].id);
    assert_eq!(tags.await.unwrap(), ["by-hand".to_owned(), point]);
}

/// 회차 중에 노드가 죽으면 운영 쪽 세션이 열린 채 남는다. 다음 회차는 리스를 기다리지 않고 그것을 닫고 연다. 남의 사슬은 둔다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_left_open_is_closed_by_the_next_round() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::start(&prod, json!({})).await;
    let _agent = dr.agent();
    dr.good_round().await;
    let tasks = prod.env.cluster.list::<TaskSpec>().unwrap().1;
    let ours = tasks.iter().find_map(|t| match &t.spec.op {
        TaskOp::BackupApiSession { chain, .. } => chain.clone(),
        _ => None,
    });
    let state = async |id: &str| {
        let path = format!("/backup-sessions/{id}");
        ok(prod.admin.get(&path).await).await["state"].clone()
    };
    let mut left = Vec::new();
    for chain in [ours.unwrap().as_str(), "other"] {
        let body = json!({ "chain": chain });
        let opened = prod.admin.post("/vms/web/backup-sessions", body).await;
        let id = ok(opened).await["id"].as_str().unwrap().to_string();
        while state(&id).await != "ready" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        left.push(id);
    }
    dr.good_round().await;
    assert_eq!(state(&left[0]).await, "aborted");
    assert_eq!(state(&left[1]).await, "ready");
    let open = ok(prod.admin.get("/backup-sessions?open=true").await).await;
    let open: Vec<_> = open.as_array().unwrap().iter().map(|s| &s["id"]).collect();
    assert_eq!(open, [&json!(left[1])]);
}

/// 켜진 VM의 디스크는 넘겨받지 않는다: 요청에서도, 첫 회차 전에 켠 때에도. 켰던 VM은 다시 꺼도 새로 쓴 것이 있으므로 지우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_vm_is_never_taken_over() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::empty(&prod).await;
    let theirs = prod.contents().map(|d| vec![0x55; d.len()]);
    let old = dr.old_vm(theirs.clone()).await;
    let power = async |action: &str| {
        let path = format!("/vms/web/actions/{action}");
        let task = ok(dr.admin.post(&path, json!({})).await).await;
        let done = dr.admin.wait_task(&task).await;
        assert_eq!(done["status"]["state"], "succeeded", "{done}");
    };
    power("start").await;
    let (status, e) = dr.plan("?overwrite_vms=web", json!({})).await;
    assert_eq!(
        (status, &e["code"]),
        (StatusCode::CONFLICT, &json!("vm_running"))
    );
    assert!(dr.replica().is_none());
    power("stop?mode=force").await;
    ok(dr.plan("?overwrite_vms=web", json!({})).await).await;
    power("start").await;
    let r = dr.wait("the refusal", |r| r.spec.reuse.is_none()).await;
    let error = r.status.error.unwrap();
    assert!(error.contains("VM \"web\" was started"), "{error}");
    assert!(r.spec.paused);
    power("stop?mode=force").await;
    let _agent = dr.agent();
    let resume = format!("/dr-replicas/{}/actions/resume", r.name);
    ok(dr.admin.post(&resume, json!({})).await).await;
    let r = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    dr.assert_last_point(&prod, &r, &prod.contents());
    assert_eq!(old.map(|id| dr.storage.contents(id).unwrap()), theirs);
    assert_eq!(dr.vm("web").spec.disks[0].volume, "old-0");
}

/// 맞는 디스크가 없으면 옛 VM을 그대로 두고 처음부터 받으며, 그 까닭을 알린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn different_disks_start_from_nothing() {
    let prod = Prod::start(rbd()).await;
    let dr = Dr::empty(&prod).await;
    let bigger = prod.contents().map(|d| vec![0x55; d.len() + MIB]);
    let old = dr.old_vm(bigger.clone()).await;
    ok(dr.plan("?overwrite_vms=web", json!({})).await).await;
    let _agent = dr.agent();
    let r = dr
        .wait("the first round", |r| r.status.last_try.is_some())
        .await;
    let warning = r.status.warning.clone().unwrap();
    assert!(warning.contains("no disk of VM \"web\""), "{warning}");
    dr.assert_last_point(&prod, &r, &prod.contents());
    assert_eq!(dr.vm("web").spec.disks[0].volume, "old-0");
    assert_eq!(old.map(|id| dr.storage.contents(id).unwrap()), bigger);
}
