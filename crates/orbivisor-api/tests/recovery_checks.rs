//! 복구 시험(계획 108 설계 §3)과 복구 지점 찾기(§2) API·실행기. DR 엔진 시험(`dr.rs`)처럼 파일 없는 스토리지(FakeStorage —
//! CI check에는 qemu-img가 없다)·가짜 OVN·가짜 게스트 에이전트로 복원·켜기를 흉내 낸다.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::Env;
use orbivisor_api::AppState;
use orbivisor_types::backup::{
    Backup, BackupManifest, BackupPhase, BackupSpec, BackupStatus, MANIFEST_FILE, MANIFEST_VERSION,
    backup_dir,
};
use orbivisor_types::backup_suspicion::Suspicion;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{NodeSpec, RECOVERY_CHECK, RECOVERY_PROOF};
use orbivisor_types::recovery_check::{
    AttemptPhase, BootState, CheckState, RECOVERY_CHECK_LABEL, RecoveryCheck, RecoveryCheckSpec,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// 게스트 에이전트: `answer`가 켜져 있으면 모든 VM이 OS와 `10.20.0.9`를 알린다.
#[derive(Default)]
struct Agent {
    answer: AtomicBool,
    /// 앱 검사가 있고 통과한다(계획 202).
    healthy: AtomicBool,
}

#[async_trait::async_trait]
impl orbivisor_peer::GuestAgentSource for Agent {
    async fn info(&self, _vm: Uuid, _refresh: bool) -> orbivisor_types::guest::GuestInfoResponse {
        let healthy = self.healthy.load(Ordering::SeqCst);
        serde_json::from_value(if self.answer.load(Ordering::SeqCst) {
            json!({ "state": "answered", "info": { "collected_at": 1,
                "health": { "checked": healthy, "failed": [] },
                "os": { "name": "Rocky Linux", "version": "10" },
                "interfaces": [ { "name": "eth0", "addresses": [ { "ip": "10.20.0.9", "prefix": 24 } ] } ] } })
        } else {
            json!({ "state": "no_agent" })
        })
        .unwrap()
    }

    async fn set_password(
        &self,
        _vm: Uuid,
        _user: &str,
        _password: &str,
    ) -> Result<(), orbivisor_peer::GuestAgentError> {
        Ok(())
    }
}

/// 가짜 OVN 실행기(태그만 쓴다)
fn ovn_host(dir: &std::path::Path) -> Arc<orbivisor_driver::ovn::OvnHost> {
    use orbivisor_driver::ovn::{FakeRunner, OvnHost, OvnOptions, OvnPaths};
    let paths = OvnPaths {
        etc: dir.join("etc"),
        var_lib: dir.join("var"),
        run: dir.join("run"),
        log: dir.join("log"),
        systemd: dir.join("systemd"),
        pki: dir.join("pki"),
        schemas: dir.join("schemas"),
        distro_nb_db: dir.join("nb.db"),
        ovs_system_id: dir.join("system-id.conf"),
        ovs_sysconfig: dir.join("sysconfig-openvswitch"),
    };
    Arc::new(OvnHost::new(
        Arc::new(FakeRunner::new()),
        paths,
        OvnOptions::default(),
        "abcdef012345".into(),
    ))
}

/// 이 노드에서 준비된 dir 풀
async fn ready_pool(env: &Env, name: &str, backups: bool) {
    let path = env.dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    let pool = Resource::new(
        name,
        StoragePoolSpec {
            backend: PoolBackend::Dir { path },
            nodes: vec![],
            shared: false,
            backups,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready(name).await;
}

/// 파일 없는 스토리지·가짜 OVN으로 VM을 켜는 노드, 세운 SDN, 시험 풀 `chk`·백업 풀 `bk`, SDN 네트워크 `lan`(10.20.0.0/24,
/// MTU 1400)·격리 SDN 네트워크 `iso`, 브리지 네트워크 `phys`, 게스트 에이전트 `agent`
async fn check_env(agent: Arc<Agent>) -> Env {
    check_env_with(agent, |_| {}).await
}

async fn check_env_with(agent: Arc<Agent>, tweak: impl FnOnce(&mut AppState)) -> Env {
    use orbivisor_types::node::NodeHotplug;
    use orbivisor_types::sdn::{ChassisState, NodeSdn};
    let mut env = Box::pin(Env::start_with_state(move |s| {
        s.guest = Some(agent);
        tweak(s);
    }))
    .await;
    env.stop_runner().await;
    let host = ovn_host(&env.dir.path().join("ovn"));
    Box::pin(
        env.start_runner_config(Arc::new(common::FakeStorage::default()), move |c| {
            c.sdn = Some(host)
        }),
    )
    .await;
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.hotplug = Some(NodeHotplug::default());
    me.status.sdn = Some(NodeSdn {
        chassis: ChassisState::Ready,
        ..NodeSdn::default()
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let mut sdn: orbivisor_types::sdn::Sdn = Resource::new(
        orbivisor_types::sdn::SDN_NAME,
        orbivisor_types::sdn::SdnSpec::default(),
    );
    sdn.status.phase = orbivisor_types::sdn::SdnPhase::Ready;
    sdn.status.centrals = vec![orbivisor_types::sdn::SdnCentral {
        node: env.node,
        address: "10.1.0.5".parse().unwrap(),
    }];
    env.cluster.create(&sdn).await.unwrap();
    ready_pool(&env, "chk", false).await;
    ready_pool(&env, "bk", true).await;
    for (name, spec) in [
        (
            "lan",
            json!({ "sdn": {}, "mtu": 1400, "subnets": [ { "cidr": "10.20.0.0/24", "gateway": "10.20.0.1" } ] }),
        ),
        ("iso", json!({ "sdn": {} })),
        ("phys", json!({ "bridge": "vmbr9" })),
    ] {
        let net: orbivisor_types::network::Network =
            Resource::new(name, serde_json::from_value(spec).unwrap());
        env.cluster.create(&net).await.unwrap();
    }
    env
}

fn vm_spec(networks: &[&str], agent: bool) -> VmSpec {
    let nics: Vec<_> = networks
        .iter()
        .map(|n| json!({ "network": n, "model": "virtio" }))
        .collect();
    let mut v =
        json!({ "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt", "nics": nics });
    if agent {
        v["guest_agent"] = json!({});
    }
    serde_json::from_value(v).unwrap()
}

/// 백업 풀 `bk`의 `ready` 백업(디스크 없는 매니페스트). `manifest`가 거짓이면 매니페스트 파일이 없어 복원이 실패한다.
async fn backup(env: &Env, name: &str, vm: Uuid, vm_name: &str, age: u64, manifest: bool) -> Uuid {
    let spec = vm_spec(&["lan"], true);
    let mut b: Backup = Resource::new(
        name,
        BackupSpec {
            vm,
            vm_name: vm_name.into(),
            pool: "bk".into(),
            store: None,
            source: None,
            vm_spec: spec.clone(),
            job: None,
            origin: None,
            incremental: false,
            max_chain: None,
        },
    );
    b.status = BackupStatus {
        phase: BackupPhase::Ready,
        created_at: Some(now() - age),
        node: Some(env.node),
        ..Default::default()
    };
    env.cluster.create(&b).await.unwrap();
    if manifest {
        let dir = backup_dir(&env.dir.path().join("bk"), b.id);
        std::fs::create_dir_all(&dir).unwrap();
        let m = BackupManifest {
            version: MANIFEST_VERSION,
            backup: b.id,
            parent: None,
            vm,
            vm_name: vm_name.into(),
            vm_spec: spec,
            disks: vec![],
            uefi_vars: false,
            created_at: now() - age,
            tpm_state: false,
        };
        std::fs::write(dir.join(MANIFEST_FILE), serde_json::to_vec(&m).unwrap()).unwrap();
    }
    b.id
}

fn scheduler(env: &Env) -> orbivisor_api::RecoveryCheckScheduler {
    orbivisor_api::RecoveryCheckScheduler::spawn(
        env.state.clone(),
        orbivisor_api::RecoveryCheckSchedulerConfig {
            tick: Duration::from_millis(50),
        },
    )
}

async fn until(why: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "{why}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn check_of(env: &Env, id: &Value) -> RecoveryCheck {
    let id: Uuid = id.as_str().unwrap().parse().unwrap();
    env.cluster.get::<RecoveryCheckSpec>(id).unwrap().unwrap()
}

async fn ends_in(env: &Env, id: &Value, state: CheckState) -> RecoveryCheck {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while check_of(env, id).status.state != state {
        assert!(
            std::time::Instant::now() < deadline,
            "the check did not reach {state:?}: {:#?}",
            check_of(env, id).status
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    check_of(env, id)
}

async fn waiting(env: &Env, id: &Value) -> RecoveryCheck {
    until("the attempt never waited for the VM", || {
        check_of(env, id)
            .status
            .attempts
            .last()
            .is_some_and(|a| a.phase == AttemptPhase::Waiting)
    })
    .await;
    check_of(env, id)
}

fn vm_named(env: &Env, name: &str) -> Option<Vm> {
    env.cluster.get_by_name::<VmSpec>(name).unwrap()
}

fn network(env: &Env, name: &str) -> Option<orbivisor_types::network::Network> {
    env.cluster.get_by_name::<NetworkSpec>(name).unwrap()
}

fn boot_of(env: &Env, backup: Uuid) -> Option<orbivisor_types::recovery_check::BootCheck> {
    env.cluster
        .get::<BackupSpec>(backup)
        .unwrap()
        .unwrap()
        .status
        .boot_check
}

/// 시험을 끝난 것으로 적는다(도는 시험 수 한도를 비울 때)
async fn finish(env: &Env, id: &Value) {
    let c = check_of(env, id);
    let mut s = c.status.clone();
    s.state = CheckState::Cancelled;
    env.cluster
        .update_status::<RecoveryCheckSpec>(c.id, &s)
        .await
        .unwrap();
}

async fn set_feature(env: &Env, feature: &str, on: bool) {
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != feature);
    if on {
        status.features.push(feature.into());
    }
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
}

/// 만들기 검사(설계 §3.4): 400 표·409·권한. 스케줄러는 띄우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn creating_a_check_validates_the_request() {
    let env = check_env(Arc::default()).await;
    let admin = env.admin().await;
    let web = Uuid::now_v7();
    let ids = web_backups(&env, web).await;
    let names: Vec<String> = (1..=6).map(|i| format!("web-b{i}")).collect();
    backup(&env, "db-b1", Uuid::now_v7(), "db", 60, true).await;
    // 후보 0개·6개
    let got = admin
        .post("/recovery-checks", json!({ "pool": "chk" }))
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "recovery_check_invalid");
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backups": names, "pool": "chk" }),
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "recovery_check_invalid");
    // 다른 VM
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backups": ["web-b1", "db-b1"], "pool": "chk" }),
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "recovery_check_invalid");
    // ready가 아님
    let mut b = env.cluster.get::<BackupSpec>(ids[5]).unwrap().unwrap();
    b.status.phase = BackupPhase::Pending;
    env.cluster
        .update_status::<BackupSpec>(b.id, &b.status)
        .await
        .unwrap();
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b6", "pool": "chk" }),
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "recovery_check_invalid");
    // 게스트 에이전트 채널이 없는 VM에 agent·ip
    let mut plain: Backup = Resource::new(
        "plain-b1",
        BackupSpec {
            vm_spec: vm_spec(&["lan"], false),
            ..env.cluster.get::<BackupSpec>(ids[0]).unwrap().unwrap().spec
        },
    );
    plain.spec.vm = Uuid::now_v7();
    plain.spec.vm_name = "plain".into();
    plain.status.phase = BackupPhase::Ready;
    plain.status.created_at = Some(now());
    env.cluster.create(&plain).await.unwrap();
    for wait in ["agent", "ip"] {
        let got = admin
            .post(
                "/recovery-checks",
                json!({ "backup": "plain-b1", "pool": "chk", "wait": wait }),
            )
            .await;
        assert_error(&got, StatusCode::BAD_REQUEST, "recovery_check_invalid");
    }
    // 한도 밖 기다림
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b1", "pool": "chk", "timeout_secs": 30 }),
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "recovery_check_invalid");
    // 맵 대상이 밖과 닿음(브리지) → not_isolated, allow_routed면 된다
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b1", "pool": "chk", "networks": { "lan": "phys" } }),
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "recovery_check_not_isolated");
    assert_eq!(got.1["details"]["networks"], json!(["phys"]), "{}", got.1);
    let (status, first) = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b1", "pool": "chk", "networks": { "lan": "phys" }, "allow_routed_networks": true }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{first}");
    assert!(
        first["name"].as_str().unwrap().starts_with("web-"),
        "{first}"
    );
    assert_eq!(first["spec"]["wait"], "agent", "{first}");
    assert_eq!(first["spec"]["timeout_secs"], 900);
    assert_eq!(first["spec"]["settle_secs"], 60);
    assert_eq!(first["status"]["state"], "pending");
    // 에이전트 채널이 없으면 기본 기다림은 running
    let (status, plain_check) = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "plain-b1", "pool": "chk" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{plain_check}");
    assert_eq!(plain_check["spec"]["wait"], "running");
    // 도는 시험이 2개 → 409, 같은 백업의 시험이 돎 → 409
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b2", "pool": "chk" }),
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "recovery_check_busy");
    finish(&env, &plain_check["id"]).await;
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backups": ["web-b2", "web-b1"], "pool": "chk" }),
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "recovery_check_busy");
    // 읽기는 viewer도, 만들기·지우기는 operator 이상
    let viewer = env.user("vera", "viewer").await;
    let (status, list) = viewer.get("/recovery-checks").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert_eq!(list["items"][0]["id"], plain_check["id"], "새것부터");
    let got = viewer
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b2", "pool": "chk" }),
        )
        .await;
    assert_eq!(got.0, StatusCode::FORBIDDEN, "{}", got.1);
    let got = viewer
        .post(
            &format!(
                "/recovery-checks/{}/actions/cancel",
                first["name"].as_str().unwrap()
            ),
            Value::Null,
        )
        .await;
    assert_eq!(got.0, StatusCode::FORBIDDEN, "{}", got.1);
    let operator = env.user("otto", "operator").await;
    let (status, second) = operator
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b2", "pool": "chk" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{second}");
    // 끝나지 않은 시험은 지우지 못한다.
    let got = admin
        .delete(&format!(
            "/recovery-checks/{}",
            second["name"].as_str().unwrap()
        ))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "recovery_check_leftovers");
    finish(&env, &first["id"]).await;
    finish(&env, &second["id"]).await;
    // 기능을 모르는 노드가 있으면 409
    set_feature(&env, RECOVERY_CHECK, false).await;
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b3", "pool": "chk" }),
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    set_feature(&env, RECOVERY_CHECK, true).await;
    // 거품이 필요한데 SDN이 세워지지 않음 → network_required, 맵으로 모두 주면 된다
    let mut sdn = env
        .cluster
        .get_by_name::<orbivisor_types::sdn::SdnSpec>(orbivisor_types::sdn::SDN_NAME)
        .unwrap()
        .unwrap();
    sdn.status.phase = orbivisor_types::sdn::SdnPhase::Bootstrapping;
    env.cluster
        .update_status::<orbivisor_types::sdn::SdnSpec>(sdn.id, &sdn.status)
        .await
        .unwrap();
    let got = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b3", "pool": "chk" }),
        )
        .await;
    assert_error(
        &got,
        StatusCode::BAD_REQUEST,
        "recovery_check_network_required",
    );
    assert!(
        got.1["message"].as_str().unwrap().contains("lan"),
        "{}",
        got.1
    );
    let (status, mapped) = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b3", "pool": "chk", "networks": { "lan": "iso" } }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{mapped}");
    // 끝났고 남은 것이 없으면 지운다.
    let (status, body) = admin
        .delete(&format!(
            "/recovery-checks/{}",
            first["id"].as_str().unwrap()
        ))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// VM `web`의 백업 `web-b1`…`web-b6`(새것이 b1)
async fn web_backups(env: &Env, vm: Uuid) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for i in 1..=6u64 {
        ids.push(backup(env, &format!("web-b{i}"), vm, "web", i * 600, true).await);
    }
    ids
}

/// 흐름(설계 §3.2): 거품(라벨·`lan` 서브넷·MTU) → 복원 Task(네트워크 맵·라벨) → 켜기 → 에이전트가 답해 통과 → `boot_check`
/// ok → VM·디스크·거품을 치우고 `passed`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_boots_the_backup_in_a_bubble_records_it_and_cleans_up() {
    let agent = Arc::new(Agent::default());
    let env = check_env(agent.clone()).await;
    let admin = env.admin().await;
    let b1 = backup(&env, "web-b1", Uuid::now_v7(), "web", 60, true).await;
    let (status, check) = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b1", "pool": "chk", "settle_secs": 0 }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{check}");
    let looper = scheduler(&env);
    let c = waiting(&env, &check["id"]).await;
    let id = c.id.to_string();
    let bubble = c.status.bubbles["lan"].clone();
    assert!(bubble.starts_with("rc-"), "{bubble}");
    let net = network(&env, &bubble).expect("bubble");
    assert!(net.spec.is_sdn());
    assert_eq!(net.labels[RECOVERY_CHECK_LABEL], id);
    assert_eq!(net.spec.subnets[0].cidr.to_string(), "10.20.0.0/24");
    assert_eq!(net.spec.mtu, Some(1400));
    let vm = vm_named(&env, "web-chk").expect("test VM");
    assert_eq!(vm.labels[RECOVERY_CHECK_LABEL], id);
    assert_eq!(vm.spec.nics[0].network, bubble);
    let restores: Vec<_> = env
        .cluster
        .list::<TaskSpec>()
        .unwrap()
        .1
        .into_iter()
        .filter_map(|t| match t.spec.op {
            TaskOp::BackupRestore { name, remap, .. } if name == "web-chk" => remap,
            _ => None,
        })
        .collect();
    assert_eq!(restores.len(), 1);
    assert_eq!(restores[0].networks["lan"], bubble);
    assert_eq!(restores[0].labels[RECOVERY_CHECK_LABEL], id);
    assert!(boot_of(&env, b1).is_none());
    agent.answer.store(true, Ordering::SeqCst);

    let done = ends_in(&env, &check["id"], CheckState::Passed).await;
    assert_eq!(done.status.passed, Some(b1));
    let a = &done.status.attempts[0];
    assert_eq!(a.phase, AttemptPhase::Cleaned);
    assert_eq!(a.result, Some(BootState::Ok));
    assert_eq!(a.detail, "guest agent answered (Rocky Linux 10)");
    let boot = boot_of(&env, b1).expect("boot_check");
    assert_eq!(boot.state, BootState::Ok);
    assert_eq!(boot.check, done.id);
    assert_eq!(boot.os.as_deref(), Some("Rocky Linux 10"));
    assert!(vm_named(&env, "web-chk").is_none());
    assert!(network(&env, &bubble).is_none());
    // 끝났고 남은 것이 없다: 지운다.
    let (status, body) = admin
        .delete(&format!("/recovery-checks/{}", done.name))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    looper.shutdown().await;
}

/// 후보가 실패하면 다음 후보로(복원 실패는 부팅 결과를 쓰지 않는다), 켜진 뒤 멈춘 마지막 후보는 `boot_check` failed와 함께
/// 시험을 `failed`로 끝낸다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_candidates_move_on_and_the_last_failure_fails_the_check() {
    let agent = Arc::new(Agent::default());
    agent.answer.store(true, Ordering::SeqCst);
    let env = check_env(agent.clone()).await;
    let admin = env.admin().await;
    let vm = Uuid::now_v7();
    let broken = backup(&env, "web-b1", vm, "web", 60, false).await;
    let good = backup(&env, "web-b2", vm, "web", 600, true).await;
    let (status, check) = admin
        .post(
            "/recovery-checks",
            json!({ "backups": ["web-b1", "web-b2"], "pool": "chk", "settle_secs": 0 }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{check}");
    let looper = scheduler(&env);
    let done = ends_in(&env, &check["id"], CheckState::Passed).await;
    assert_eq!(done.status.passed, Some(good));
    let first = &done.status.attempts[0];
    assert_eq!(first.result, Some(BootState::Failed));
    assert!(
        first.detail.starts_with("restore failed"),
        "{}",
        first.detail
    );
    assert!(
        boot_of(&env, broken).is_none(),
        "환경 실패는 백업에 쓰지 않는다"
    );
    assert_eq!(boot_of(&env, good).unwrap().state, BootState::Ok);
    // 둘째 시도는 첫 시도의 거품을 함께 썼고, 끝에 지웠다.
    assert_eq!(done.status.bubbles.len(), 1);
    assert!(network(&env, &done.status.bubbles["lan"]).is_none());

    // 켜진 뒤 멈춤: 실행이 settle 전에 끊기면 곧 실패
    let (status, check) = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b2", "pool": "chk", "wait": "running", "settle_secs": 300 }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{check}");
    waiting(&env, &check["id"]).await;
    admin.act("web-chk", "stop?mode=force").await;
    let done = ends_in(&env, &check["id"], CheckState::Failed).await;
    let a = &done.status.attempts[0];
    assert!(a.detail.starts_with("VM stopped after"), "{}", a.detail);
    let boot = boot_of(&env, good).unwrap();
    assert_eq!(boot.state, BootState::Failed);
    assert_eq!(boot.check, done.id);
    assert!(vm_named(&env, "web-chk").is_none());
    looper.shutdown().await;
}

/// 격리 복원: `keep`이면 통과한 VM을 거품 안에 켜 둔다(`kept`). 남은 동안 지우기는 409, `promote`는 VM을 끄고 NIC를
/// 원본으로 되돌리고 라벨을 떼고 거품을 지운다(`promoted`, VM은 꺼진 채 남음).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_check_is_promoted_to_production() {
    let agent = Arc::new(Agent::default());
    agent.answer.store(true, Ordering::SeqCst);
    let env = check_env(agent.clone()).await;
    let admin = env.admin().await;
    backup(&env, "web-b1", Uuid::now_v7(), "web", 60, true).await;
    let (status, check) = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b1", "pool": "chk", "settle_secs": 0, "keep": true }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{check}");
    let key = format!("/recovery-checks/{}", check["name"].as_str().unwrap());
    // `kept`가 아니면 넘기기·뒷정리는 409
    let got = admin
        .post(&format!("{key}/actions/promote"), json!({}))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "recovery_check_not_kept");
    let looper = scheduler(&env);
    let kept = ends_in(&env, &check["id"], CheckState::Kept).await;
    let bubble = kept.status.bubbles["lan"].clone();
    let vm = vm_named(&env, "web-chk").expect("kept VM");
    assert_eq!(vm.status.phase, VmPhase::Running);
    assert!(network(&env, &bubble).is_some());
    assert_eq!(kept.status.finished_at, None);
    let got = admin.delete(&key).await;
    assert_error(&got, StatusCode::CONFLICT, "recovery_check_leftovers");
    // 맵의 원본이 이 시험의 네트워크가 아님 → 400, 대상이 없음 → 400
    let got = admin
        .post(
            &format!("{key}/actions/promote"),
            json!({ "networks": { "wan": "lan" } }),
        )
        .await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    let got = admin
        .post(
            &format!("{key}/actions/promote"),
            json!({ "networks": { "lan": "nowhere" } }),
        )
        .await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    let (status, body) = admin
        .post(&format!("{key}/actions/promote"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let done = ends_in(&env, &check["id"], CheckState::Promoted).await;
    assert!(done.status.finished_at.is_some());
    let vm = vm_named(&env, "web-chk").expect("promoted VM");
    assert_eq!(vm.spec.nics[0].network, "lan");
    assert!(!vm.labels.contains_key(RECOVERY_CHECK_LABEL));
    assert_eq!(
        vm.spec.power,
        orbivisor_types::vm::PowerState::Stopped,
        "넘긴 VM은 꺼진 채 남는다"
    );
    assert!(network(&env, &bubble).is_none());
    // 남은 것이 없다(VM은 이제 시험의 것이 아니다): 기록을 지운다.
    let (status, body) = admin.delete(&key).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(vm_named(&env, "web-chk").is_some());
    looper.shutdown().await;
}

/// 켜 둔 시험의 뒷정리(VM·거품을 지우고 `passed`)와 도는 시험의 취소(지금 시도를 치우고 `cancelled`)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleanup_and_cancel_remove_the_test_vm() {
    let agent = Arc::new(Agent::default());
    agent.answer.store(true, Ordering::SeqCst);
    let env = check_env(agent.clone()).await;
    let admin = env.admin().await;
    let vm = Uuid::now_v7();
    backup(&env, "web-b1", vm, "web", 60, true).await;
    backup(&env, "web-b2", vm, "web", 600, true).await;
    let (status, check) = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b1", "pool": "chk", "settle_secs": 0, "keep": true }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{check}");
    let looper = scheduler(&env);
    let kept = ends_in(&env, &check["id"], CheckState::Kept).await;
    let bubble = kept.status.bubbles["lan"].clone();
    let key = format!("/recovery-checks/{}", kept.name);
    let (status, body) = admin
        .post(&format!("{key}/actions/cleanup"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let done = ends_in(&env, &check["id"], CheckState::Passed).await;
    assert_eq!(done.status.attempts[0].phase, AttemptPhase::Cleaned);
    assert!(vm_named(&env, "web-chk").is_none());
    assert!(network(&env, &bubble).is_none());
    let got = admin
        .post(&format!("{key}/actions/cleanup"), json!({}))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "recovery_check_not_kept");

    // 취소: 에이전트가 답하지 않는 동안 기다리는 시도를 치운다.
    agent.answer.store(false, Ordering::SeqCst);
    let (status, check) = admin
        .post(
            "/recovery-checks",
            json!({ "backup": "web-b2", "pool": "chk" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{check}");
    waiting(&env, &check["id"]).await;
    let (status, body) = admin
        .post(
            &format!(
                "/recovery-checks/{}/actions/cancel",
                check["name"].as_str().unwrap()
            ),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"]["cancel_requested"], true, "{body}");
    let done = ends_in(&env, &check["id"], CheckState::Cancelled).await;
    assert_eq!(done.status.attempts[0].detail, "cancelled");
    assert_eq!(done.status.attempts[0].result, None);
    assert!(vm_named(&env, "web-chk").is_none());
    // 이미 끝난 시험의 취소는 그대로 돌려준다.
    let (status, body) = admin
        .post(
            &format!(
                "/recovery-checks/{}/actions/cancel",
                check["name"].as_str().unwrap()
            ),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"]["state"], "cancelled");
    looper.shutdown().await;
}

fn suspicion() -> Suspicion {
    Suspicion {
        at: 1,
        change: 0.6,
        ratio: 0.99,
        baseline_change: 0.03,
        baseline_ratio: 0.4,
        reason: "60% of the disk changed".into(),
        dismissed_by: None,
        dismissed_at: None,
    }
}

/// 복구 지점 찾기(설계 §2): 의심 백업과 그 뒤를 빼고 그 앞을 권함, `before`로 더 자름, 지운 VM은 백업의 이름으로, 모르는
/// VM은 404 `vm_not_found`, viewer도 읽는다.
#[tokio::test]
async fn recovery_points_recommend_the_newest_clean_backup_before_a_suspicion() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let vm = Uuid::now_v7();
    let t = now() - 10_000;
    for (name, age, suspicious) in [
        ("web-1", 4000, false),
        ("web-2", 3000, false),
        ("web-3", 2000, true),
        ("web-4", 1000, false),
    ] {
        let mut b: Backup = Resource::new(
            name,
            BackupSpec {
                vm,
                vm_name: "web".into(),
                pool: String::new(),
                store: Some("offsite".into()),
                source: None,
                vm_spec: vm_spec(&["lan"], false),
                job: None,
                origin: None,
                incremental: false,
                max_chain: None,
            },
        );
        b.status.phase = BackupPhase::Ready;
        b.status.created_at = Some(t + 10_000 - age);
        if suspicious {
            b.status.suspicion = Some(suspicion());
        }
        env.cluster.create(&b).await.unwrap();
    }
    let (status, points) = admin.get("/backups/recovery-points?vm=web").await;
    assert_eq!(status, StatusCode::OK, "{points}");
    let verdicts: Vec<(&str, &str)> = points["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p["verdict"].as_str().unwrap()))
        .collect();
    assert_eq!(
        verdicts,
        [
            ("web-4", "after-suspicion"),
            ("web-3", "suspicious"),
            ("web-2", "clean"),
            ("web-1", "clean"),
        ]
    );
    let id_of = |name: &str| {
        env.cluster
            .get_by_name::<BackupSpec>(name)
            .unwrap()
            .unwrap()
            .id
            .to_string()
    };
    assert_eq!(points["recommended"], id_of("web-2"));
    assert_eq!(points["cutoff"]["reason"]["kind"], "suspicion", "{points}");
    assert_eq!(points["points"][0]["target"], "store:offsite");
    // `before`가 더 이르면 그것으로 자른다.
    let before = t + 10_000 - 3000;
    let (status, points) = admin
        .get(&format!("/backups/recovery-points?vm=web&before={before}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{points}");
    assert_eq!(points["recommended"], id_of("web-1"));
    assert_eq!(points["cutoff"]["reason"]["kind"], "before", "{points}");
    // id로도
    let (status, by_id) = admin
        .get(&format!("/backups/recovery-points?vm={vm}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{by_id}");
    assert_eq!(by_id["recommended"], id_of("web-2"));
    let got = admin.get("/backups/recovery-points?vm=ghost").await;
    assert_error(&got, StatusCode::NOT_FOUND, "vm_not_found");
    let viewer = env.user("vera", "viewer").await;
    let (status, body) = viewer.get("/backups/recovery-points?vm=web").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

// ---- 복구 증명(계획 202) ----

fn proof_scheduler(env: &Env) -> orbivisor_api::RecoveryProofScheduler {
    orbivisor_api::RecoveryProofScheduler::spawn(
        env.state.clone(),
        orbivisor_api::RecoveryProofSchedulerConfig {
            tick: Duration::from_millis(50),
        },
    )
}

/// 하루에 한 번, 지금부터 먼 시각
fn proof_body(name: &str, vms: Value) -> Value {
    let at = format!("{:02}:00", (now() / 3600 + 12) % 24);
    json!({ "name": name, "spec": {
        "vms": vms, "schedule": { "at": at }, "pool": "chk", "settle_secs": 0,
    } })
}

async fn live_vm(env: &Env, name: &str) -> Uuid {
    let mut spec = vm_spec(&["lan"], true);
    spec.power = orbivisor_types::vm::PowerState::Stopped;
    let vm: Vm = Resource::new(name, spec);
    env.cluster.create(&vm).await.unwrap();
    vm.id
}

fn proof_of(env: &Env, name: &str) -> orbivisor_types::recovery_proof::RecoveryProof {
    env.cluster
        .get_by_name::<orbivisor_types::recovery_proof::RecoveryProofSpec>(name)
        .unwrap()
        .unwrap()
}

/// 회차가 백업을 켜 보고, 결과를 서명한 보고서로 남긴다. 보고서는 앞 보고서로 이어지고 일정을 지우면 함께 지워진다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proof_run_boots_backups_and_signs_a_report() {
    use orbivisor_peer::pki::{ClusterCa, node_key_and_csr};
    use orbivisor_types::audit_sign::LineSigner;
    use orbivisor_types::ca::{CaRotation, CaStep, LockedCaKey};
    use orbivisor_types::cluster::ClusterSpec;
    use orbivisor_types::recovery_proof::ProofResult;
    use orbivisor_types::recovery_proof::report::{RecoveryReportSpec, SignedReport, check_chain};
    let agent = Arc::new(Agent::default());
    agent.answer.store(true, Ordering::SeqCst);
    agent.healthy.store(true, Ordering::SeqCst);
    // 노드 인증서는 클러스터 CA가 낸다.
    let env = check_env_with(agent.clone(), |s| {
        let info = s.cluster.list::<ClusterSpec>().unwrap().1.remove(0).spec;
        let ca = ClusterCa {
            cert_pem: info.ca_cert_pem,
            key_pem: info.ca_key_pem,
        };
        let (key, csr) = node_key_and_csr().unwrap();
        let cert = ca
            .sign_node(&csr, Uuid::now_v7(), &["10.0.0.1".into()])
            .unwrap();
        s.node_signer = Some(Arc::new(LineSigner::new(&key, &cert).unwrap()));
    })
    .await;
    let ca = env.ca_pem();
    let admin = env.admin().await;
    let web = live_vm(&env, "web").await;
    live_vm(&env, "bare").await;
    backup(&env, "web-b1", web, "web", 60, true).await;

    let (status, made) = admin
        .post(
            "/recovery-proofs",
            proof_body("nightly", json!({ "names": ["web", "bare", "gone"] })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let loops = (scheduler(&env), proof_scheduler(&env));
    until("no next run", || {
        proof_of(&env, "nightly").status.next_run.is_some()
    })
    .await;
    assert!(proof_of(&env, "nightly").status.next_run > Some(now()));

    let run = |body: Value| admin.post("/recovery-proofs/nightly/actions/run", body);
    let (status, body) = run(json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    until("the run did not finish", || {
        proof_of(&env, "nightly").status.runs == 1
    })
    .await;
    let p = proof_of(&env, "nightly");
    assert_eq!(p.status.run, None);
    assert_eq!(
        serde_json::to_value(p.status.proven[&web].level).unwrap(),
        "app"
    );
    // 시험 VM과 거품은 남지 않는다.
    let (_, checks) = admin.get("/recovery-checks").await;
    assert_eq!(checks["items"][0]["status"]["state"], "passed");
    assert_eq!(
        checks["items"][0]["labels"]["orbivisor.io/recovery-proof"],
        format!("{}/1", p.id)
    );
    assert!(vm_named(&env, "web-chk").is_none());

    let (status, cover) = admin.get("/recovery-proofs/nightly/coverage").await;
    assert_eq!(status, StatusCode::OK, "{cover}");
    assert_eq!(
        (&cover["proven"], &cover["overdue"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(cover["missing"], json!(["gone"]));
    assert_eq!(cover["vms"][0]["name"], "bare");
    assert_eq!(cover["vms"][0]["last"]["result"], "no-point");
    assert_eq!(cover["vms"][0]["last"]["detail"], "the VM has no backup");

    // CA를 교체하는 동안: 클러스터 CA는 아직 옛것이고 이 노드의 인증서는 새 CA의 것이다. 보고서는 서명을 확인할 수 있는 CA를 담는다.
    let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let mut spec = info.spec;
    spec.identity = Some(orbivisor_peer::pki::cluster_identity(&spec).unwrap());
    spec.ca_cert_pem = ClusterCa::generate("old").unwrap().cert_pem;
    spec.ca_rotation = Some(CaRotation {
        step: CaStep::Reissue,
        new_ca_pem: ca.clone(),
        signature: None,
        new_key: LockedCaKey {
            nonce: String::new(),
            sealed: String::new(),
        },
        started_at: now(),
        node_keys: vec![],
    });
    env.cluster
        .update_spec(info.id, None, info.labels, &spec)
        .await
        .unwrap();

    // 청한 VM만 다시 한다.
    let (status, body) = run(json!({ "vms": ["web"] })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    until("the second run did not finish", || {
        proof_of(&env, "nightly").status.runs == 2
    })
    .await;
    let (_, list) = admin.get("/recovery-proofs/nightly/reports").await;
    let numbers: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["number"])
        .collect();
    assert_eq!(numbers, [2, 1]);
    assert_eq!(
        (&list[1]["proven"], &list[1]["no_point"]),
        (&json!(1), &json!(1))
    );
    let mut reports = Vec::new();
    for n in [1, 2] {
        let (status, file) = admin
            .get(&format!("/recovery-proofs/nightly/reports/{n}"))
            .await;
        assert_eq!(status, StatusCode::OK, "{file}");
        let signed = SignedReport::parse(file.to_string().as_bytes()).unwrap();
        assert_eq!(signed.ca_certificate, ca);
        reports.push(signed.open(Some(&ca)).unwrap());
    }
    assert_eq!(check_chain(&mut reports), []);
    assert_eq!(reports[0].body.count(ProofResult::Proven), 1);
    assert_eq!(reports[0].body.covered, 2);
    assert_eq!(reports[1].body.items.len(), 1);
    assert_eq!(reports[1].body.items[0].name, "web");

    let (status, body) = admin.delete("/recovery-proofs/nightly").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    until("the reports stayed", || {
        env.cluster
            .list::<RecoveryReportSpec>()
            .unwrap()
            .1
            .is_empty()
    })
    .await;
    loops.0.shutdown().await;
    loops.1.shutdown().await;
}

/// 밖과 닿는 네트워크는 받지 않고, 끈 일정과 도는 일정은 당기지 못하며, 읽기만 되는 사용자는 바꾸지 못한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proofs_are_validated_and_guarded() {
    let env = check_env(Arc::new(Agent::default())).await;
    let admin = env.admin().await;
    let post = |body: Value| admin.post("/recovery-proofs", body);
    let with = |key: &str, value: Value| {
        let mut b = proof_body("nightly", json!({ "all": true }));
        b["spec"][key] = value;
        b
    };
    for to in ["phys", "user"] {
        let got = post(with("networks", json!({ "lan": to }))).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "recovery_check_not_isolated");
    }
    for bad in [
        with("pool", json!("nope")),
        with("per_run", json!(0)),
        with("allow_routed_networks", json!(true)),
    ] {
        assert!(post(bad).await.0.is_client_error());
    }
    let mut off = with("networks", json!({ "lan": "iso" }));
    off["spec"]["enabled"] = json!(false);
    let (status, body) = post(off.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run = "/recovery-proofs/nightly/actions/run";
    let got = admin.post(run, json!({})).await;
    assert_error(&got, StatusCode::CONFLICT, "recovery_proof_disabled");

    off["spec"]["enabled"] = json!(true);
    let spec = json!({ "spec": off["spec"] });
    let (status, body) = admin
        .put("/recovery-proofs/nightly", spec.clone(), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let got = admin.post(run, json!({ "vms": ["nobody"] })).await;
    assert_eq!(got.0, StatusCode::NOT_FOUND);

    let viewer = env.user("vic", "viewer").await;
    assert_eq!(viewer.get("/recovery-proofs").await.0, StatusCode::OK);
    for got in [
        viewer.post(run, json!({})).await,
        viewer.put("/recovery-proofs/nightly", spec, None).await,
        viewer.delete("/recovery-proofs/nightly").await,
    ] {
        assert_eq!(got.0, StatusCode::FORBIDDEN);
    }

    set_feature(&env, RECOVERY_PROOF, false).await;
    let got = post(proof_body("other", json!({ "all": true }))).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
}

/// 거의 찬 풀에는 복원하지 않고 까닭을 적는다. 회차를 도는 동안 지워진 백업은 다시 고른다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proof_leaves_room_in_the_pool_and_repicks_a_deleted_backup() {
    use orbivisor_types::backup::BackupDisk;
    use orbivisor_types::recovery_proof::{
        ProofItem, ProofPoint, ProofResult, ProofRun, RecoveryProofSpec,
    };
    let env = check_env(Arc::new(Agent::default())).await;
    let admin = env.admin().await;
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let chk = me.status.pools.get_mut("chk").unwrap();
    (chk.total_bytes, chk.available_bytes) = (100 << 30, 12 << 30);
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    // 증분이라 파일은 작지만 복원하면 디스크 크기만큼 쓴다.
    let big = live_vm(&env, "big").await;
    let id = backup(&env, "big-b1", big, "big", 60, false).await;
    let mut b = env.cluster.get::<BackupSpec>(id).unwrap().unwrap();
    b.status.disks = vec![BackupDisk {
        name: "disk0".into(),
        file: "disk0.qcow2".into(),
        virtual_bytes: 5 << 30,
        stored_bytes: 1 << 20,
        sha256: None,
        encryption: None,
    }];
    env.cluster
        .update_status::<BackupSpec>(id, &b.status)
        .await
        .unwrap();
    let web = live_vm(&env, "web").await;
    let left = backup(&env, "web-b2", web, "web", 60, false).await;
    let body = proof_body("nightly", json!({ "names": ["big", "web"] }));
    let (status, made) = admin.post("/recovery-proofs", body).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");

    let mut p = proof_of(&env, "nightly");
    let item = |vm, name: &str, backup| ProofItem {
        vm,
        name: name.into(),
        point: Some(ProofPoint {
            backup,
            name: format!("{name}-b1"),
            created_at: now() - 60,
            target: "bk".into(),
        }),
        check: None,
        outcome: None,
    };
    p.status.run = Some(ProofRun {
        number: 1,
        started_at: now(),
        items: vec![item(big, "big", id), item(web, "web", Uuid::now_v7())],
    });
    env.cluster
        .update_status::<RecoveryProofSpec>(p.id, &p.status)
        .await
        .unwrap();
    let loops = (scheduler(&env), proof_scheduler(&env));
    until("the run did not decide", || {
        proof_of(&env, "nightly").status.last.contains_key(&web)
    })
    .await;
    let s = proof_of(&env, "nightly").status;
    let full = &s.last[&big];
    assert_eq!(full.result, ProofResult::Skipped);
    assert!(
        full.detail
            .starts_with("storage pool chk has 12288 MiB free; a test needs 5120 MiB"),
        "{}",
        full.detail
    );
    let point = s.run.unwrap().items[1].point.clone().unwrap();
    assert_eq!((point.backup, point.name.as_str()), (left, "web-b2"));
    loops.1.shutdown().await;
    loops.0.shutdown().await;
}

/// 시험 VM의 라벨은 클러스터만 단다: 사용자가 붙이면 버린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn users_cannot_label_a_vm_as_a_test() {
    let env = check_env(Arc::new(Agent::default())).await;
    let admin = env.admin().await;
    live_vm(&env, "web").await;
    let (_, vm) = admin.get("/vms/web").await;
    let labels =
        json!({ "orbivisor.io/recovery-check": "x", "orbivisor.io/dr-test": "x", "a": "b" });
    let body = json!({ "spec": vm["spec"], "labels": labels });
    let (status, got) = admin.put("/vms/web", body, None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        vm_named(&env, "web").unwrap().labels,
        [("a".into(), "b".into())].into()
    );
    let body = json!({ "name": "db", "spec": vm["spec"], "labels": labels });
    let (status, got) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CREATED, "{got}");
    assert!(
        !vm_named(&env, "db")
            .unwrap()
            .labels
            .contains_key("orbivisor.io/dr-test")
    );
    let body = json!({ "name": "copy", "labels": labels });
    let (status, got) = admin.post("/vms/web/clone", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    until("the VM was not cloned", || vm_named(&env, "copy").is_some()).await;
    assert_eq!(
        vm_named(&env, "copy").unwrap().labels,
        [("a".into(), "b".into())].into()
    );
}
