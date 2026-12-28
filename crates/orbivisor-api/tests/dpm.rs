//! 리더 전원 관리자(계획 93-6): 시계를 주고 [`PowerTicker::tick_once`]를 직접 부른다(배경 고리는 띄우지 않는다). 부하는
//! `AppState.dpm_history`(노드 이름마다 CPU %)로 준다. node1은 Env 노드(리더·유일한 투표 노드), node2~node5는 저장소에만
//! 있는 켜진 비투표 노드이고 그 Task(비우기·대기·깨우기)는 시험이 끝낸다.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Env, WAIT};
use orbivisor_api::{GpuStatusTicker, PowerTicker};
use orbivisor_cluster::types::{NodeId, OrbNode};
use orbivisor_cluster::{Cluster, ClusterConfig};
use orbivisor_driver::Hypervisor;
use orbivisor_types::dpm::{
    NodePower, NodePowerSpec, NodePowerStatus, PowerBy, PowerPhase, WakeKind, WakeVerified,
};
use orbivisor_types::gpu::{
    GpuDevice, GpuIsolation, GpuMode, GpuPool, GpuPoolSpec, GpuRequest, GpuSelector, NodeGpus,
};
use orbivisor_types::metrics::{Cf, HistoryQuery, HistoryReply, Tier};
use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{PowerState, Vm, VmHaStatus, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 노드 이름 → CPU %(없으면 10)
type Loads = Arc<Mutex<BTreeMap<String, f32>>>;

fn history(loads: Loads) -> orbivisor_api::power_manager::DpmHistory {
    Arc::new(move |node: &Node, q: HistoryQuery| {
        let v = loads
            .lock()
            .unwrap()
            .get(&node.name)
            .copied()
            .unwrap_or(10.0);
        let n = usize::try_from(((q.until - q.from) / 60_000).max(1)).unwrap();
        Ok(HistoryReply {
            tier: Tier::Min1,
            step_ms: 60_000,
            start: q.from,
            columns: BTreeMap::from([(
                "cpu".to_string(),
                Cf {
                    avg: vec![Some(v); n],
                    max: vec![Some(v); n],
                    min: vec![],
                },
            )]),
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: vec![],
            host_mem_mib: None,
            lb_members: vec![],
            lb_proxies: vec![],
        })
    })
}

struct Rig {
    env: Env,
    loads: Loads,
    ticker: PowerTicker,
    /// 이름 → id(node1 포함)
    ids: BTreeMap<String, Uuid>,
}

impl Rig {
    /// node2~(`extra`+1): 켜짐, WoL(같은 서브넷)로 깨우고 깨우기 시험을 마친 노드
    async fn start(extra: usize) -> Self {
        let loads: Loads = Arc::default();
        let l = loads.clone();
        let env = Env::start_with_state(move |s| s.dpm_history = Some(history(l))).await;
        let mut ids = BTreeMap::from([("node1".to_string(), env.node)]);
        for i in 2..extra + 2 {
            let name = format!("node{i}");
            let id = add_node(&env, &name, i).await;
            let mut p: NodePower = Resource::new(
                &name,
                serde_json::from_value(json!({
                    "wake": [{ "kind": "wol", "mac": mac(i) }],
                    "standby_w": 10.0,
                }))
                .unwrap(),
            );
            p.id = id;
            p.status.wake_verified = Some(WakeVerified {
                method: WakeKind::Wol,
                at: 1,
                secs: 60,
            });
            env.cluster.create(&p).await.unwrap();
            ids.insert(name, id);
        }
        let ticker = PowerTicker::new(env.state.clone());
        Self {
            env,
            loads,
            ticker,
            ids,
        }
    }

    fn id(&self, name: &str) -> Uuid {
        self.ids[name]
    }

    async fn dpm(&self, settings: Value) {
        let (status, body) = self
            .env
            .admin()
            .await
            .patch("/settings", json!({ "energy": { "dpm": settings } }), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    fn load(&self, name: &str, cpu: f32) {
        self.loads.lock().unwrap().insert(name.into(), cpu);
    }

    async fn tick(&mut self, at: u64) -> bool {
        self.ticker.tick_once(at).await
    }

    fn power(&self, name: &str) -> NodePowerStatus {
        power_of(&self.env.cluster, self.id(name))
    }

    /// 게시판에서 `name`이 후보가 아닌 첫 까닭(없으면 빈 문자열)
    fn skipped(&self, name: &str) -> String {
        let id = self.id(name).to_string();
        self.board()["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["node"] == id.as_str())
            .map_or_else(String::new, |s| s["code"].as_str().unwrap().to_string())
    }

    fn board(&self) -> Value {
        serde_json::to_value(self.env.state.placement.dpm()).unwrap()
    }

    async fn online(&self, name: &str, online: bool) {
        set_online(&self.env.cluster, self.id(name), online).await;
    }

    /// `name`을 대기로 둔다(꺼짐).
    async fn asleep(&self, name: &str, at: u64) {
        let id = self.id(name);
        let mut p = self.env.cluster.get::<NodePowerSpec>(id).unwrap().unwrap();
        p.status.phase = PowerPhase::Standby;
        p.status.since = at;
        p.status.by = Some(PowerBy::Dpm);
        self.env
            .cluster
            .update_status::<NodePowerSpec>(id, &p.status)
            .await
            .unwrap();
        self.online(name, false).await;
    }

    /// 비우기부터 대기까지(이 노드의 Task를 끝내고 꺼 둔다)
    async fn sleep_through(&mut self, name: &str, at: u64) {
        let drain = self.power(name).task.unwrap();
        finish(&self.env.cluster, drain).await;
        self.tick(at).await;
        let s = self.power(name);
        assert_eq!(s.phase, PowerPhase::PoweringOff, "{s:?}");
        finish(&self.env.cluster, s.task.unwrap()).await;
        self.online(name, false).await;
        self.tick(at + 1).await;
        assert_eq!(self.power(name).phase, PowerPhase::Standby);
    }
}

fn mac(i: usize) -> String {
    format!("52:54:00:00:00:{i:02x}")
}

async fn add_node(env: &Env, name: &str, i: usize) -> Uuid {
    let mut node: Node = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.2:0".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    node.status = NodeStatus {
        online: true,
        cpus: 4,
        memory_mib: 8192,
        hypervisor: "mock".into(),
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        interfaces: vec![
            serde_json::from_value(json!({
                "name": "eno1", "kind": "ethernet", "state": "up", "mac": mac(i),
                "addresses": [format!("10.0.0.{}/24", 10 + i)],
            }))
            .unwrap(),
        ],
        ..Default::default()
    };
    env.cluster.create(&node).await.unwrap();
    node.id
}

async fn set_online(cluster: &Cluster, id: Uuid, online: bool) {
    let node = cluster.get::<NodeSpec>(id).unwrap().unwrap();
    let status = NodeStatus {
        online,
        ..node.status
    };
    cluster
        .update_status::<NodeSpec>(id, &status)
        .await
        .unwrap();
}

fn power_of(cluster: &Cluster, id: Uuid) -> NodePowerStatus {
    cluster.get::<NodePowerSpec>(id).unwrap().unwrap().status
}

async fn finish(cluster: &Cluster, task: Uuid) {
    cluster
        .update_status::<TaskSpec>(task, &TaskStatus::record(TaskState::Succeeded, None))
        .await
        .unwrap();
}

fn task(cluster: &Cluster, id: Uuid) -> Task {
    cluster.get::<TaskSpec>(id).unwrap().unwrap()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// 한가한 클러스터(auto): 비투표 노드 하나를 대기에 넣는다 — 비우기 → `node-standby` → 꺼짐 → 대기(아낀 Wh). 한 번에 하나이고
/// 끄기 사이 쉼(30분)이 지나야 다음을 본다. `GET /dpm`이 단계·행동·아낀 Wh를 보인다.
#[tokio::test]
async fn an_idle_cluster_puts_one_learner_in_standby_at_a_time() {
    let mut rig = Rig::start(4).await;
    let t = now();
    // 꺼져 있으면 아무것도 하지 않는다.
    rig.tick(t).await;
    assert_eq!(rig.board()["hold"], "mode_off");
    assert_eq!(rig.power("node2").phase, PowerPhase::Active);
    rig.dpm(json!({ "mode": "auto" })).await;
    assert!(rig.tick(t).await);
    let s = rig.power("node2");
    assert_eq!(s.phase, PowerPhase::Evacuating, "{}", rig.board());
    assert_eq!(s.by, Some(PowerBy::Dpm));
    let board = rig.board();
    assert_eq!(board["actions"][0]["action"], "standby", "{board}");
    assert_eq!(board["actions"][0]["name"], "node2");
    assert_eq!(rig.skipped("node1"), "leader");
    // 한 번에 하나
    rig.tick(t + 10).await;
    assert_eq!(rig.board()["hold"], "in_transition");
    for n in ["node3", "node4", "node5"] {
        assert_eq!(rig.power(n).phase, PowerPhase::Active);
    }
    rig.sleep_through("node2", t + 20).await;
    // 쉼: 30분 안에는 다음을 끄지 않는다.
    rig.tick(t + 600).await;
    assert_eq!(rig.power("node3").phase, PowerPhase::Active);
    assert_eq!(rig.skipped("node3"), "cooldown", "{}", rig.board());
    // 30분 뒤 — 켜진 노드가 node1·node3·node4·node5 넷이라 하나 더(최소 3)
    rig.tick(t + 1900).await;
    assert_eq!(
        rig.power("node3").phase,
        PowerPhase::Evacuating,
        "{}",
        rig.board()
    );
    rig.sleep_through("node3", t + 1910).await;
    // 켜진 노드 셋 — 더는 끄지 않는다.
    rig.tick(t + 3900).await;
    assert_eq!(rig.power("node4").phase, PowerPhase::Active);
    assert_eq!(rig.skipped("node4"), "min_hosts", "{}", rig.board());
    let (status, dpm) = rig.env.admin().await.get("/dpm").await;
    assert_eq!(status, StatusCode::OK, "{dpm}");
    assert_eq!(dpm["settings"]["mode"], "auto");
    assert_eq!(dpm["standby"], 2);
    assert_eq!(
        dpm["board"]["actions"].as_array().unwrap().len(),
        2,
        "{dpm}"
    );
    let node2 = dpm["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "node2")
        .unwrap();
    assert_eq!(node2["phase"], "standby");
    assert_eq!(node2["cycles"], 1);
    // viewer도 본다.
    let viewer = rig.env.user("viewer", "viewer").await;
    assert_eq!(viewer.get("/dpm").await.0, StatusCode::OK);
}

/// 투표 노드뿐(리더 하나)이면 아무것도 끄지 않는다.
#[tokio::test]
async fn voters_only_stay_on() {
    let mut rig = Rig::start(0).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    assert!(!rig.tick(now()).await);
    let board = rig.board();
    assert_eq!(rig.skipped("node1"), "leader", "{board}");
    assert!(
        board["recommendations"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
}

/// 높은 부하(켜기 창 5분)는 대기 노드를 깨운다(WoL `node-wake` Task). 깨어나면 `active`.
#[tokio::test]
async fn high_load_wakes_a_standby_node() {
    let mut rig = Rig::start(3).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    let t = now();
    rig.asleep("node2", t - 3600).await;
    rig.tick(t).await;
    assert_eq!(rig.power("node2").phase, PowerPhase::Standby);
    rig.load("node3", 95.0);
    // 부하 기록은 5분마다 읽는다.
    rig.tick(t + 60).await;
    assert_eq!(rig.power("node2").phase, PowerPhase::Standby);
    assert!(rig.tick(t + 301).await);
    let s = rig.power("node2");
    assert_eq!(s.phase, PowerPhase::Waking, "{}", rig.board());
    let wake = task(&rig.env.cluster, s.task.unwrap());
    assert!(matches!(wake.spec.op, TaskOp::NodeWake { .. }), "{wake:?}");
    assert_eq!(rig.board()["actions"][0]["detail"], "load");
    assert_eq!(rig.board()["hold"], "waking");
    rig.online("node2", true).await;
    rig.tick(t + 400).await;
    assert_eq!(rig.power("node2").phase, PowerPhase::Active);
}

/// 켜진 노드가 죽으면(recommend 모드에서도 — `auto_wake_for_ha`) 깨운다.
#[tokio::test]
async fn a_node_failure_wakes_even_in_recommend_mode() {
    let mut rig = Rig::start(3).await;
    rig.dpm(json!({ "mode": "recommend" })).await;
    let t = now();
    rig.asleep("node2", t - 3600).await;
    rig.online("node4", false).await;
    rig.tick(t).await;
    assert_eq!(
        rig.power("node2").phase,
        PowerPhase::Waking,
        "{}",
        rig.board()
    );
    assert_eq!(rig.board()["actions"][0]["detail"], "node_failure");
}

/// 배치가 자리 없음으로 거절하면(`no_node`) 리더가 적고 대기 노드를 깨운다.
#[tokio::test]
async fn a_placement_shortfall_wakes_a_standby_node() {
    let mut rig = Rig::start(3).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    let t = now();
    rig.asleep("node2", t - 3600).await;
    rig.tick(t).await;
    assert_eq!(rig.power("node2").phase, PowerPhase::Standby);
    // 어느 켜진 노드에도 브리지가 없는 네트워크
    let admin = rig.env.admin().await;
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "dmz", "spec": { "bridge": "vmbr9", "vlan": 20 } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut big = common::vm_request("big");
    big["spec"]["nics"][0]["network"] = json!("dmz");
    let (status, body) = admin.post("/vms", big).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.post("/vms/big/actions/start", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "no_node", "{body}");
    assert!(rig.env.state.placement.shortfall_at().is_some());
    rig.tick(t + 5).await;
    assert_eq!(
        rig.power("node2").phase,
        PowerPhase::Waking,
        "{}",
        rig.board()
    );
    assert_eq!(rig.board()["actions"][0]["detail"], "shortfall");
}

/// 노드 `node`에서 도는 GPU VM(`a100` 하나, 저장소에 바로). `waiting`이면 HA가 GPU 자리를 기다리는 꺼진 VM이다.
async fn gpu_vm(env: &Env, name: &str, node: Uuid, waiting: bool) {
    let mut spec: VmSpec =
        serde_json::from_value(common::vm_request(name)["spec"].clone()).unwrap();
    spec.gpus = vec![GpuRequest::new("a100")];
    spec.node = Some(node);
    let mut vm: Vm = Resource::new(name, spec);
    if waiting {
        vm.status.phase = VmPhase::Failed;
        vm.status.ha = Some(VmHaStatus {
            waiting: Some("insufficient_gpu".into()),
            ..Default::default()
        });
    } else {
        vm.spec.power = PowerState::Running;
        vm.status.phase = VmPhase::Running;
        vm.status.node = Some(node);
    }
    env.cluster.create(&vm).await.unwrap();
}

/// 계획 94-5: GPU VM이 도는 노드는 끄지 않는다(`gpu_vms` — 라이브로 옮길 수 없다).
#[tokio::test]
async fn a_node_running_gpu_vms_is_not_put_in_standby() {
    let mut rig = Rig::start(3).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    gpu_vm(&rig.env, "train", rig.id("node2"), false).await;
    rig.tick(now()).await;
    assert_eq!(rig.skipped("node2"), "gpu_vms", "{}", rig.board());
    assert_eq!(rig.power("node2").phase, PowerPhase::Active);
}

/// 계획 94-5: HA가 GPU 자리를 기다리는 VM(`ha.waiting: insufficient_gpu`)이 있으면 그 풀의 장치를 가진 대기 노드를 깨운다
/// (`insufficient_gpu`). 장치가 없는 대기 노드는 그 까닭으로 깨우지 않는다.
#[tokio::test]
async fn a_vm_waiting_for_gpus_wakes_a_standby_gpu_node() {
    let mut rig = Rig::start(4).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    let t = now();
    rig.asleep("node2", t - 3600).await;
    rig.asleep("node4", t - 3600).await;
    let id = rig.id("node4");
    let node = rig.env.cluster.get::<NodeSpec>(id).unwrap().unwrap();
    let mut status = node.status.clone();
    status.gpus = Some(NodeGpus {
        devices: vec![GpuDevice {
            address: "0000:40:00.0".into(),
            vendor_id: "10de".into(),
            device_id: "20b5".into(),
            iommu_group: Some(0),
            isolation: GpuIsolation::Isolated,
            driver: Some("vfio-pci".into()),
            ..Default::default()
        }],
        ..Default::default()
    });
    rig.env
        .cluster
        .update_status::<NodeSpec>(id, &status)
        .await
        .unwrap();
    let pool: GpuPool = Resource::new(
        "a100",
        GpuPoolSpec {
            mode: GpuMode::Passthrough,
            select: Some(GpuSelector {
                vendor_id: "10de".into(),
                device_ids: vec!["20b5".into()],
                ..Default::default()
            }),
            devices: vec![],
            vgpu_types: vec![],
            mig_layout: vec![],
            allowed_folders: vec![],
            description: None,
            enabled: true,
        },
    );
    rig.env.cluster.create(&pool).await.unwrap();
    GpuStatusTicker::new(rig.env.state.clone())
        .tick_once()
        .await;
    rig.tick(t).await;
    assert_eq!(rig.power("node4").phase, PowerPhase::Standby);
    gpu_vm(&rig.env, "train", rig.id("node3"), true).await;
    rig.tick(t + 5).await;
    assert_eq!(
        rig.power("node4").phase,
        PowerPhase::Waking,
        "{}",
        rig.board()
    );
    assert_eq!(rig.power("node2").phase, PowerPhase::Standby);
    assert_eq!(rig.board()["actions"][0]["detail"], "insufficient_gpu");
}

/// 깨어나지 않으면 15분 뒤 `wake_failed`이고, 아직 필요하면 다음 대기 노드를 깨운다.
#[tokio::test]
async fn a_failed_wake_moves_on_to_the_next_node() {
    let mut rig = Rig::start(4).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    let t = now();
    rig.asleep("node2", t - 7200).await;
    rig.asleep("node3", t - 3600).await;
    rig.load("node4", 95.0);
    rig.tick(t).await;
    let first = if rig.power("node2").phase == PowerPhase::Waking {
        "node2"
    } else {
        "node3"
    };
    let second = if first == "node2" { "node3" } else { "node2" };
    assert_eq!(
        rig.power(first).phase,
        PowerPhase::Waking,
        "{}",
        rig.board()
    );
    assert_eq!(rig.power(second).phase, PowerPhase::Standby);
    // WoL을 보낸 Task는 끝났지만 노드가 돌아오지 않는다.
    finish(&rig.env.cluster, rig.power(first).task.unwrap()).await;
    rig.tick(t + 901).await;
    assert_eq!(rig.power(first).phase, PowerPhase::WakeFailed);
    rig.tick(t + 902).await;
    assert_eq!(
        rig.power(second).phase,
        PowerPhase::Waking,
        "{}",
        rig.board()
    );
}

/// 모드를 `off`로 바꾸면 대기 노드를 모두 깨우고, DPM이 비우던 노드는 되돌린다.
#[tokio::test]
async fn turning_dpm_off_wakes_every_node() {
    let mut rig = Rig::start(5).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    let t = now();
    rig.asleep("node2", t - 7200).await;
    rig.asleep("node3", t - 7200).await;
    rig.tick(t).await;
    let evacuating = ["node4", "node5", "node6"]
        .into_iter()
        .find(|n| rig.power(n).phase == PowerPhase::Evacuating)
        .expect("one node evacuates");
    rig.dpm(json!({ "mode": "off" })).await;
    assert!(rig.tick(t + 10).await);
    assert_eq!(rig.power("node2").phase, PowerPhase::Waking);
    assert_eq!(rig.power("node3").phase, PowerPhase::Waking);
    let s = rig.power(evacuating);
    assert_eq!(s.phase, PowerPhase::Active);
    assert!(s.last_error.unwrap().contains("standby cancelled"));
    let node = rig
        .env
        .cluster
        .get::<NodeSpec>(rig.id(evacuating))
        .unwrap()
        .unwrap();
    assert!(!node.spec.maintenance);
    // 기본값으로 돌아가면 설정에서 빠진다.
    let settings = rig
        .env
        .cluster
        .get_by_name::<orbivisor_types::settings::SettingsSpec>(
            orbivisor_types::settings::SETTINGS_NAME,
        )
        .unwrap()
        .unwrap();
    assert!(settings.spec.energy.is_none(), "{:?}", settings.spec.energy);
}

/// 업그레이드 Task가 열려 있으면 끄지 않는다. 다른 판의 노드(`dpm`을 모름)가 있어도 쉰다.
#[tokio::test]
async fn upgrades_and_mixed_versions_pause_standby() {
    let mut rig = Rig::start(4).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    let mut up: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::NodeUpgrade,
            target: rig.id("node5"),
            node: rig.id("node5"),
        },
    );
    up.name = up.id.to_string();
    rig.env.cluster.create(&up).await.unwrap();
    let t = now();
    rig.tick(t).await;
    assert_eq!(rig.board()["hold"], "upgrading", "{}", rig.board());
    assert_eq!(rig.power("node2").phase, PowerPhase::Active);
    finish(&rig.env.cluster, up.id).await;
    let old = add_node(&rig.env, "old", 9).await;
    let mut node = rig.env.cluster.get::<NodeSpec>(old).unwrap().unwrap();
    node.status
        .features
        .retain(|f| f != orbivisor_types::node::DPM);
    rig.env
        .cluster
        .update_status::<NodeSpec>(old, &node.status)
        .await
        .unwrap();
    rig.tick(t + 10).await;
    assert_eq!(rig.board()["hold"], "mixed_versions", "{}", rig.board());
    assert_eq!(rig.power("node2").phase, PowerPhase::Active);
}

/// recommend: 추천을 게시하고(같은 일이면 id 그대로), 적용하면 리더가 다시 본 뒤 비우기를 시작한다. 바뀐 뒤의 적용은 409,
/// 없는 추천은 404, operator는 403.
#[tokio::test]
async fn recommendations_are_published_and_applied_after_a_recheck() {
    let mut rig = Rig::start(4).await;
    rig.dpm(json!({ "mode": "recommend" })).await;
    let t = now();
    assert!(rig.tick(t).await);
    let (_, dpm) = rig.env.admin().await.get("/dpm").await;
    let rec = dpm["board"]["recommendations"][0].clone();
    assert_eq!(rec["action"], "standby", "{dpm}");
    assert_eq!(rec["name"], "node2");
    assert_eq!(rig.power("node2").phase, PowerPhase::Active);
    assert!(!rig.tick(t + 10).await);
    assert_eq!(rig.board()["recommendations"][0]["id"], rec["id"]);
    let path = format!("/dpm/recommendations/{}/apply", rec["id"].as_str().unwrap());
    let operator = rig.env.user("operator", "operator").await;
    assert_eq!(
        operator.post(&path, json!({})).await.0,
        StatusCode::FORBIDDEN
    );
    let admin = rig.env.admin().await;
    let (status, body) = admin
        .post(
            &format!("/dpm/recommendations/{}/apply", Uuid::new_v4()),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "recommendation_not_found");
    // 모드가 바뀌면 낡은 추천
    rig.dpm(json!({ "mode": "off" })).await;
    let (status, body) = admin.post(&path, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "recommendation_stale");
    rig.dpm(json!({ "mode": "recommend" })).await;
    let (status, task) = admin.post(&path, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["kind"], "node-drain");
    assert_eq!(rig.power("node2").phase, PowerPhase::Evacuating);
    assert_eq!(rig.power("node2").by, Some(PowerBy::Dpm));
    let board = rig.board();
    assert!(
        board["recommendations"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{board}"
    );
    assert_eq!(board["actions"][0]["action"], "standby");
    // 같은 것을 다시 적용 — 이미 없다.
    assert_eq!(admin.post(&path, json!({})).await.0, StatusCode::NOT_FOUND);
}

/// 미리 보기: 바꿀 설정을 얹어 판단해 보고 아무것도 바꾸지 않는다. 틀린 설정은 400(PATCH도).
#[tokio::test]
async fn preview_uses_the_given_settings() {
    let rig = Rig::start(4).await;
    let admin = rig.env.admin().await;
    let (status, now_off) = admin.post("/dpm/preview", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{now_off}");
    assert_eq!(now_off["plan"]["hold"], "mode_off");
    let (status, auto) = admin
        .post("/dpm/preview", json!({ "settings": { "mode": "auto" } }))
        .await;
    assert_eq!(status, StatusCode::OK, "{auto}");
    assert_eq!(auto["settings"]["mode"], "auto");
    assert_eq!(
        auto["plan"]["off"]["node"],
        rig.id("node2").to_string(),
        "{auto}"
    );
    assert_eq!(rig.power("node2").phase, PowerPhase::Active);
    let (status, body) = admin
        .post(
            "/dpm/preview",
            json!({ "settings": { "target_low_pct": 5 } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "energy": { "dpm": { "target_low_pct": 5 } } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "energy": { "dpm": { "nope": 1 } } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// 리더가 바뀌어도 비우기는 이어지거나(새 리더가 다시 보아 맞으면) 되돌려진다(모드 off). 옛 리더는 게시판을 비운다.
#[tokio::test]
async fn a_new_leader_continues_or_reverts_an_evacuation() {
    let mut rig = Rig::start(4).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    let t = now();
    rig.tick(t).await;
    assert_eq!(rig.power("node2").phase, PowerPhase::Evacuating);
    // 둘째 구성원(새 리더가 될 것)
    let id = NodeId(Uuid::now_v7());
    let mut config = ClusterConfig::new(id, rig.env.dir.path().join("second"));
    config.raft = openraft::Config {
        heartbeat_interval: 50,
        election_timeout_min: 300,
        election_timeout_max: 600,
        ..Default::default()
    };
    let second = Arc::new(
        Cluster::open(config, rig.env.router.network(id))
            .await
            .unwrap(),
    );
    rig.env.router.register(id, &second);
    rig.env
        .cluster
        .add_learner(id, OrbNode::single(format!("second-{id}")))
        .await
        .unwrap();
    let mut me: Node = Resource::new(
        "second",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.3:0".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    me.id = id.0;
    me.status = NodeStatus {
        online: true,
        cpus: 4,
        memory_mib: 8192,
        hypervisor: "mock".into(),
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        ..Default::default()
    };
    rig.env.cluster.create(&me).await.unwrap();
    rig.env
        .cluster
        .change_membership([id].into())
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + WAIT * 3;
    while second.members().leader != Some(id) || rig.env.cluster.members().leader != Some(id) {
        assert!(tokio::time::Instant::now() < deadline, "no new leader");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 옛 리더: 아무것도 하지 않고 게시판을 비운다.
    assert!(!rig.tick(t + 10).await);
    assert!(rig.env.state.placement.dpm().is_none());
    // 새 리더의 상태와 관리자
    let hv: Arc<dyn Hypervisor> = rig.env.hv.clone();
    let mut state = orbivisor_api::AppState::new(
        second.clone(),
        id.0,
        hv,
        rig.env.dir.path().join("uploads2"),
    );
    state.dpm_history = Some(history(rig.loads.clone()));
    let state = Arc::new(state);
    let mut ticker = PowerTicker::new(state.clone());
    let node2 = rig.id("node2");
    // 다시 보아 맞으면 이어간다(비우기 Task 그대로).
    let drain = power_of(&second, node2).task;
    ticker.tick_once(t + 20).await;
    let s = power_of(&second, node2);
    assert_eq!(
        s.phase,
        PowerPhase::Evacuating,
        "{:?}",
        state.placement.dpm()
    );
    assert_eq!(s.task, drain);
    // 모드 off → 되돌림
    let mut settings = second
        .get_by_name::<orbivisor_types::settings::SettingsSpec>(
            orbivisor_types::settings::SETTINGS_NAME,
        )
        .unwrap()
        .unwrap();
    settings.spec.energy = None;
    second
        .update_spec(settings.id, None, settings.labels.clone(), &settings.spec)
        .await
        .unwrap();
    ticker.tick_once(t + 30).await;
    let s = power_of(&second, node2);
    assert_eq!(s.phase, PowerPhase::Active, "{s:?}");
    assert!(s.last_error.unwrap().contains("DPM was turned off"));
    let board = serde_json::to_value(state.placement.dpm()).unwrap();
    assert_eq!(board["actions"][0]["action"], "revert", "{board}");
}

/// 대기 노드의 BMC가 켜졌다고 답하는데 15분 넘게 등록하지 않으면 게시판에 남아 경보가 된다 — 여기서는 게시판 기록까지.
/// (`node_wake_failed` 경보 자체는 `tests/alerts.rs`.)
#[tokio::test]
async fn the_bmc_of_a_standby_node_is_read_every_five_minutes() {
    use common::fake_bmc::Bmc;
    use orbivisor_types::fence::{FenceMethod, NodeFence, NodeFenceSpec, RedfishFence};
    let mut rig = Rig::start(3).await;
    rig.dpm(json!({ "mode": "auto" })).await;
    let (bmc, url) = Bmc::start(1).await;
    let node2 = rig.id("node2");
    let mut fence: NodeFence = Resource::new(
        "node2",
        NodeFenceSpec {
            methods: vec![FenceMethod::Redfish(RedfishFence {
                url: format!("{url}/"),
                user: "admin".into(),
                password: Some("pw".into()),
                system_id: None,
                ca_pem: None,
                insecure: false,
            })],
        },
    );
    fence.id = node2;
    rig.env.cluster.create(&fence).await.unwrap();
    let t = now();
    rig.asleep("node2", t - 3600).await;
    // BMC: 켜짐(가짜 BMC는 처음에 켜져 있다)
    rig.tick(t).await;
    assert_eq!(rig.env.state.placement.powered_on().get(&node2), Some(&t));
    // 꺼지면 빠진다(5분 뒤 다시 읽음).
    bmc.off.store(true, std::sync::atomic::Ordering::SeqCst);
    rig.tick(t + 60).await;
    assert!(rig.env.state.placement.powered_on().contains_key(&node2));
    rig.tick(t + 301).await;
    assert!(!rig.env.state.placement.powered_on().contains_key(&node2));
}
