//! 계획 92-2: SDN 자동 관리자(`SdnAutoTicker::tick_once`). Task 실행기는 멈추고, 관리자가 만든 Task를 시험이 손으로 끝내고
//! Task가 했을 Raft 쓰기(중앙 목록·노드 `status.sdn`)를 대신한다. 시계는 시험이 준다.

mod common;

use std::collections::BTreeSet;
use std::net::IpAddr;

use common::Env;
use orbivisor_api::SdnAutoTicker;
use orbivisor_types::alert::AlertRuleSpec;
use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus, SDN_BUILTIN};
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::{
    AutoNodeState, AutoRole, CentralHealth, ChassisState, NodeSdn, RaftRole, SDN_NAME, Sdn,
    SdnAuto, SdnCentral, SdnPhase, SdnSpec, SdnStatus,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::task_failure::{TaskFailure, code};
use reqwest::StatusCode;
use serde_json::json;
use uuid::Uuid;

const NOW: u64 = 2_000_000_000;
const RELEASE: &str = "24.03.4";

struct Rig {
    env: Env,
    ticker: SdnAutoTicker,
}

impl Rig {
    /// 실행기를 멈춘 Env. 이 노드(node1, 투표 멤버)에 underlay를 준다.
    async fn start() -> Self {
        let mut env = Env::start().await;
        env.stop_runner().await;
        let ticker = SdnAutoTicker::new(env.state.clone());
        let rig = Self { env, ticker };
        let me = rig.env.node;
        rig.node_status(me, |s| s.underlay = Some("127.0.0.1".parse().unwrap()))
            .await;
        rig
    }

    /// 쓴 API 토큰의 마지막 사용 시각(계획 88 — 뒤에서 적힌다)이 모두 적힐 때까지 기다린다. "쓰지 않음"(리비전 그대로)을 보기
    /// 전에 부른다 — 그러지 않으면 그 뒤늦은 쓰기가 리비전을 올린다. 모든 토큰이 한 번은 쓰였어야 한다.
    async fn settle_tokens(&self) {
        for _ in 0..200 {
            let (_, tokens) = self
                .env
                .cluster
                .list::<orbivisor_types::auth::ApiTokenSpec>()
                .unwrap();
            if tokens.iter().all(|t| t.status.last_used_at.is_some()) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("token last use was not recorded");
    }

    async fn tick(&mut self, now: u64) -> bool {
        self.ticker.tick_once(now).await
    }

    fn sdn(&self) -> Sdn {
        self.env
            .cluster
            .get_by_name::<SdnSpec>(SDN_NAME)
            .unwrap()
            .unwrap()
    }

    /// 자동 관리를 켠 SDN(`status`)을 만든다.
    async fn create_sdn(&self, auto: SdnAuto, status: SdnStatus) {
        let mut sdn: Sdn = Resource::new(
            SDN_NAME,
            SdnSpec {
                lockdown: false,
                auto: Some(auto),
            },
        );
        sdn.status = status;
        self.env.cluster.create(&sdn).await.unwrap();
    }

    async fn sdn_status(&self, change: impl FnOnce(&mut SdnStatus)) {
        let sdn = self.sdn();
        let mut status = sdn.status;
        change(&mut status);
        self.env
            .cluster
            .update_status::<SdnSpec>(sdn.id, &status)
            .await
            .unwrap();
    }

    fn record(&self, node: Uuid) -> Option<AutoNodeState> {
        self.sdn()
            .status
            .auto
            .and_then(|a| a.nodes.get(&node).cloned())
    }

    /// 다른 노드 `name`(온라인, underlay·주소 10.0.0.`n`, 모든 기능)
    async fn add_node(&self, name: &str, n: u8) -> Uuid {
        let mut node: Node = Resource::new(
            name,
            NodeSpec {
                folder: None,
                sdn: None,
                address: format!("10.0.0.{n}:8006"),
                maintenance: false,
                witness: false,
                roles: None,
                host_resources: None,
                gpu: None,
            },
        );
        node.status = NodeStatus {
            online: true,
            hypervisor: "qemu-kvm".into(),
            underlay: Some(IpAddr::from([10, 0, 0, n])),
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            ..NodeStatus::default()
        };
        self.env.cluster.create(&node).await.unwrap();
        node.id
    }

    async fn node_status(&self, id: Uuid, change: impl FnOnce(&mut NodeStatus)) {
        let mut status = self
            .env
            .cluster
            .get::<NodeSpec>(id)
            .unwrap()
            .unwrap()
            .status;
        change(&mut status);
        self.env
            .cluster
            .update_status::<NodeSpec>(id, &status)
            .await
            .unwrap();
    }

    /// 노드가 준비된 chassis라고 알린다(`central`이면 NB·SB 팔로워인 중앙도).
    async fn report(&self, id: Uuid, central: bool) {
        self.node_status(id, |s| {
            s.sdn = Some(NodeSdn {
                chassis: ChassisState::Ready,
                ovn_version: Some(RELEASE.into()),
                central: central.then_some(CentralHealth {
                    nb: RaftRole::Follower,
                    sb: RaftRole::Follower,
                    northd_active: false,
                }),
                ..NodeSdn::default()
            });
        })
        .await;
    }

    /// 끝나지 않은 SDN Task(만든 차례)
    fn tasks(&self) -> Vec<Task> {
        let mut tasks: Vec<Task> = self
            .env
            .cluster
            .list::<TaskSpec>()
            .unwrap()
            .1
            .into_iter()
            .filter(|t| t.spec.op.is_sdn() && !t.status.state.is_finished())
            .collect();
        tasks.sort_by_key(|t| t.id);
        tasks
    }

    /// Task를 손으로 끝낸다(`failure`면 그 코드로 실패). 자리(`pending`)도 Task 끝처럼 놓는다.
    async fn finish(&self, task: &Task, failure: Option<&str>) {
        let status = TaskStatus {
            state: if failure.is_some() {
                TaskState::Failed
            } else {
                TaskState::Succeeded
            },
            error: failure.map(|c| format!("failed: {c}")),
            failure: failure.map(TaskFailure::new),
            ..TaskStatus::default()
        };
        self.env
            .cluster
            .update_status::<TaskSpec>(task.id, &status)
            .await
            .unwrap();
        let id = task.id;
        self.sdn_status(|s| {
            if s.pending.as_ref().is_some_and(|p| p.task == id) {
                s.pending = None;
            }
        })
        .await;
    }

    /// 중앙 Task가 한 일: 중앙 목록에 더하고 그 노드가 중앙이라고 알린다.
    async fn becomes_central(&self, id: Uuid, address: &str) {
        self.sdn_status(|s| {
            s.phase = SdnPhase::Ready;
            s.release = Some(RELEASE.into());
            s.centrals.push(SdnCentral {
                node: id,
                address: address.parse().unwrap(),
            });
        })
        .await;
        self.report(id, true).await;
    }
}

fn ready_status(centrals: &[(Uuid, &str)]) -> SdnStatus {
    SdnStatus {
        phase: SdnPhase::Ready,
        release: Some(RELEASE.into()),
        init_node: centrals.first().map(|c| c.0),
        centrals: centrals
            .iter()
            .map(|(n, a)| SdnCentral {
                node: *n,
                address: a.parse().unwrap(),
            })
            .collect(),
        ..SdnStatus::default()
    }
}

fn sdn_rule_names(env: &Env) -> BTreeSet<String> {
    env.cluster
        .list::<AlertRuleSpec>()
        .unwrap()
        .1
        .into_iter()
        .filter(|r| r.name.starts_with("sdn-"))
        .map(|r| r.name)
        .collect()
}

/// 손 명령 없이: 첫 중앙 → 준비·SDN 경보 여덟 한 번 → 들어온 노드 셋의 chassis → 중앙 둘을 하나씩 더해 셋
#[tokio::test]
async fn bootstrap_chassis_and_centrals_without_commands() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    rig.create_sdn(SdnAuto::default(), SdnStatus::default())
        .await;
    assert!(rig.tick(NOW).await);
    let tasks = rig.tasks();
    assert_eq!(tasks.len(), 1);
    assert!(matches!(
        tasks[0].spec.op,
        TaskOp::SdnInit { address: None }
    ));
    assert_eq!(tasks[0].spec.node, me);
    // 사람이 만든 것이 아니다(요청자 레이블 없음).
    assert!(!tasks[0].labels.contains_key("requested-by"));
    let sdn = rig.sdn();
    assert_eq!(sdn.status.pending.as_ref().unwrap().task, tasks[0].id);
    let record = rig.record(me).unwrap();
    assert_eq!(
        (record.role, record.task),
        (AutoRole::Init, Some(tasks[0].id))
    );
    assert_eq!(
        sdn.status.auto.as_ref().unwrap().last_action.as_deref(),
        Some("setting up OVN on node1 (attempt 1)")
    );
    // 도는 동안은 아무것도 더 하지 않는다.
    rig.tick(NOW + 5).await;
    assert_eq!(rig.tasks().len(), 1);

    rig.finish(&tasks[0], None).await;
    rig.becomes_central(me, "127.0.0.1").await;
    // 기본 안전 규칙(계획 79)이 SDN 정족수를 맡으면 같은 조건의 `sdn-quorum-lost`는 깔지 않는다(경보 두 벌).
    let admin = rig.env.admin().await;
    let (status, body) = admin
        .post(
            "/alert-rules",
            json!({"name": "default-sdn-quorum-lost", "labels": {"orbivisor.io/default": "true"},
                   "spec": {"condition": {"kind": "sdn_quorum_lost"}, "severity": "critical", "targets": []}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    rig.tick(NOW + 10).await;
    assert_eq!(rig.record(me), None);
    let all: BTreeSet<String> = orbivisor_types::alert::sdn::default_rules(&[])
        .into_iter()
        .map(|(n, _)| n.to_string())
        .filter(|n| n != "sdn-quorum-lost")
        .collect();
    assert_eq!(all.len(), 11);
    assert_eq!(sdn_rule_names(&rig.env), all);
    assert!(rig.sdn().status.auto.unwrap().sdn_rules_installed);
    // 지운 경보 규칙은 다시 깔지 않는다.
    let (status, _) = admin.delete("/alert-rules/sdn-chassis-down").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    rig.tick(NOW + 15).await;
    assert_eq!(sdn_rule_names(&rig.env).len(), 10);

    // 노드 셋이 들어온다 → chassis 셋(동시 넷까지)
    let n2 = rig.add_node("n2", 2).await;
    let n3 = rig.add_node("n3", 3).await;
    let n4 = rig.add_node("n4", 4).await;
    rig.tick(NOW + 20).await;
    let tasks = rig.tasks();
    assert_eq!(tasks.len(), 3, "{tasks:?}");
    assert!(tasks.iter().all(|t| t.spec.op == TaskOp::SdnChassisInstall));
    let on: BTreeSet<Uuid> = tasks.iter().map(|t| t.spec.node).collect();
    assert_eq!(on, BTreeSet::from([n2, n3, n4]));
    // 중앙 일은 chassis가 준비될 때까지(후보 없음) 기다린다.
    rig.tick(NOW + 25).await;
    assert_eq!(rig.tasks().len(), 3);
    for t in &tasks {
        rig.finish(t, None).await;
    }
    // 성공했어도 노드가 chassis를 알리기 전에는 다시 깔지 않는다(실험실: 합류에서 준비까지 80초 동안 2초마다 깔았다).
    rig.tick(NOW + 26).await;
    rig.tick(NOW + 28).await;
    assert!(rig.tasks().is_empty(), "{:?}", rig.tasks());
    for t in &tasks {
        rig.report(t.spec.node, false).await;
    }
    // 중앙 둘을 하나씩
    rig.tick(NOW + 30).await;
    let tasks = rig.tasks();
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    assert_eq!(tasks[0].spec.op, TaskOp::SdnCentralAdd);
    let first = tasks[0].spec.node;
    assert_eq!(
        rig.sdn().status.auto.unwrap().waiting.as_deref(),
        Some("adding central 2 of 3")
    );
    rig.tick(NOW + 35).await;
    assert_eq!(rig.tasks().len(), 1);
    rig.finish(&tasks[0], None).await;
    let addr = |id: Uuid| {
        if id == n2 {
            "10.0.0.2"
        } else if id == n3 {
            "10.0.0.3"
        } else {
            "10.0.0.4"
        }
    };
    rig.becomes_central(first, addr(first)).await;
    rig.tick(NOW + 40).await;
    let tasks = rig.tasks();
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    assert_eq!(tasks[0].spec.op, TaskOp::SdnCentralAdd);
    assert_ne!(tasks[0].spec.node, first);
    rig.finish(&tasks[0], None).await;
    rig.becomes_central(tasks[0].spec.node, addr(tasks[0].spec.node))
        .await;
    // 셋이면 끝(넷째로 짝수를 만들지 않는다).
    let before = rig.env.cluster.revision();
    rig.tick(NOW + 45).await;
    assert!(rig.tasks().is_empty());
    assert_eq!(rig.sdn().status.centrals.len(), 3);
    let auto = rig.sdn().status.auto.unwrap();
    assert_eq!(auto.waiting, None);
    assert!(auto.nodes.is_empty(), "{auto:?}");
    // 할 일이 없으면 쓰지 않는다.
    rig.tick(NOW + 50).await;
    assert!(rig.env.cluster.revision() >= before);
    let after = rig.env.cluster.revision();
    rig.tick(NOW + 55).await;
    assert_eq!(rig.env.cluster.revision(), after);
    // 감사 로그에 시스템 항목
    rig.env.audit_written().await;
    let (status, audit) = admin.get("/audit?action=sdn.auto").await;
    assert_eq!(status, StatusCode::OK, "{audit}");
    let text = audit.to_string();
    assert!(text.contains("sdn auto: sdn init node1"), "{text}");
    assert!(text.contains("sdn auto: sdn chassis install"), "{text}");
    assert!(text.contains("sdn auto: sdn central add"), "{text}");
}

/// 노드 둘이면 중앙 하나로 둔다(짝수로 가지 않음) — 까닭을 보인다.
#[tokio::test]
async fn two_nodes_keep_one_central() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    let n2 = rig.add_node("n2", 2).await;
    rig.report(me, true).await;
    rig.report(n2, false).await;
    rig.create_sdn(SdnAuto::default(), ready_status(&[(me, "127.0.0.1")]))
        .await;
    rig.tick(NOW).await;
    assert!(rig.tasks().is_empty());
    assert_eq!(
        rig.sdn().status.auto.unwrap().waiting.as_deref(),
        Some("1 central: 1 more ready chassis needed for 3")
    );
}

/// 하나뿐인 중앙이 꺼지면 남은 노드에 새로 세우는 Task를 만든다(계획 186). 그새 돌아왔으면 만들지 않는다.
#[tokio::test]
async fn a_dead_sole_central_is_rebuilt_on_the_other_node() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    let n2 = rig.add_node("n2", 2).await;
    rig.report(me, false).await;
    rig.report(n2, true).await;
    rig.create_sdn(SdnAuto::default(), ready_status(&[(n2, "10.0.0.2")]))
        .await;
    rig.node_status(n2, |s| s.online = false).await;
    rig.tick(NOW).await;
    assert!(rig.tasks().is_empty());
    rig.tick(NOW + 1801).await;
    let t = rig.tasks().remove(0);
    assert_eq!(
        (t.spec.op.clone(), t.spec.node),
        (TaskOp::SdnCentralRebuild, me)
    );
    assert_eq!(rig.sdn().status.pending.unwrap().task, t.id);
    assert_eq!(
        rig.sdn().status.auto.unwrap().last_action.as_deref(),
        Some("rebuilding the OVN central on node1 (attempt 1)")
    );
    rig.finish(&t, None).await;
    rig.node_status(n2, |s| s.online = true).await;
    rig.tick(NOW + 1900).await;
    assert!(rig.tasks().is_empty());
}

/// 실패는 물러서고(일시) 멈춘다(영구). 멈춘 노드는 모양이 바뀌면 다시, 손 `POST /sdn/chassis`는 기록을 지우고 곧바로
/// Task. 새 관리자(리더 바뀜)도 `next_at`을 이어 간다.
#[tokio::test]
async fn failures_back_off_block_and_retry_by_hand() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    rig.report(me, true).await;
    let n2 = rig.add_node("n2", 2).await;
    rig.create_sdn(
        SdnAuto {
            centrals: 1,
            ..SdnAuto::default()
        },
        ready_status(&[(me, "127.0.0.1")]),
    )
    .await;
    rig.tick(NOW).await;
    let t = rig.tasks().remove(0);
    assert_eq!(
        (t.spec.op.clone(), t.spec.node),
        (TaskOp::SdnChassisInstall, n2)
    );
    rig.finish(&t, Some(code::PACKAGE_INSTALL_FAILED)).await;
    rig.tick(NOW + 10).await;
    let r = rig.record(n2).unwrap();
    assert_eq!(
        (r.attempts, r.next_at, r.blocked, r.last_code.as_deref()),
        (
            1,
            Some(NOW + 10 + 120),
            false,
            Some(code::PACKAGE_INSTALL_FAILED)
        )
    );
    assert!(rig.tasks().is_empty());
    // GET /sdn의 auto 노드 표
    let admin = rig.env.admin().await;
    let (_, view) = admin.get("/sdn").await;
    assert_eq!(view["auto"]["nodes"][0]["name"], "n2", "{view}");
    assert_eq!(view["auto"]["nodes"][0]["state"]["attempts"], 1, "{view}");
    // 새 관리자(새 리더)도 2분 전에는 다시 하지 않는다.
    rig.ticker = SdnAutoTicker::new(rig.env.state.clone());
    rig.tick(NOW + 60).await;
    assert!(rig.tasks().is_empty());
    rig.tick(NOW + 131).await;
    let t = rig.tasks().remove(0);
    assert_eq!(t.spec.node, n2);
    assert_eq!(
        rig.sdn().status.auto.unwrap().last_action.as_deref(),
        Some("installing chassis on n2 (attempt 2)")
    );
    // 둘째 실패부터 경보(조건 sdn_auto_failed가 붙잡음)
    rig.finish(&t, Some(code::PACKAGE_INSTALL_FAILED)).await;
    rig.tick(NOW + 140).await;
    let r = rig.record(n2).unwrap();
    assert_eq!((r.attempts, r.next_at), (2, Some(NOW + 140 + 600)));
    let (_, nodes) = rig.env.cluster.list::<NodeSpec>().unwrap();
    let sdn = rig.sdn();
    let rule = orbivisor_types::alert::default_safety_rules()
        .into_iter()
        .find(|(n, _)| *n == "default-sdn-auto-failed")
        .unwrap()
        .1;
    let held = orbivisor_types::alert::sdn::evaluate(
        &rule,
        &orbivisor_types::alert::sdn::SdnInputs {
            sdn: Some(&sdn),
            nodes: &nodes,
            networks: &[],
            routers: &[],
            load_balancers: &[],
            lb_certificates: &[],
            lb_proxies: None,
            vms: &[],
            observed: None,
            previous: None,
            now_ms: ((NOW + 140) * 1000) as i64,
        },
    );
    assert!(
        held.iter()
            .any(|f| f.subject.name == "n2" && f.holds == Some(true)),
        "{held:?}"
    );

    // 영구 오류는 멈춘다.
    rig.tick(NOW + 800).await;
    let t = rig.tasks().remove(0);
    rig.finish(&t, Some(code::SDN_FOREIGN_OVN)).await;
    rig.tick(NOW + 810).await;
    let r = rig.record(n2).unwrap();
    assert!(r.blocked && r.next_at.is_none(), "{r:?}");
    rig.tick(NOW + 100_000).await;
    assert!(rig.tasks().is_empty());
    assert!(
        rig.sdn()
            .status
            .auto
            .unwrap()
            .waiting
            .is_none_or(|w| !w.contains("n2"))
    );
    // 노드가 바뀌면(새 판) 다시 한다.
    rig.node_status(n2, |s| s.version = Some("0.92.1".into()))
        .await;
    rig.tick(NOW + 100_010).await;
    let t = rig.tasks().remove(0);
    assert_eq!(t.spec.node, n2);
    rig.finish(&t, Some(code::SDN_UNSUPPORTED_HOST)).await;
    rig.tick(NOW + 100_020).await;
    assert!(rig.record(n2).unwrap().blocked);

    // 손으로 다시: 기록을 지우고 곧바로 Task
    let (status, body) = admin.post("/sdn/chassis", json!({ "nodes": ["n2"] })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(rig.record(n2), None);
    assert_eq!(rig.tasks().len(), 1);
}

/// 손으로 뺀 중앙은 `no_central`에 들어가 다시 넣지 않는다(경고 줄). 꺼진 중앙을 지우려 하면 409에 자동 관리 안내
#[tokio::test]
async fn manual_central_removal_is_respected() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    let n2 = rig.add_node("n2", 2).await;
    let n3 = rig.add_node("n3", 3).await;
    for (n, c) in [(me, true), (n2, true), (n3, true)] {
        rig.report(n, c).await;
    }
    rig.create_sdn(
        SdnAuto::default(),
        ready_status(&[(me, "127.0.0.1"), (n2, "10.0.0.2"), (n3, "10.0.0.3")]),
    )
    .await;
    rig.tick(NOW).await;
    assert!(rig.tasks().is_empty());
    let admin = rig.env.admin().await;
    let (status, headers, body) = admin
        .send_headers(reqwest::Method::DELETE, "/sdn/centrals/n3", json!(null))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let warning = headers
        .get("orbivisor-warning")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(warning.contains("2 central nodes"), "{warning}");
    assert!(
        warning.contains("will not make node \"n3\" a central again"),
        "{warning}"
    );
    assert!(rig.sdn().spec.auto.unwrap().no_central.contains(&n3));
    // Task가 끝나 중앙에서 빠졌다(n3은 chassis로 남음).
    let t = rig.tasks().remove(0);
    rig.finish(&t, None).await;
    rig.sdn_status(|s| s.centrals.retain(|c| c.node != n3))
        .await;
    rig.report(n3, false).await;
    rig.tick(NOW + 10).await;
    assert!(rig.tasks().is_empty());
    assert_eq!(
        rig.sdn().status.auto.unwrap().waiting.as_deref(),
        Some("2 centrals: 1 more ready chassis needed for 3")
    );

    // 꺼진 중앙 노드 지우기는 409에 자동 관리 안내
    rig.node_status(n2, |s| s.online = false).await;
    let (status, body) = admin.delete("/nodes/n2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "sdn_central_on_node");
    assert!(
        body["message"].as_str().unwrap().contains(
            "automatic SDN management replaces a central that has been offline for 30 minutes"
        ),
        "{body}"
    );
}

/// 꺼진 중앙: 30분 전에는 아무것도, 지나면 후보를 더하고 다음 틱에 내쫓는다. 후보가 없으면 까닭, 정족수가 없으면 쉼
#[tokio::test]
async fn offline_central_is_replaced() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    let n2 = rig.add_node("n2", 2).await;
    let n3 = rig.add_node("n3", 3).await;
    for n in [me, n2, n3] {
        rig.report(n, true).await;
    }
    rig.create_sdn(
        SdnAuto::default(),
        ready_status(&[(me, "127.0.0.1"), (n2, "10.0.0.2"), (n3, "10.0.0.3")]),
    )
    .await;
    rig.node_status(n3, |s| s.online = false).await;
    rig.tick(NOW).await;
    rig.tick(NOW + 1799).await;
    assert!(rig.tasks().is_empty());
    assert_eq!(rig.sdn().status.auto.unwrap().waiting, None);
    rig.tick(NOW + 1801).await;
    assert!(rig.tasks().is_empty());
    assert_eq!(
        rig.sdn().status.auto.unwrap().waiting.as_deref(),
        Some("central n3 offline for 30m; no node can replace it")
    );
    // 후보가 들어온다.
    let n4 = rig.add_node("n4", 4).await;
    rig.report(n4, false).await;
    rig.tick(NOW + 1802).await;
    let t = rig.tasks().remove(0);
    assert_eq!(
        (t.spec.op.clone(), t.spec.node),
        (TaskOp::SdnCentralAdd, n4)
    );
    rig.finish(&t, None).await;
    rig.becomes_central(n4, "10.0.0.4").await;
    rig.tick(NOW + 1810).await;
    let t = rig.tasks().remove(0);
    assert_eq!(
        t.spec.op,
        TaskOp::SdnCentralKick {
            node: n3,
            address: "10.0.0.3".parse().unwrap()
        }
    );
    assert_ne!(t.spec.node, n3);
    assert_eq!(
        rig.sdn().status.auto.unwrap().last_action.as_deref(),
        Some("removing central n3")
    );

    // 정족수가 없으면 중앙 일을 쉰다.
    rig.finish(&t, None).await;
    rig.sdn_status(|s| s.centrals.retain(|c| c.node != n3))
        .await;
    rig.node_status(n2, |s| s.online = false).await;
    rig.node_status(n4, |s| s.online = false).await;
    rig.tick(NOW + 10_000).await;
    rig.tick(NOW + 20_000).await;
    assert!(rig.tasks().is_empty());
    assert_eq!(
        rig.sdn().status.auto.unwrap().waiting.as_deref(),
        Some("no quorum: 1 of 3 OVN centrals are in the NB and SB clusters")
    );
}

/// 목록 밖에서 OVN DB를 가진 온라인 노드(반쯤 합류한 멤버)는 치운다.
#[tokio::test]
async fn online_strays_are_removed() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    let n2 = rig.add_node("n2", 2).await;
    rig.report(me, true).await;
    rig.report(n2, true).await;
    rig.create_sdn(
        SdnAuto {
            centrals: 1,
            ..SdnAuto::default()
        },
        ready_status(&[(me, "127.0.0.1")]),
    )
    .await;
    rig.tick(NOW).await;
    let t = rig.tasks().remove(0);
    assert_eq!(
        (t.spec.op.clone(), t.spec.node),
        (TaskOp::SdnCentralRemove, n2)
    );
}

/// 노드 지우기가 자동 관리의 목록·기록에서 그 노드를 뺀다.
#[tokio::test]
async fn deleting_a_node_cleans_the_lists() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    rig.report(me, true).await;
    let n5 = rig.add_node("n5", 5).await;
    let auto = SdnAuto {
        no_chassis: BTreeSet::from([n5]),
        no_central: BTreeSet::from([n5]),
        ..SdnAuto::default()
    };
    let mut status = ready_status(&[(me, "127.0.0.1")]);
    status.auto = Some(orbivisor_types::sdn::SdnAutoState {
        nodes: [(
            n5,
            AutoNodeState {
                role: AutoRole::Chassis,
                task: None,
                attempts: 3,
                last_error: Some("x".into()),
                last_code: None,
                next_at: Some(NOW + 3600),
                blocked: false,
                blocked_on: None,
            },
        )]
        .into(),
        ..Default::default()
    });
    rig.create_sdn(auto, status).await;
    rig.node_status(n5, |s| s.online = false).await;
    let admin = rig.env.admin().await;
    let (status, body) = admin.delete("/nodes/n5").await;
    assert!(status.is_success(), "{status} {body}");
    let sdn = rig.sdn();
    let auto = sdn.spec.auto.unwrap();
    assert!(auto.no_chassis.is_empty() && auto.no_central.is_empty());
    assert_eq!(rig.record(n5), None);
    rig.tick(NOW).await;
}

/// 자동 관리가 없는 SDN·SDN 없는 클러스터에서는 아무것도 하지 않고(쓰기 0), 섞인 판이면 쉰다.
#[tokio::test]
async fn nothing_without_auto_and_waits_for_upgrades() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    let before = rig.env.cluster.revision();
    assert!(!rig.tick(NOW).await);
    assert_eq!(rig.env.cluster.revision(), before);
    rig.report(me, true).await;
    let mut sdn: Sdn = Resource::new(SDN_NAME, SdnSpec::default());
    sdn.status = ready_status(&[(me, "127.0.0.1")]);
    rig.env.cluster.create(&sdn).await.unwrap();
    rig.add_node("n2", 2).await;
    let before = rig.env.cluster.revision();
    assert!(!rig.tick(NOW).await);
    assert_eq!(rig.env.cluster.revision(), before);
    assert!(rig.tasks().is_empty());
    let raw = rig
        .env
        .cluster
        .get_raw(orbivisor_types::resource::Kind::Sdn, sdn.id)
        .unwrap()
        .unwrap();
    assert!(!raw.spec.to_string().contains("auto"), "{}", raw.spec);
    assert!(!raw.status.to_string().contains("auto"), "{}", raw.status);

    // 섞인 판: 옛 노드가 있으면 쉰다.
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    rig.report(me, true).await;
    rig.create_sdn(SdnAuto::default(), ready_status(&[(me, "127.0.0.1")]))
        .await;
    let old = rig.add_node("old", 7).await;
    rig.node_status(old, |s| s.features.retain(|f| f != SDN_BUILTIN))
        .await;
    rig.tick(NOW).await;
    assert!(rig.tasks().is_empty());
    assert_eq!(
        rig.sdn().status.auto.unwrap().waiting.as_deref(),
        Some("waiting for every node to be upgraded (feature sdn-builtin)")
    );
}

/// 계획 92-3: `PUT /sdn/auto` — 미리 보기(쓰지 않음)·검사 400·만들기(잠금 켬·첫 노드·뺄 노드)·통째로 바꾸기·같은 값은 쓰지
/// 않음·SDN이 있으면 `node` 400·operator 403·viewer 보기·섞인 판 409, `DELETE /sdn/auto`
#[tokio::test]
async fn enable_api_previews_creates_and_changes() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    let n2 = rig.add_node("n2", 2).await;
    let admin = rig.env.admin().await;
    let (_, view) = admin.get("/sdn").await;
    assert!(view["phase"].is_null(), "{view}");
    rig.settle_tokens().await;

    // 미리 보기: 이 노드(투표 멤버)에 첫 중앙, n2에 chassis — 아무것도 쓰지 않는다.
    let before = rig.env.cluster.revision();
    let (status, preview) = admin.put("/sdn/auto?dry_run=true", json!({}), None).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["init_node"], json!(me), "{preview}");
    assert_eq!(preview["chassis_to_install"], json!([n2]), "{preview}");
    assert_eq!(preview["centrals_to_add"], json!([]), "{preview}");
    assert_eq!(rig.env.cluster.revision(), before);
    let (_, view) = admin.get("/sdn").await;
    assert!(view["phase"].is_null(), "{view}");

    // 검사
    for (body, code) in [
        (json!({ "centrals": 2 }), "invalid_sdn_auto"),
        (json!({ "replace_after_secs": 10 }), "invalid_sdn_auto"),
        (json!({ "no_chassis": ["nope"] }), "invalid_request"),
        (json!({ "address": "10.0.0.2" }), "invalid_request"),
        (json!({ "node": "nope" }), "invalid_request"),
    ] {
        let (status, e) = admin.put("/sdn/auto", body.clone(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {e}");
        assert_eq!(e["code"], code, "{body} {e}");
    }
    assert_eq!(rig.env.cluster.revision(), before);

    // operator는 켜지 못한다.
    let operator = rig.env.user("op", "operator").await;
    let (status, _) = operator.put("/sdn/auto", json!({}), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 만들기: 첫 노드 n2, n2는 자동 chassis에서 뺀다(이름으로 줘도 id로 적힘).
    let (status, view) = admin
        .put(
            "/sdn/auto",
            json!({ "node": "n2", "address": "10.0.0.2", "no_chassis": ["n2"] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["phase"], "bootstrapping", "{view}");
    assert_eq!(view["auto"]["spec"]["centrals"], 3, "{view}");
    assert_eq!(view["auto"]["spec"]["no_chassis"], json!([n2]), "{view}");
    let sdn = rig.sdn();
    assert!(sdn.spec.lockdown);
    assert_eq!(sdn.status.init_node, Some(n2));
    assert_eq!(sdn.status.init_address, Some("10.0.0.2".parse().unwrap()));
    assert!(sdn.status.auto.is_none());
    assert!(rig.tasks().is_empty(), "the keeper makes the tasks");

    // SDN이 있으면 첫 노드·주소는 400, 값은 통째로 바꾼다(빠진 칸은 기본값).
    let (status, e) = admin.put("/sdn/auto", json!({ "node": "n2" }), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{e}");
    let (status, view) = admin.put("/sdn/auto", json!({ "centrals": 5 }), None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        rig.sdn().spec.auto,
        Some(SdnAuto {
            centrals: 5,
            ..SdnAuto::default()
        })
    );
    // 같은 값은 쓰지 않는다.
    rig.settle_tokens().await;
    let before = rig.env.cluster.revision();
    let (status, _) = admin.put("/sdn/auto", json!({ "centrals": 5 }), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rig.env.cluster.revision(), before);

    // viewer는 본다.
    let viewer = rig.env.user("viewer", "viewer").await;
    let (status, view) = viewer.get("/sdn").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["auto"]["spec"]["centrals"], 5, "{view}");
    let (status, _) = viewer.delete("/sdn/auto").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 섞인 판: 409 `cluster_upgrading`(미리 보기도)
    rig.node_status(n2, |s| s.features.retain(|f| f != SDN_BUILTIN))
        .await;
    for path in ["/sdn/auto", "/sdn/auto?dry_run=true"] {
        let (status, e) = admin.put(path, json!({}), None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{e}");
        assert_eq!(e["code"], "cluster_upgrading", "{e}");
    }

    // 자동 관리 끄기: SDN은 그대로, 다시 해도 같음
    for _ in 0..2 {
        let (status, view) = admin.delete("/sdn/auto").await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert!(view["auto"].is_null(), "{view}");
        assert_eq!(view["phase"], "bootstrapping", "{view}");
    }
    assert_eq!(rig.sdn().spec.auto, None);
    assert!(rig.sdn().spec.lockdown);
    assert!(!rig.tick(NOW).await);
}

/// 계획 92-3: `DELETE /sdn`은 준비 전에만 — 도는 첫 세우기가 있으면 409 `sdn_busy`, 끝나면 지움(204), 없으면 404, 준비된
/// SDN은 409 `sdn_exists`
#[tokio::test]
async fn disable_only_before_ready() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    let admin = rig.env.admin().await;
    let (status, _) = admin.delete("/sdn").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, view) = admin.put("/sdn/auto", json!({}), None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert!(rig.tick(NOW).await);
    let tasks = rig.tasks();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].spec.node, me);
    let (status, e) = admin.delete("/sdn").await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
    assert_eq!(e["code"], "sdn_busy", "{e}");
    rig.finish(&tasks[0], Some(code::PACKAGE_INSTALL_FAILED))
        .await;
    let (status, body) = admin.delete("/sdn").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(
        rig.env
            .cluster
            .get_by_name::<SdnSpec>(SDN_NAME)
            .unwrap()
            .is_none()
    );
    let (_, view) = admin.get("/sdn").await;
    assert!(view["phase"].is_null(), "{view}");
    assert!(!rig.tick(NOW + 600).await);

    // 준비된 SDN은 끌 수 없다(자동 관리만 끔).
    rig.report(me, true).await;
    rig.create_sdn(SdnAuto::default(), ready_status(&[(me, "127.0.0.1")]))
        .await;
    let (status, e) = admin.delete("/sdn").await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
    assert_eq!(e["code"], "sdn_exists", "{e}");
    assert!(
        e["message"].as_str().unwrap().contains("sdn auto off"),
        "{e}"
    );
}

/// 계획 92-3: SDN을 켠 `cluster init`의 SDN(`install_new_cluster_sdn`) — 잠금·자동 관리(기본값)·표지·첫 노드, 관리자가 그
/// 노드에 첫 중앙을 세운다.
#[tokio::test]
async fn new_cluster_sdn_is_set_up_by_the_keeper() {
    let mut rig = Rig::start().await;
    let me = rig.env.node;
    rig.add_node("n2", 2).await;
    orbivisor_api::install_new_cluster_sdn(&rig.env.cluster, me)
        .await
        .unwrap();
    let sdn = rig.sdn();
    assert!(sdn.spec.lockdown);
    assert_eq!(sdn.spec.auto, Some(SdnAuto::default()));
    assert_eq!(sdn.status.phase, SdnPhase::Bootstrapping);
    assert_eq!(sdn.status.init_node, Some(me));
    assert!(sdn.status.auto.as_ref().unwrap().created_with_cluster);
    let admin = rig.env.admin().await;
    let (_, view) = admin.get("/sdn").await;
    assert_eq!(view["auto"]["created_with_cluster"], true, "{view}");
    assert!(rig.tick(NOW).await);
    let tasks = rig.tasks();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].spec.node, me);
    assert!(matches!(
        tasks[0].spec.op,
        TaskOp::SdnInit { address: None }
    ));
}
