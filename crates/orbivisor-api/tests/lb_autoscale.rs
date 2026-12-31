//! 부하 분산 자동 확장·축소(계획 156): 설정의 검사와 권한, 늘리기(복제 → 켜기 → 붙이기)와 줄이기(떼기 → 끄기 → 지우기)를
//! 가짜 지표·스토리지와 넣어 준 시각으로 끝까지, 지우기 안전 규칙, 실패와 물러나기.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Client, Env, FakeStorage, sdn, vm_request};
use orbivisor_api::AutoscaleTicker;
use orbivisor_peer::{HistoryError, MetricsReply, MetricsSource};
use orbivisor_types::load_balancer::{LoadBalancer, LoadBalancerSpec};
use orbivisor_types::metrics::{
    HistoryQuery, HistoryReply, HistoryScope, MetricsQuery, MetricsScope, VmSample, VmSeries,
};
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::LB_AUTOSCALE;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, Volume, VolumePhase, VolumeSpec};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 가짜 지표가 목록 기록으로 낼 부하 분산기
static LISTED: Mutex<Uuid> = Mutex::new(Uuid::nil());

/// 가짜 지표가 읽지 못하는 기록: 부하 분산기 id와 통신(`lb`)·자동 확장(`scale`)
static BROKEN: Mutex<Vec<(Uuid, &str)>> = Mutex::new(Vec::new());

/// 첫 고리의 시각(유닉스 초)
const T0: u64 = 1_800_000_000;

/// 모든 VM이 같은 CPU 사용률을 낸다.
#[derive(Default)]
struct Load(Mutex<f64>);

impl Load {
    fn set(&self, cpu: f64) {
        *self.0.lock().unwrap() = cpu;
    }
}

impl MetricsSource for Load {
    fn read(&self, q: &MetricsQuery) -> MetricsReply {
        let sample: VmSample = serde_json::from_value(json!({
            "t": 1, "cpu": *self.0.lock().unwrap(), "mem_rss_mib": null,
            "disk_read_bps": null, "disk_write_bps": null, "disk_read_iops": null, "disk_write_iops": null,
            "net_rx_bps": null, "net_tx_bps": null,
        }))
        .unwrap();
        let ids = match &q.scope {
            MetricsScope::Vms { ids, .. } => ids.clone(),
            _ => vec![],
        };
        MetricsReply {
            node: None,
            vms: ids
                .into_iter()
                .map(|vm| VmSeries {
                    vm,
                    node: Uuid::nil(),
                    samples: vec![sample.clone()],
                })
                .collect(),
        }
    }

    /// 부하 분산 모니터링(계획 178)이 읽는 칸 하나
    fn history(&self, q: &HistoryQuery) -> Result<HistoryReply, HistoryError> {
        let broken = match &q.scope {
            HistoryScope::Lb { id } => Some((*id, "lb")),
            HistoryScope::LbScale { id } => Some((*id, "scale")),
            _ => None,
        };
        if broken.is_some_and(|b| BROKEN.lock().unwrap().contains(&b)) {
            return Err(HistoryError::Io("broken".into()));
        }
        let column = match &q.scope {
            HistoryScope::Lb { .. } => "lb_new".to_string(),
            HistoryScope::LbScale { .. } => "lb_members".to_string(),
            HistoryScope::LbList => LISTED.lock().unwrap().to_string(),
            other => panic!("{other:?}"),
        };
        Ok(serde_json::from_value(json!({
            "tier": "raw5s", "step_ms": 5000, "start": 0,
            "columns": { column: { "avg": [2.0], "max": [], "min": [] } }, "stats": {},
        }))
        .unwrap())
    }
}

struct Rig {
    env: Env,
    admin: Client,
    storage: Arc<FakeStorage>,
    load: Arc<Load>,
    ticker: AutoscaleTicker,
    now: u64,
    web: Uuid,
}

impl Rig {
    /// SDN 네트워크 `t1`(라우터에 붙음), 켜진 VM `web`(디스크 `root`), 그것을 멤버로 둔 부하 분산기 `front`
    async fn start() -> Self {
        let load = Arc::new(Load::default());
        let metrics = load.clone();
        let mut env = Env::start_with_state(move |s| s.metrics = Some(metrics)).await;
        let admin = env.admin().await;
        sdn(&env).await;
        let pool = Resource::new(
            "local",
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: env.dir.path().join("local"),
                },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        env.cluster.create(&pool).await.unwrap();
        env.pool_ready("local").await;
        let storage = Arc::new(FakeStorage::default());
        for name in ["root", "extra"] {
            let mut v: Volume = Resource::new(
                name,
                VolumeSpec {
                    shared: false,
                    encryption: None,
                    pool: "local".into(),
                    size_bytes: 1 << 20,
                    format: ImageFormat::Qcow2,
                    content: Default::default(),
                    base: None,
                    replica_of: None,
                },
            );
            v.status.phase = VolumePhase::Ready;
            v.status.node = Some(env.node);
            env.cluster.create(&v).await.unwrap();
            storage.set_size(v.id, v.spec.size_bytes);
        }
        env.stop_runner().await;
        env.start_runner_with(storage.clone()).await;
        ok(admin
            .post(
                "/networks",
                json!({ "name": "t1", "spec": { "sdn": {}, "subnets": [{ "cidr": "10.10.0.0/24" }] } }),
            )
            .await);
        ok(admin
            .post(
                "/routers",
                json!({ "name": "r1", "spec": { "interfaces": [{ "network": "t1" }] } }),
            )
            .await);
        let mut req = vm_request("web");
        req["spec"]["nics"] = json!([{ "network": "t1", "model": "virtio" }]);
        req["spec"]["disks"] = json!([{ "volume": "root", "bus": "virtio-blk" }]);
        let vm = ok(admin.post("/vms", req).await);
        let task = admin.act("web", "start").await;
        assert_eq!(task["status"]["state"], "succeeded", "{task}");
        let member = json!({ "vm": vm["id"], "mac": vm["spec"]["nics"][0]["mac"], "port": 8080 });
        ok(admin
            .post(
                "/load-balancers",
                json!({ "name": "front", "spec": { "network": "t1",
                    "listeners": [{ "protocol": "tcp", "port": 80, "members": [member] }] } }),
            )
            .await);
        let ticker = AutoscaleTicker::new(env.state.clone());
        Rig {
            web: vm["id"].as_str().unwrap().parse().unwrap(),
            env,
            admin,
            storage,
            load,
            ticker,
            now: T0,
        }
    }

    fn config(&self) -> Value {
        json!({ "source": self.web, "max_clones": 2,
            "scale_out": { "cpu_percent": 90, "minutes": 1 }, "scale_in": { "percent": 40, "minutes": 1 } })
    }

    async fn patch(&self, body: Value) -> (StatusCode, Value) {
        self.admin.patch("/load-balancers/front", body, None).await
    }

    async fn enable(&self) {
        let (status, body) = self.patch(json!({ "autoscale": self.config() })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    fn lb(&self) -> LoadBalancer {
        let lb = self.env.cluster.get_by_name::<LoadBalancerSpec>("front");
        lb.unwrap().unwrap()
    }

    /// 복제의 단계들(만든 차례)
    fn phases(&self) -> Vec<String> {
        let state = self.lb().status.autoscale.unwrap_or_default();
        let phase = |p| {
            serde_json::to_value(p)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        };
        state.clones.into_iter().map(|c| phase(c.phase)).collect()
    }

    fn vms(&self) -> Vec<Vm> {
        self.env.cluster.list::<VmSpec>().unwrap().1
    }

    fn clone(&self) -> Vm {
        self.vms().into_iter().find(|v| v.id != self.web).unwrap()
    }

    fn volumes(&self) -> usize {
        self.env.cluster.list::<VolumeSpec>().unwrap().1.len()
    }

    /// `secs`초 뒤의 고리
    async fn after(&mut self, secs: u64) {
        self.now += secs;
        self.ticker.tick_once(self.now).await;
    }

    /// 단계가 `want`가 될 때까지 10초씩 고리를 돌린다. 고리마다 리더가 바뀐 것처럼 새 키퍼로 한다(`fresh`).
    async fn until(&mut self, want: &[&str], fresh: bool) {
        for _ in 0..200 {
            if self.phases() == want {
                return;
            }
            if fresh {
                self.ticker = AutoscaleTicker::new(self.env.state.clone());
            }
            self.after(10).await;
            // Task 실행기와 VM 맞추기가 따라올 틈
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{:?} != {want:?}: {:?}", self.phases(), self.lb().status);
    }

    /// 부하를 주어 복제 하나를 붙인다.
    async fn scale_out(&mut self) {
        self.enable().await;
        self.load.set(95.0);
        self.after(0).await;
        self.after(60).await;
        assert_eq!(self.phases(), ["preparing"]);
        self.load.set(60.0);
        self.until(&["in-service"], false).await;
    }

    /// 한가하게 해 줄이기를 시작시킨다.
    async fn go_idle(&mut self) {
        self.load.set(5.0);
        self.after(300).await;
        self.after(60).await;
        assert_eq!(self.phases(), ["draining"]);
    }
}

fn ok((status, body): (StatusCode, Value)) -> Value {
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

fn read((status, body): (StatusCode, Value)) -> Value {
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn refused((status, body): (StatusCode, Value), want: StatusCode, code: &str) {
    assert_eq!(status, want, "{body}");
    assert_eq!(body["code"], code, "{body}");
}

/// 늘리기: 바쁜 채로 1분이면 원본을 복제해 켜고, 1분 뒤 같은 포트로 붙인다. 원본은 켜진 그대로고 스펙에는 복제가 없다.
/// 리스너를 고쳐도 복제가 따라온다. 줄이기: 떼고 끄고 VM과 디스크를 지운다. 단계마다 리더가 바뀌어도 복제는 하나다.
#[tokio::test]
async fn scales_out_and_back_in() {
    let mut rig = Rig::start().await;
    rig.enable().await;
    let pid = rig.env.pid(rig.web).await.unwrap();
    rig.load.set(95.0);
    rig.after(0).await;
    rig.after(50).await;
    assert!(rig.phases().is_empty(), "less than a minute");
    rig.after(10).await;
    assert_eq!(rig.phases(), ["preparing"]);
    rig.load.set(60.0);
    rig.until(&["starting"], true).await;
    rig.until(&["in-service"], false).await;

    let copy = rig.clone();
    assert!(copy.name.starts_with("web-as-"), "{}", copy.name);
    assert_eq!(copy.status.phase, VmPhase::Running);
    assert_eq!(
        rig.env.pid(rig.web).await,
        Some(pid),
        "the source kept running"
    );
    assert!(rig.env.cluster.list::<SnapshotSpec>().unwrap().1.is_empty());
    let tasks = rig.env.cluster.list::<TaskSpec>().unwrap().1;
    let clones = tasks
        .iter()
        .filter(|t| matches!(t.spec.op, TaskOp::VmClone { .. }));
    assert_eq!(clones.count(), 1);

    let (_, view) = rig.admin.get("/load-balancers/front?live=false").await;
    assert_eq!(
        view["spec"]["listeners"][0]["members"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let members = view["members"].as_array().unwrap();
    assert_eq!(members.len(), 2, "{view}");
    assert_eq!(members[1]["vm_name"], copy.name.as_str());
    assert_eq!(members[1]["port"], 8080);
    assert_ne!(members[0]["ip"], members[1]["ip"]);

    let mut listeners = view["spec"]["listeners"].clone();
    listeners[0]["port"] = json!(81);
    let (status, body) = rig.patch(json!({ "listeners": listeners })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, view) = rig.admin.get("/load-balancers/front?live=false").await;
    assert_eq!(view["members"][1]["listener"], "tcp/81", "{view}");

    // 한가해도 쉬는 5분 동안은 그대로다.
    rig.load.set(5.0);
    rig.after(10).await;
    rig.after(60).await;
    assert_eq!(rig.phases(), ["in-service"]);
    rig.after(300).await;
    assert_eq!(rig.phases(), ["draining"]);
    let (_, view) = rig.admin.get("/load-balancers/front?live=false").await;
    assert_eq!(view["members"].as_array().unwrap().len(), 1, "{view}");
    assert_eq!(rig.clone().status.phase, VmPhase::Running, "still draining");
    rig.until(&["deleting"], true).await;
    rig.until(&[], true).await;
    assert_eq!(rig.vms().len(), 1);
    assert_eq!(rig.volumes(), 2, "root and extra are left");
    assert_eq!(rig.env.pid(rig.web).await, Some(pid));
    let events = rig.lb().status.autoscale.unwrap().events;
    let kinds: Vec<Value> = events.iter().map(|e| json!(e.kind)).collect();
    assert_eq!(kinds, ["scale-out", "attached", "scale-in", "removed"]);
    // 원본뿐이면 한가해도 더 줄이지 않는다.
    rig.after(400).await;
    rig.after(400).await;
    assert_eq!(rig.vms().len(), 1);
}

/// 사람이 손댄 복제는 지우지 않고 떼어 둔다: 스냅샷, 나중에 붙인 디스크, 바뀐 레이블. 최대 수는 지켜진다.
#[tokio::test]
async fn touched_clones_are_held_not_deleted() {
    for touch in ["snapshot", "disk", "label"] {
        let mut rig = Rig::start().await;
        rig.scale_out().await;
        let copy = rig.clone();
        match touch {
            "snapshot" => {
                let (_, task) = rig
                    .admin
                    .post(
                        &format!("/vms/{}/snapshots", copy.id),
                        json!({ "name": "keep", "memory": false }),
                    )
                    .await;
                rig.admin.wait_task(&task).await;
            }
            _ => {
                let mut spec = copy.spec.clone();
                let mut labels = copy.labels.clone();
                if touch == "disk" {
                    let mut disk = spec.disks[0].clone();
                    disk.volume = "extra".into();
                    spec.disks.push(disk);
                } else {
                    labels.clear();
                }
                let write = rig.env.cluster.update_spec(copy.id, None, labels, &spec);
                write.await.unwrap();
            }
        }
        rig.go_idle().await;
        rig.until(&["held"], false).await;
        rig.after(600).await;
        assert_eq!(rig.vms().len(), 2, "{touch}");
        let clone = rig.lb().status.autoscale.unwrap().clones.remove(0);
        assert!(clone.reason.is_some(), "{touch}");
    }
}

/// 사용자가 지운 복제는 목록에서 빠지고, 뗀 뒤에 사용자가 떼어 간 디스크는 지우지 않는다.
#[tokio::test]
async fn user_changes_are_respected() {
    let mut rig = Rig::start().await;
    rig.scale_out().await;
    let copy = rig.clone();
    let id = copy.id.to_string();
    rig.admin
        .send(rig.admin.http.post(format!(
            "{}/api/v1/vms/{id}/actions/stop?mode=force",
            rig.admin.base
        )))
        .await;
    for _ in 0..200 {
        let vm = rig.clone();
        if vm.status.phase == VmPhase::Stopped {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut spec = rig.clone().spec;
    spec.disks.clear();
    let write = rig
        .env
        .cluster
        .update_spec(copy.id, None, copy.labels.clone(), &spec);
    write.await.unwrap();
    rig.go_idle().await;
    rig.until(&[], false).await;
    assert_eq!(rig.vms().len(), 1);
    assert_eq!(rig.volumes(), 3, "the detached disk is kept");

    // 두 번째 복제는 사용자가 지운다.
    rig.load.set(95.0);
    rig.after(300).await;
    rig.after(60).await;
    rig.load.set(60.0);
    rig.until(&["in-service"], false).await;
    let copy = rig.clone();
    rig.env
        .cluster
        .delete::<VmSpec>(copy.id, None)
        .await
        .unwrap();
    rig.after(10).await;
    assert!(rig.phases().is_empty());
}

/// 복제가 실패하면 남기는 것 없이 물러났다가 다시 한다. 그새 같은 이름을 쓴 남의 VM은 건드리지 않는다.
#[tokio::test]
async fn a_failed_clone_backs_off() {
    let mut rig = Rig::start().await;
    rig.enable().await;
    rig.load.set(95.0);
    rig.after(0).await;
    rig.after(60).await;
    assert_eq!(rig.phases(), ["preparing"]);
    let name = rig.lb().status.autoscale.unwrap().clones[0].name.clone();
    rig.storage.pause();
    rig.after(10).await;
    rig.storage.reached().await;
    ok(rig.admin.post("/vms", vm_request(&name)).await);
    rig.storage.resume();
    rig.until(&[], false).await;
    let state = rig.lb().status.autoscale.unwrap();
    assert_eq!(state.failures, 1);
    assert_eq!(state.retry_at, rig.now + 60);
    let why = state.last_error.unwrap();
    assert!(why.contains("cloning the source VM failed"), "{why}");
    assert_eq!((rig.vms().len(), rig.volumes()), (2, 2));
    rig.after(50).await;
    assert!(rig.phases().is_empty(), "backing off");
    rig.after(10).await;
    assert_eq!(rig.phases(), ["preparing"]);
}

/// 최대 수를 낮추면 부하와 상관없이 줄이고, 멈춰 두면(`enabled: false`) 움직이지 않는다.
#[tokio::test]
async fn max_clones_and_pause() {
    let mut rig = Rig::start().await;
    rig.scale_out().await;
    let capped = |rig: &Rig| rig.lb().status.autoscale.unwrap().capped_since.is_some();
    assert!(!capped(&rig));
    // 최대 수인데 계속 바쁘면 상태에 적는다(경보 `sdn_lb_autoscale_max`). 한가해지면 지운다.
    let mut full = rig.config();
    full["max_clones"] = json!(1);
    rig.patch(json!({ "autoscale": full })).await;
    rig.load.set(95.0);
    rig.after(600).await;
    rig.after(600).await;
    assert_eq!(rig.phases(), ["in-service"]);
    assert!(capped(&rig));
    rig.load.set(50.0);
    rig.after(10).await;
    assert!(!capped(&rig));
    let mut paused = rig.config();
    paused["enabled"] = json!(false);
    paused["max_clones"] = json!(0);
    let (status, body) = rig.patch(json!({ "autoscale": paused })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rig.after(600).await;
    assert_eq!(rig.phases(), ["in-service"]);
    paused["enabled"] = json!(true);
    rig.patch(json!({ "autoscale": paused })).await;
    rig.load.set(80.0);
    rig.after(10).await;
    assert_eq!(rig.phases(), ["draining"]);
    // 줄이는 중에는 없앨 수 없다.
    refused(
        rig.patch(json!({ "autoscale": null })).await,
        StatusCode::CONFLICT,
        "autoscale_busy",
    );
    rig.until(&[], false).await;
    assert_eq!(rig.vms().len(), 1);
}

/// 없애면 복제는 보통 VM과 멤버로 남고, 상태를 치우기 전에는 다시 켤 수 없다. 복제가 있으면 원본을 바꾸거나 부하 분산기를
/// 지울 수 없다.
#[tokio::test]
async fn turning_it_off_keeps_the_clones_as_members() {
    let mut rig = Rig::start().await;
    rig.scale_out().await;
    let copy = rig.clone();
    refused(
        rig.admin.delete("/load-balancers/front").await,
        StatusCode::CONFLICT,
        "autoscale_has_clones",
    );
    let mut listeners = json!(rig.lb().spec.listeners);
    let member = json!({ "vm": copy.id, "mac": copy.spec.nics[0].mac, "port": 9 });
    listeners[0]["members"].as_array_mut().unwrap().push(member);
    let mut other = rig.config();
    other["source"] = json!(copy.id);
    refused(
        rig.patch(json!({ "autoscale": other, "listeners": listeners }))
            .await,
        StatusCode::CONFLICT,
        "autoscale_has_clones",
    );
    // 리스너 포트를 함께 바꿔도 복제가 남는다.
    let mut listeners = json!(rig.lb().spec.listeners);
    listeners[0]["port"] = json!(81);
    let (status, body) = rig
        .patch(json!({ "autoscale": null, "listeners": listeners }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let members = &rig.lb().spec.listeners[0].members;
    assert_eq!(members.len(), 2);
    assert_eq!((members[1].vm, members[1].port), (Some(copy.id), 8080));
    refused(
        rig.patch(json!({ "autoscale": rig.config() })).await,
        StatusCode::CONFLICT,
        "autoscale_busy",
    );
    refused(
        rig.admin.delete("/load-balancers/front").await,
        StatusCode::CONFLICT,
        "autoscale_busy",
    );
    rig.after(10).await;
    assert!(rig.lb().status.autoscale.is_none());
    rig.load.set(1.0);
    rig.enable().await;
    rig.after(0).await;
    rig.after(600).await;
    assert_eq!(rig.vms().len(), 2, "a former clone is never deleted");
    let (status, _) = rig.admin.delete("/load-balancers/front").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// 설정의 검사와 권한: 원본이 멤버가 아님, 템플릿 아님·메모리 조건의 에이전트, 옛 노드, 원본을 지울 권한이 없는 사용자.
/// 원본을 읽을 수 없는 사용자에게는 복제 목록이 보이지 않는다.
#[tokio::test]
async fn settings_are_checked() {
    let mut rig = Rig::start().await;
    let mut cfg = rig.config();
    cfg["source"] = json!(Uuid::now_v7());
    refused(
        rig.patch(json!({ "autoscale": cfg })).await,
        StatusCode::BAD_REQUEST,
        "invalid_load_balancer",
    );
    let mut cfg = rig.config();
    cfg["scale_out"] = json!({ "memory_percent": 90, "minutes": 5 });
    cfg["scale_in"]["minutes"] = json!(5);
    refused(
        rig.patch(json!({ "autoscale": cfg })).await,
        StatusCode::BAD_REQUEST,
        "invalid_autoscale",
    );
    let token = |privileges: Value| {
        rig.admin.post(
            "/tokens",
            json!({ "name": format!("t{}", Uuid::now_v7().simple()),
                "scope": { "privileges": privileges, "targets": [{ "type": "root" }] } }),
        )
    };
    let client = |body: Value| Client {
        base: rig.env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().into()),
    };
    let all = [
        "system.read",
        "network.config",
        "network.assign",
        "vm.clone",
        "vm.config",
        "vm.create",
        "vm.power",
        "vm.delete",
        "storage.allocate",
    ];
    // 하나라도 없으면 거절한다.
    for missing in [
        "vm.clone",
        "vm.config",
        "vm.create",
        "vm.power",
        "vm.delete",
        "storage.allocate",
    ] {
        let some: Vec<&str> = all.iter().copied().filter(|p| *p != missing).collect();
        let user = client(ok(token(json!(some)).await));
        let (status, body) = user
            .patch(
                "/load-balancers/front",
                json!({ "autoscale": rig.config() }),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{missing}: {body}");
    }
    let user = client(ok(token(json!(all)).await));
    let (status, body) = user
        .patch(
            "/load-balancers/front",
            json!({ "autoscale": rig.config() }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = rig.patch(json!({ "autoscale": null })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rig.env.without_feature(LB_AUTOSCALE).await;
    refused(
        rig.patch(json!({ "autoscale": rig.config() })).await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    rig.after(10).await;
}

/// 부하 분산기만 읽을 수 있는 사용자에게는 복제 이름·까닭이 보이지 않는다(목록·하나).
#[tokio::test]
async fn clones_are_hidden_from_users_who_cannot_see_the_source() {
    let mut rig = Rig::start().await;
    rig.scale_out().await;
    let network = rig.env.cluster.get_by_name::<NetworkSpec>("t1");
    let network = network.unwrap().unwrap().id;
    let made = ok(rig
        .admin
        .post(
            "/tokens",
            json!({ "name": "reader", "scope": { "privileges": ["system.read", "network.config", "network.assign"],
                "targets": [{ "type": "object", "kind": "load-balancer", "id": rig.lb().id },
                    { "type": "object", "kind": "network", "id": network }] } }),
        )
        .await);
    let user = Client {
        base: rig.env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(made["secret"].as_str().unwrap().into()),
    };
    let name = rig.clone().name;
    for path in ["/load-balancers/front", "/load-balancers"] {
        let seen = rig.admin.get(path).await.1.to_string();
        assert!(seen.contains(&name), "{path}: {seen}");
        let seen = user.get(path).await.1.to_string();
        assert!(seen.contains("front"), "{path}: {seen}");
        assert!(!seen.contains(&name), "{path}: {seen}");
    }
    // 모니터링(계획 178): 수치는 보이고 VM의 이름·주소와 자동 확장은 보이지 않는다.
    *LISTED.lock().unwrap() = rig.lb().id;
    let path = "/load-balancers/front/metrics?range=hour";
    let all = read(rig.admin.get(path).await);
    assert_eq!(all["columns"]["lb_new"]["avg"], json!([2.0]), "{all}");
    assert_eq!(all["autoscale"]["lb_members"]["avg"], json!([2.0]), "{all}");
    assert!(all["members"].to_string().contains(&name), "{all}");
    assert!(all["members"][0]["ip"].is_string(), "{all}");
    let seen = read(user.get(path).await);
    assert_eq!(seen["columns"], all["columns"]);
    assert!(seen.get("autoscale").is_none(), "{seen}");
    assert_eq!(seen["members"].as_array().unwrap().len(), 2, "{seen}");
    for m in seen["members"].as_array().unwrap() {
        for hidden in ["vm", "vm_name", "ip"] {
            assert!(m.get(hidden).is_none(), "{hidden}: {seen}");
        }
    }
    let id = rig.lb().id.to_string();
    let list = read(user.get("/metrics/load-balancers").await);
    assert_eq!(list["items"][&id], json!([2.0]), "{list}");
    let other = ok(rig
        .admin
        .post(
            "/tokens",
            json!({ "name": "other", "scope": { "privileges": ["system.read"],
                "targets": [{ "type": "object", "kind": "network", "id": network }] } }),
        )
        .await);
    let other = Client {
        base: rig.env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(other["secret"].as_str().unwrap().into()),
    };
    let list = read(other.get("/metrics/load-balancers").await);
    assert_eq!(list["items"], json!({}), "{list}");
    assert!(other.get(path).await.0.is_client_error());
    // 멈추기의 답에도 없다.
    let mut paused = rig.config();
    paused["enabled"] = json!(false);
    let (status, body) = user
        .patch(
            "/load-balancers/front",
            json!({ "autoscale": paused }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains(&name), "{body}");
    // 최대 수를 낮추면 복제를 지우므로 그 VM의 권한이 있어야 한다.
    paused["max_clones"] = json!(0);
    let (status, body) = user
        .patch(
            "/load-balancers/front",
            json!({ "autoscale": paused }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// 지우기 직전에 떼어 간 디스크와, 다른 부하 분산기가 쓰는 복제는 지우지 않는다.
#[tokio::test]
async fn late_changes_are_respected() {
    let mut rig = Rig::start().await;
    rig.scale_out().await;
    rig.go_idle().await;
    rig.until(&["deleting"], false).await;
    let copy = rig.clone();
    let mut spec = copy.spec.clone();
    spec.disks.clear();
    let write = rig
        .env
        .cluster
        .update_spec(copy.id, None, copy.labels.clone(), &spec);
    write.await.unwrap();
    rig.until(&[], false).await;
    assert_eq!(rig.vms().len(), 1);
    assert_eq!(rig.volumes(), 3, "the detached disk is kept");

    rig.load.set(95.0);
    rig.after(300).await;
    rig.after(60).await;
    rig.load.set(60.0);
    rig.until(&["in-service"], false).await;
    let copy = rig.clone();
    ok(rig
        .admin
        .post(
            "/load-balancers",
            json!({ "name": "other", "spec": { "network": "t1", "listeners": [{
                "protocol": "tcp", "port": 81,
                "members": [{ "vm": copy.id, "mac": copy.spec.nics[0].mac, "port": 81 }] }] } }),
        )
        .await);
    rig.go_idle().await;
    rig.until(&["held"], false).await;
    let reason = rig.lb().status.autoscale.unwrap().clones.remove(0).reason;
    assert!(reason.unwrap().contains("other"));
    assert_eq!(rig.vms().len(), 2);
}

/// 원본이 지워졌어도 멈추고, 까닭을 보고, 복제를 멤버로 남긴 채 없앨 수 있다.
#[tokio::test]
async fn a_deleted_source_does_not_lock_the_settings() {
    let mut rig = Rig::start().await;
    rig.scale_out().await;
    let copy = rig.clone();
    rig.env
        .cluster
        .delete::<VmSpec>(rig.web, None)
        .await
        .unwrap();
    rig.after(10).await;
    let seen = rig.admin.get("/load-balancers/front").await.1.to_string();
    assert!(seen.contains(&copy.name), "{seen}");
    let mut paused = rig.config();
    paused["enabled"] = json!(false);
    let (status, body) = rig.patch(json!({ "autoscale": paused })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = rig.patch(json!({ "autoscale": null })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let members = rig.lb().spec.listeners[0].members.clone();
    assert!(members.iter().any(|m| m.vm == Some(copy.id)), "{members:?}");
}

/// 복제가 붙어 있어도, 매니페스트에 자동 확장이 없어도 드리프트가 아니고 적용해도 설정·복제가 남는다. 내보낸 원본은 VM 이름이다.
#[tokio::test]
async fn manifests_do_not_drift() {
    let mut rig = Rig::start().await;
    rig.scale_out().await;
    let one = rig.admin.get("/manifests/LoadBalancer/front").await.1;
    assert_eq!(one["spec"]["autoscale"]["source"], "web", "{one}");
    assert_eq!(
        one["spec"]["listeners"][0]["members"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let plan = |doc: Value| {
        rig.admin
            .post("/apply?dry_run=true", json!({ "documents": [doc] }))
    };
    let same = plan(one.clone()).await.1;
    assert_eq!(same["summary"]["unchanged"], 1, "{same}");
    let mut without = one;
    without["spec"].as_object_mut().unwrap().remove("autoscale");
    let same = plan(without).await.1;
    assert_eq!(same["summary"]["unchanged"], 1, "{same}");
}

/// 기록을 주지 못한 노드는 알린다: 자동 확장의 기록만 못 읽어도 `unreachable`에 적고(Q-1965), 통신 기록을 준 노드가 없으면
/// 멤버의 잘못(400)이 아니라 503 `node_unreachable`이다(Q-1964).
#[tokio::test]
async fn missing_records_are_told_apart_from_nothing_happened() {
    let rig = Rig::start().await;
    rig.enable().await;
    let id = rig.lb().id;
    let path = "/load-balancers/front/metrics?range=hour";
    let all = read(rig.admin.get(path).await);
    assert_eq!(all["unreachable"], json!([]), "{all}");
    BROKEN.lock().unwrap().push((id, "scale"));
    let seen = read(rig.admin.get(path).await);
    assert_eq!(seen["autoscale"], json!({}), "{seen}");
    assert_eq!(seen["unreachable"].as_array().unwrap().len(), 1, "{seen}");
    BROKEN.lock().unwrap().push((id, "lb"));
    refused(
        rig.admin.get(path).await,
        StatusCode::SERVICE_UNAVAILABLE,
        "node_unreachable",
    );
}
