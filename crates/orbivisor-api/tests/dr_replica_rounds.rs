//! 복제 회차(계획 196 2부): 진짜 API로 이은 두 클러스터에서 운영 쪽 VM의 디스크가 시점마다 그대로 옮겨지는지, 증분·해시 견주기·끊김·찬 풀·
//! 의심스러운 변경에서 시점을 지키는지 본다. 저장소는 두 쪽 모두 가짜다.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::StatusCode as Http;
use axum::response::IntoResponse;
use common::{Client, Env, FakeStorage, TlsServer, WAIT, vm_request};
use orbivisor_api::{ReplicaAgent, ReplicaAgentConfig, ReplicaKeeper, ReplicaKeeperConfig};
use orbivisor_types::backup_api::parse_checkpoint;
use orbivisor_types::dr::replica::{
    ReplicaPhase, VmReplica, VmReplicaSpec, VmReplicaStatus, point_tag,
};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, Volume, VolumeSpec};
use orbivisor_types::task::TaskSpec;
use orbivisor_types::vm::VmSpec;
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
        let spec = json!({
            "source": "prod", "pool": "shared", "rpo_target_secs": 300, "replication": replication,
            "groups": [{ "name": "web", "vms": [{ "vm": "web" }] }]
        });
        ok(admin
            .post("/dr-plans", json!({ "name": "web-tier", "spec": spec }))
            .await)
        .await;
        let config = ReplicaKeeperConfig {
            tick: Duration::from_millis(20),
            ..Default::default()
        };
        let keeper = ReplicaKeeper::spawn(env.state.clone(), config);
        let dr = Self {
            env,
            admin,
            storage,
            _keeper: keeper,
        };
        dr.wait("the replica", |_| true).await;
        dr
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
    assert_eq!(
        (r.status.checkpoint, r.status.pending),
        (Some(last.id), None)
    );
    // 설정은 바뀌지 않았으므로 하나만 있다.
    assert_eq!(r.status.settings.len(), 1);
    assert_eq!(
        r.status.settings[&last.settings]["disks"][0]["volume"],
        "root"
    );
    for d in prod.disks {
        let tags = prod.storage.tags(d);
        let left: Vec<_> = tags.iter().filter_map(|t| parse_checkpoint(t)).collect();
        let [(Some(chain), id)] = &left[..] else {
            panic!("{left:?}")
        };
        assert!(chain.starts_with("dr-") && *id == last.id, "{left:?}");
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
    let lost_session = r.status.points[1].id;
    assert_eq!(r.status.pending, Some(lost_session));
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
