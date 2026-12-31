//! Ceph 자동 구성(계획 56)의 Task와 클라이언트 설정 에이전트. 노드의 명령은 가짜 실행기가 받고 파일은 임시
//! 디렉터리에 쓴다. 리소스와 Task는 시험이 저장소에 직접 만든다(API는 계획 56 스테이지 5).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use common::{Client, Env, MOUNT_ROOT, WAIT};
use orbivisor_api::{CephAgent, S3Agent, S3Gateway, S3Probe};
use orbivisor_cluster::watch::WatchEvent;
use orbivisor_driver::DirStorage;
use orbivisor_driver::ceph::{
    CONF_MARK, CephHost, CephOptions, CephPaths, CmdOutput, DAEMON_PACKAGES, FakeRunner,
};
use orbivisor_peer::pki::{ClusterCa, s3_cert};
use orbivisor_types::ca::{CaRequestSpec, CaRequestStatus, CertPurpose, SignRequest};
use orbivisor_types::ceph::{
    CEPH_NAME, CephDaemon, CephKeys, CephMon, CephNoout, CephPending, CephPhase, CephSpec,
    CephStatus, CephWideVm, is_key256,
};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::lb_proxy::LbCertRef;
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::s3::CephS3;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::tls_certificate::TlsCertificateSpec;
use orbivisor_types::vip::VipHolderSpec;
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const FSID: &str = "18796e2f-112c-44cf-9d48-09f825f0a14b";
const VERSION: &str =
    "ceph version 19.2.3 (c92aebb279828e9c3c1f5d24613efca272649e62) squid (stable)\n";
const RELEASE: &str = "19.2.3 squid";
const LSBLK: &[u8] = include_bytes!("../../orbivisor-driver/src/ceph/fixtures/lsblk-root.json");
const PVS: &[u8] = include_bytes!("../../orbivisor-driver/src/ceph/fixtures/pvs.json");
const OSD_TREE: &[u8] = include_bytes!("../../orbivisor-driver/src/ceph/fixtures/osd-tree.json");

fn keys() -> CephKeys {
    CephKeys {
        mon: "AQmon".into(),
        admin: "AQadmin".into(),
        bootstrap_osd: "AQosd".into(),
        client: "AQclient".into(),
        ..Default::default()
    }
}

fn spec() -> CephSpec {
    CephSpec {
        fsid: FSID.parse().unwrap(),
        // 시험 노드의 주소는 127.0.0.1이다.
        public_network: "127.0.0.0/8".parse().unwrap(),
        cluster_network: None,
        keys: keys(),
        s3: None,
    }
}

fn mon(node: Uuid, name: &str, addr: &str) -> CephMon {
    CephMon {
        node,
        name: name.into(),
        addr: addr.parse().unwrap(),
    }
}

/// 가짜 실행기와 임시 디렉터리를 쓰는 `CephHost`
struct Host {
    _dir: TempDir,
    root: PathBuf,
    fake: Arc<FakeRunner>,
    host: Arc<CephHost>,
}

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let fake = Arc::new(FakeRunner::new());
        let paths = CephPaths {
            etc_ceph: root.join("etc/ceph"),
            var_lib_ceph: root.join("var/lib/ceph"),
            client_dir: root.join("etc/orbivisor/ceph"),
            by_id: root.join("dev/disk/by-id"),
            yum_repos: root.join("etc/yum.repos.d"),
        };
        let options = CephOptions {
            wait_step: Duration::from_millis(5),
            wait_limit: Duration::from_millis(300),
            any_os: true,
            ..CephOptions::default()
        };
        let host = Arc::new(CephHost::new(fake.clone(), paths, options));
        Self {
            _dir: dir,
            root,
            fake,
            host,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap()
    }

    /// 꾸러미가 모두 깔려 있고 Ceph 19.2다.
    fn installed(&self) {
        let out: String = DAEMON_PACKAGES
            .iter()
            .map(|p| format!("{p} install ok installed\n"))
            .collect();
        self.fake.reply("dpkg-query", CmdOutput::ok(out));
        self.fake.reply("ceph --version", CmdOutput::ok(VERSION));
    }

    /// `prefix`로 시작하는 명령 줄의 수
    fn count(&self, prefix: &str) -> usize {
        self.fake
            .calls()
            .iter()
            .filter(|c| c.starts_with(prefix))
            .count()
    }
}

/// 게이트웨이가 답하는지 시험이 정한다.
struct FakeProbe(AtomicBool);

#[async_trait]
impl S3Probe for FakeProbe {
    async fn answers(&self, _port: u16) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// 가짜 Ceph 단계를 쓰는 Task 실행기와 API
struct Ceph {
    env: Env,
    host: Host,
    admin: Client,
    probe: Arc<FakeProbe>,
    gateway: Arc<S3Gateway>,
}

impl Ceph {
    async fn start() -> Self {
        let mut env = Env::start().await;
        let host = Host::new();
        env.stop_runner().await;
        let ceph = host.host.clone();
        let probe = Arc::new(FakeProbe(AtomicBool::new(true)));
        std::fs::create_dir(host.path("pki")).unwrap();
        let gateway = Arc::new(S3Gateway::new(
            env.cluster.clone(),
            env.node,
            ceph.clone(),
            host.path("pki"),
            probe.clone(),
        ));
        let s3 = gateway.clone();
        env.start_runner_config(Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT)), |c| {
            c.ceph = Some(ceph);
            c.s3 = Some(s3);
        })
        .await;
        let admin = env.admin().await;
        Self {
            env,
            host,
            admin,
            probe,
            gateway,
        }
    }

    /// `Ceph` 리소스를 만든다.
    async fn create(&self, status: CephStatus) -> Uuid {
        let mut ceph = Resource::new(CEPH_NAME, spec());
        ceph.status = status;
        self.env.cluster.create(&ceph).await.unwrap();
        ceph.id
    }

    fn ceph(&self) -> CephStatus {
        self.env
            .cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .unwrap()
            .unwrap()
            .status
    }

    /// 이 노드의 Task를 만들고 끝날 때까지 기다린다.
    async fn run(&self, op: TaskOp, ceph: Uuid) -> Value {
        let mut task: Task = Resource::new(
            "",
            TaskSpec {
                op,
                target: ceph,
                node: self.env.node,
            },
        );
        task.name = task.id.to_string();
        self.env.cluster.create(&task).await.unwrap();
        self.admin.wait_task(&json!({ "id": task.id })).await
    }

    fn ready(&self) -> CephStatus {
        CephStatus {
            phase: CephPhase::Ready,
            mons: vec![mon(Uuid::nil(), "node0", "127.0.0.9")],
            mgrs: vec![Uuid::nil()],
            release: Some(RELEASE.into()),
            ..CephStatus::default()
        }
    }
}

fn state(task: &Value) -> &str {
    task["status"]["state"].as_str().unwrap()
}

fn error(task: &Value) -> &str {
    task["status"]["error"].as_str().unwrap_or_default()
}

/// 부트스트랩: 설치 확인 → mon(새 monmap) → 정족수 → mgr → available. 끝나면 `ready`와 mon·mgr·판이 Raft에,
/// 데몬 conf(이 mon)·admin 키링·클라이언트 설정이 노드에 있다.
#[tokio::test]
async fn init_bootstraps_a_monitor_and_a_manager() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    h.fake.reply_seq(
        "ceph --connect-timeout 10 quorum_status",
        vec![
            CmdOutput::ok(r#"{"quorum_names":[]}"#),
            CmdOutput::ok(r#"{"quorum_names":["node1"]}"#),
        ],
    );
    h.fake.reply(
        "ceph --connect-timeout 10 mgr stat",
        CmdOutput::ok(r#"{"available":true,"active_name":"node1"}"#),
    );
    let id = c
        .create(CephStatus {
            init_node: Some(c.env.node),
            ..CephStatus::default()
        })
        .await;
    let (revision, _) = c.env.cluster.list::<TaskSpec>().unwrap();
    let mut watch = c.env.cluster.watch(revision).unwrap();
    let task = c.run(TaskOp::CephInit, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    // 진행률 stage는 단계 이름이다(바이트 0/0).
    let mut stages: Vec<String> = Vec::new();
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(200), watch.next()).await {
        let WatchEvent::Put {
            kind: Kind::Task,
            resource,
        } = ev
        else {
            continue;
        };
        let t: Task = serde_json::from_value(serde_json::to_value(resource).unwrap()).unwrap();
        if let Some(p) = t.status.progress {
            assert_eq!((p.done_bytes, p.total_bytes), (0, 0));
            if stages.last() != Some(&p.stage) {
                stages.push(p.stage);
            }
        }
    }
    assert_eq!(
        stages,
        [
            "checking",
            "installing-packages",
            "opening-firewall",
            "writing-config",
            "creating-monitor",
            "starting-monitor",
            "waiting-for-quorum",
            "creating-manager",
        ]
    );

    let status = c.ceph();
    assert_eq!(status.phase, CephPhase::Ready);
    assert_eq!(status.mons, [mon(c.env.node, "node1", "127.0.0.1")]);
    assert_eq!(status.mgrs, [c.env.node]);
    assert_eq!(status.release.as_deref(), Some(RELEASE));
    assert_eq!(status.last_error, None);

    // 명령의 차례(앞 세 낱말)
    let order: Vec<String> = h
        .fake
        .calls()
        .iter()
        .map(|c| c.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        order,
        [
            "dpkg-query -W -f",
            "ceph --version",
            // aes256k 키를 아는지 물음(가짜 실행기의 빈 답 — 모름).
            "ceph-authtool --key-type aes256k",
            // firewalld가 돌지 않는다(가짜 실행기의 빈 답).
            "firewall-cmd --state",
            "monmaptool --create --addv",
            "chown -R ceph:ceph",
            "ceph-mon --mkfs -i",
            "systemctl enable ceph.target",
            "systemctl enable --now",
            "ceph --connect-timeout 10",
            "ceph --connect-timeout 10",
            "ceph --connect-timeout 10",
            "chown -R ceph:ceph",
            "systemctl enable ceph-mgr.target",
            "systemctl enable --now",
            "systemctl is-active ceph-mgr@node1",
            "ceph --connect-timeout 10",
        ]
    );
    assert!(h.fake.calls()[11].contains("auth get-or-create mgr.node1"));
    assert!(h.fake.calls()[16].contains("mgr stat"));

    let addrv = "[v2:127.0.0.1:3300,v1:127.0.0.1:6789]";
    assert_eq!(
        h.read("etc/ceph/ceph.conf"),
        format!(
            "{CONF_MARK}\n[global]\nfsid = {FSID}\nmon_host = {addrv}\npublic_network = 127.0.0.0/8\n\
             auth_cluster_required = cephx\nauth_service_required = cephx\nauth_client_required = cephx\n\
             [mon]\nauth_allow_insecure_global_id_reclaim = false\n"
        )
    );
    assert!(
        h.read("etc/ceph/ceph.client.admin.keyring")
            .starts_with("[client.admin]\n\tkey = AQadmin\n")
    );
    let keyring = h.path("etc/orbivisor/ceph/ceph.client.orbivisor.keyring");
    assert_eq!(
        std::fs::read_to_string(&keyring).unwrap(),
        "[client.orbivisor]\n\tkey = AQclient\n"
    );
    assert_eq!(
        h.read("etc/orbivisor/ceph/ceph.conf"),
        format!(
            "{CONF_MARK}\n[global]\nfsid = {FSID}\nmon_host = {addrv}\n\
             auth_cluster_required = cephx\nauth_service_required = cephx\nauth_client_required = cephx\n\
             [client]\nkeyring = {}\n",
            keyring.display()
        )
    );
    assert!(h.path("var/lib/ceph/mon/ceph-node1/done").exists());
}

/// 정족수에 들지 못하면 실패하고 이유를 리소스에 남긴다(phase는 그대로). 같은 요청을 다시 하면 mon 저장소를
/// 다시 만들지 않고 이어서 `ready`가 된다.
#[tokio::test]
async fn a_failed_init_records_the_error_and_resumes() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    h.fake.reply(
        "ceph --connect-timeout 10 quorum_status",
        CmdOutput::ok(r#"{"quorum_names":[]}"#),
    );
    let id = c
        .create(CephStatus {
            init_node: Some(c.env.node),
            ..CephStatus::default()
        })
        .await;
    let task = c.run(TaskOp::CephInit, id).await;
    assert_eq!(state(&task), "failed");
    assert_eq!(
        error(&task),
        "timed out waiting for the monitor to join the quorum"
    );
    let status = c.ceph();
    assert_eq!(status.phase, CephPhase::Bootstrapping);
    assert_eq!(
        status.last_error.as_deref(),
        Some("timed out waiting for the monitor to join the quorum")
    );
    assert!(status.mons.is_empty());
    assert_eq!(h.count("ceph-mon --mkfs"), 1);

    h.fake.reply(
        "ceph --connect-timeout 10 quorum_status",
        CmdOutput::ok(r#"{"quorum_names":["node1"]}"#),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 mgr stat",
        CmdOutput::ok(r#"{"available":true,"active_name":"node1"}"#),
    );
    let task = c.run(TaskOp::CephInit, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count("ceph-mon --mkfs"), 1);
    let status = c.ceph();
    assert_eq!(status.phase, CephPhase::Ready);
    assert_eq!(status.last_error, None);
    assert_eq!(status.mons.len(), 1);
}

/// 이 노드의 Ceph가 `aes256k` 키를 안다(19.2.9부터 새 mon은 그 키만 받는다).
fn knows_key256(h: &Host) {
    h.fake.reply(
        "ceph-authtool --key-type aes256k --gen-print-key",
        CmdOutput::ok("AgBQZjRrNBPIDyAAJc/Ki1ctzUjjFTIJaRmdhddrXxmS9Zkh16S72mfqcEU=\n"),
    );
}

/// Ceph가 `aes256k`를 알면 첫 mon을 만들기 전에 저장된 키를 그 형식으로 바꾸고, 그 키로 mon·admin·클라이언트를 만든다.
/// 이어서 다시 해도 한 번 바꾼 키를 그대로 쓴다. 키를 교체해도 같은 형식이다.
#[tokio::test]
async fn init_uses_aes256k_keys_when_ceph_knows_them() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    knows_key256(h);
    h.fake.reply(
        "ceph --connect-timeout 10 quorum_status",
        CmdOutput::ok(r#"{"quorum_names":[]}"#),
    );
    let id = c
        .create(CephStatus {
            init_node: Some(c.env.node),
            ..CephStatus::default()
        })
        .await;
    let stored = || {
        let ceph = c.env.cluster.get_by_name::<CephSpec>(CEPH_NAME).unwrap();
        ceph.unwrap().spec.keys
    };
    assert_eq!(state(&c.run(TaskOp::CephInit, id).await), "failed");
    let keys = stored();
    for key in [&keys.mon, &keys.admin, &keys.bootstrap_osd, &keys.client] {
        assert!(is_key256(key), "{key}");
    }
    assert!(
        h.read("etc/ceph/ceph.client.admin.keyring")
            .starts_with(&format!("[client.admin]\n\tkey = {}\n", keys.admin))
    );
    assert_eq!(
        h.read("etc/orbivisor/ceph/ceph.client.orbivisor.keyring"),
        format!("[client.orbivisor]\n\tkey = {}\n", keys.client)
    );

    h.fake.reply(
        "ceph --connect-timeout 10 quorum_status",
        CmdOutput::ok(r#"{"quorum_names":["node1"]}"#),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 mgr stat",
        CmdOutput::ok(r#"{"available":true,"active_name":"node1"}"#),
    );
    let task = c.run(TaskOp::CephInit, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count("ceph-mon --mkfs"), 1);
    assert_eq!(stored(), keys);
}

/// 옛 형식의 키로 만든 mon 저장소가 이미 있으면(옛 버전의 Orbivisor가 만들다 실패함) 키를 바꾸지 않고 치우는 법을 알린다.
#[tokio::test]
async fn init_does_not_change_the_keys_under_an_existing_monitor() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    h.fake.reply(
        "ceph --connect-timeout 10 quorum_status",
        CmdOutput::ok(r#"{"quorum_names":[]}"#),
    );
    let id = c
        .create(CephStatus {
            init_node: Some(c.env.node),
            ..CephStatus::default()
        })
        .await;
    assert_eq!(state(&c.run(TaskOp::CephInit, id).await), "failed");
    knows_key256(h);
    let task = c.run(TaskOp::CephInit, id).await;
    assert_eq!(state(&task), "failed");
    let store = h.path("var/lib/ceph/mon/ceph-node1");
    assert_eq!(
        error(&task),
        format!(
            "{0} was made with older keys that this Ceph refuses; move it away and run this again: \
             systemctl disable --now ceph-mon@node1; mv {0} {0}.old",
            store.display()
        )
    );
    let ceph = c.env.cluster.get_by_name::<CephSpec>(CEPH_NAME).unwrap();
    assert_eq!(ceph.unwrap().spec.keys, keys());
}

/// 클러스터의 키가 `aes256k`인데 그 형식을 모르는 노드는 Ceph에 붙지 못하므로 꾸러미를 올리라고 거절한다.
#[tokio::test]
async fn a_node_that_does_not_know_aes256k_cannot_join() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    let mut ceph = Resource::new(CEPH_NAME, spec());
    ceph.spec.keys.client = "AgBQZjRrNBPIDyAAJc/Ki1ctzUjjFTIJaRmdhddrXxmS9Zkh16S72mfqcEU=".into();
    ceph.status = c.ready();
    c.env.cluster.create(&ceph).await.unwrap();
    for op in [TaskOp::CephClientInstall, TaskOp::CephMonAdd] {
        let task = c.run(op, ceph.id).await;
        assert_eq!(
            error(&task),
            "the Ceph on node \"node1\" (19.2.3 squid) does not know aes256k keys, which this Ceph \
             cluster uses; upgrade its Ceph packages first"
        );
    }
    assert_eq!(h.count("monmaptool"), 0);
    knows_key256(h);
    let task = c.run(TaskOp::CephClientInstall, ceph.id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
}

/// 부트스트랩을 다른 노드로 옮긴 뒤(또는 자리가 다른 Task의 것) 옛 부트스트랩 Task가 돌면 mon 저장소를 만들기
/// 전에 멈춘다 — 같은 fsid로 두 번째 클러스터를 세우지 않는다. 버려진 Task의 실패는 `last_error`에 남기지 않는다.
#[tokio::test]
async fn an_init_moved_to_another_node_stops_before_mkfs() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    let elsewhere = Uuid::now_v7();
    let id = c
        .create(CephStatus {
            init_node: Some(elsewhere),
            ..CephStatus::default()
        })
        .await;
    let task = c.run(TaskOp::CephInit, id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert_eq!(
        error(&task),
        "the Ceph bootstrap was moved off node \"node1\"; this task stops"
    );
    assert_eq!(h.count("monmaptool"), 0);
    assert_eq!(h.count("ceph-mon --mkfs"), 0);
    let status = c.ceph();
    assert_eq!(status.init_node, Some(elsewhere));
    assert_eq!(status.last_error, None);
    assert_eq!(status.release, None);
    assert!(status.mons.is_empty());

    // 부트스트랩 노드는 이 노드지만 자리는 다른(새) Task의 것이다.
    let other = Uuid::now_v7();
    c.env
        .cluster
        .update_status::<CephSpec>(
            id,
            &CephStatus {
                init_node: Some(c.env.node),
                pending: Some(CephPending {
                    op: TaskOp::CephInit,
                    node: c.env.node,
                    task: other,
                }),
                ..CephStatus::default()
            },
        )
        .await
        .unwrap();
    let task = c.run(TaskOp::CephInit, id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert_eq!(h.count("ceph-mon --mkfs"), 0);
    assert_eq!(c.ceph().pending.map(|p| p.task), Some(other));
}

/// 표시 없는 `/etc/ceph/ceph.conf`가 있으면 아무 명령 없이 실패하고 mon·mgr은 그대로다.
#[tokio::test]
async fn a_foreign_ceph_config_stops_the_task() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    std::fs::create_dir_all(h.path("etc/ceph")).unwrap();
    std::fs::write(h.path("etc/ceph/ceph.conf"), "[global]\nfsid = x\n").unwrap();
    let id = c
        .create(CephStatus {
            init_node: Some(c.env.node),
            ..CephStatus::default()
        })
        .await;
    let task = c.run(TaskOp::CephInit, id).await;
    assert_eq!(state(&task), "failed");
    let expected = format!(
        "node \"node1\" already has {} not written by Orbivisor (another Ceph cluster?); \
         Orbivisor does not adopt an existing Ceph — use it as an rbd storage pool instead, or \
         move the file away",
        h.path("etc/ceph/ceph.conf").display()
    );
    assert_eq!(error(&task), expected);
    assert!(h.fake.calls().is_empty());
    let status = c.ceph();
    assert_eq!(status.phase, CephPhase::Bootstrapping);
    assert!(status.mons.is_empty() && status.mgrs.is_empty() && status.release.is_none());
    assert_eq!(status.last_error.as_deref(), Some(expected.as_str()));
    assert_eq!(h.read("etc/ceph/ceph.conf"), "[global]\nfsid = x\n");
}

/// 기다리던 파일이 `want`를 담을 때까지 기다린다.
async fn wait_file(path: &Path, want: &str) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if text.contains(want) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{} has no {want:?}: {text}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// mon 더하기: 정족수에서 monmap을 받아 이 mon을 더하고 정족수에 들면 `mons`에 더한다. 에이전트가 클라이언트
/// 설정의 `mon_host`를 둘로 고친다.
#[tokio::test]
async fn adding_a_monitor_updates_every_client_config() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    h.fake.reply(
        "ceph --connect-timeout 10 quorum_status",
        CmdOutput::ok(r#"{"quorum_names":["node0","node1"]}"#),
    );
    let id = c.create(c.ready()).await;
    let agent = CephAgent::spawn(c.env.cluster.clone(), c.env.node, h.host.clone());
    let client = h.path("etc/orbivisor/ceph/ceph.conf");
    wait_file(
        &client,
        "mon_host = [v2:127.0.0.9:3300,v1:127.0.0.9:6789]\n",
    )
    .await;

    let task = c.run(TaskOp::CephMonAdd, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(
        c.ceph().mons,
        [
            mon(Uuid::nil(), "node0", "127.0.0.9"),
            mon(c.env.node, "node1", "127.0.0.1")
        ]
    );
    let tmp = h.path("var/lib/ceph/tmp/opl-mon-node1");
    let calls = h.fake.calls();
    // 정족수는 Raft의 mon(node0)에만 묻는다.
    assert!(
        calls.iter().any(|l| l
            == "ceph --connect-timeout 10 quorum_status -m [v2:127.0.0.9:3300,v1:127.0.0.9:6789] \
                --format json"),
        "{calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|l| l == "ceph --connect-timeout 10 quorum_status --format json"),
        "{calls:?}"
    );
    let getmap = calls
        .iter()
        .position(|l| l.contains("mon getmap"))
        .expect("mon getmap");
    assert_eq!(
        calls[getmap..getmap + 3],
        [
            format!(
                "ceph --connect-timeout 10 mon getmap -o {}/monmap",
                tmp.display()
            ),
            format!("monmaptool --print {}/monmap", tmp.display()),
            format!(
                "monmaptool --addv node1 [v2:127.0.0.1:3300,v1:127.0.0.1:6789] {}/monmap",
                tmp.display()
            ),
        ]
    );
    wait_file(
        &client,
        "mon_host = [v2:127.0.0.9:3300,v1:127.0.0.9:6789] [v2:127.0.0.1:3300,v1:127.0.0.1:6789]\n",
    )
    .await;
    // 데몬 conf도 Orbivisor가 쓴 것이라 에이전트가 맞춘다.
    wait_file(
        &h.path("etc/ceph/ceph.conf"),
        "mon_host = [v2:127.0.0.9:3300,v1:127.0.0.9:6789] [v2:127.0.0.1:3300,v1:127.0.0.1:6789]\n",
    )
    .await;
    agent.shutdown().await;
}

/// 클러스터가 준비되기 전에는 mon·mgr·OSD를 더하지 않는다.
#[tokio::test]
async fn tasks_after_init_need_a_ready_cluster() {
    let c = Ceph::start().await;
    let id = c.create(CephStatus::default()).await;
    for op in [
        TaskOp::CephMonAdd,
        TaskOp::CephMgrAdd,
        TaskOp::CephOsdAdd {
            device: "/dev/sdb".into(),
            wipe: false,
        },
    ] {
        let task = c.run(op, id).await;
        assert_eq!(error(&task), "the Ceph cluster is not ready yet");
    }
    assert!(c.host.fake.calls().is_empty());
}

/// mgr 더하기: 키링을 만들고 유닛이 active가 되면 `mgrs`에 더한다.
#[tokio::test]
async fn adding_a_manager() {
    let c = Ceph::start().await;
    c.host.installed();
    let id = c.create(c.ready()).await;
    let task = c.run(TaskOp::CephMgrAdd, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(c.ceph().mgrs, [Uuid::nil(), c.env.node]);
    assert_eq!(
        c.host
            .count("ceph --connect-timeout 10 auth get-or-create mgr.node1"),
        1
    );
    assert_eq!(c.host.count("systemctl enable --now ceph-mgr@node1"), 1);
    assert!(c.host.path("etc/ceph/ceph.client.admin.keyring").exists());
}

/// OSD 더하기: 빈 디스크에 OSD를 만들고 `osd_nodes`에 더한다. 쓰는 중인 디스크는 명령 없이 실패한다. 판이 다른
/// 노드는 거절한다. mon·mgr이 없는 이 노드에는 admin 키링이 없어(admin으로 부른 `ceph`는 실패) OSD가 up인지는
/// client.orbivisor(Task가 쓴 클라이언트 설정)로 본다.
#[tokio::test]
async fn adding_osds() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    h.fake.reply("lsblk", CmdOutput::ok(LSBLK));
    h.fake.reply("pvs", CmdOutput::ok(PVS));
    h.fake
        .reply("lvs", CmdOutput::ok(r#"{"report":[{"lv":[]}]}"#));
    h.fake.reply(
        "ceph --connect-timeout",
        CmdOutput::fail(
            1,
            "auth: unable to find a keyring on /etc/ceph/ceph.client.admin.keyring\n",
        ),
    );
    let osd_tree = format!(
        "ceph --conf {} --id orbivisor --connect-timeout 10 osd tree",
        h.path("etc/orbivisor/ceph/ceph.conf").display()
    );
    h.fake
        .reply("ceph-volume lvm list --format json", CmdOutput::ok("{}"));
    h.fake.reply(
        "ceph-volume lvm list /dev/sdb",
        CmdOutput::ok(format!(
            r#"{{"3":[{{"devices":["/dev/sdb"],"type":"block","tags":{{"ceph.cluster_fsid":"{FSID}","ceph.osd_fsid":"0851efa7-c274-4d7d-a734-b3a881914253","ceph.osd_id":"3"}}}}]}}"#
        )),
    );
    let id = c.create(c.ready()).await;

    let task = c
        .run(
            TaskOp::CephOsdAdd {
                device: "/dev/sda".into(),
                wipe: true,
            },
            id,
        )
        .await;
    assert_eq!(
        error(&task),
        "/dev/sda cannot hold an OSD: system disk (/ is on it)"
    );
    assert!(c.ceph().osd_nodes.is_empty());
    assert_eq!(h.count("ceph-volume lvm zap"), 0);

    // 유닛은 active지만 OSD가 Ceph에서 down이면 Task가 실패하고 노드를 더하지 않는다.
    h.fake.reply(
        &osd_tree,
        CmdOutput::ok(
            r#"{"nodes":[{"id":-3,"name":"node1","type":"host","children":[3]},{"id":3,"name":"osd.3","type":"osd","status":"down","reweight":1}],"stray":[]}"#,
        ),
    );
    let task = c
        .run(
            TaskOp::CephOsdAdd {
                device: "/dev/sdb".into(),
                wipe: false,
            },
            id,
        )
        .await;
    assert_eq!(
        error(&task),
        "OSD 3 did not come up: its unit is active but ceph osd tree does not show it up"
    );
    assert!(c.ceph().osd_nodes.is_empty());

    // 다시 하면 이미 만든 OSD를 켜기만 하고 up(osd-tree.json의 osd.3)을 기다린다.
    h.fake.reply(
        "ceph-volume lvm list --format json",
        CmdOutput::ok(format!(
            r#"{{"3":[{{"devices":["/dev/sdb"],"type":"block","tags":{{"ceph.cluster_fsid":"{FSID}","ceph.osd_fsid":"0851efa7-c274-4d7d-a734-b3a881914253","ceph.osd_id":"3"}}}}]}}"#
        )),
    );
    h.fake.reply(&osd_tree, CmdOutput::ok(OSD_TREE));
    let task = c
        .run(
            TaskOp::CephOsdAdd {
                device: "/dev/sdb".into(),
                wipe: false,
            },
            id,
        )
        .await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(c.ceph().osd_nodes, [c.env.node]);
    assert_eq!(
        h.count("ceph-volume lvm create --bluestore --data /dev/sdb"),
        1
    );
    assert_eq!(
        h.count("ceph-volume lvm activate 3 0851efa7-c274-4d7d-a734-b3a881914253"),
        1
    );
    assert_eq!(h.count("ceph-volume lvm activate --all"), 0);
    assert_eq!(h.count("ceph --connect-timeout"), 0);
    assert!(!h.path("etc/ceph/ceph.client.admin.keyring").exists());
    assert!(
        h.read("etc/orbivisor/ceph/ceph.conf")
            .contains("mon_host = [v2:127.0.0.9:3300,v1:127.0.0.9:6789]")
    );
    assert!(
        h.read("var/lib/ceph/bootstrap-osd/ceph.keyring")
            .starts_with("[client.bootstrap-osd]\n\tkey = AQosd\n")
    );

    // 클러스터가 다른 판을 돌린다.
    let mut status = c.ready();
    status.release = Some("18.2.7 reef".into());
    let ceph = c
        .env
        .cluster
        .get_by_name::<CephSpec>(CEPH_NAME)
        .unwrap()
        .unwrap();
    c.env
        .cluster
        .update_status::<CephSpec>(ceph.id, &status)
        .await
        .unwrap();
    let task = c
        .run(
            TaskOp::CephOsdAdd {
                device: "/dev/sdb".into(),
                wipe: false,
            },
            id,
        )
        .await;
    assert_eq!(
        error(&task),
        "node \"node1\" has ceph 19.2.3 squid but the cluster runs 18.2.7 reef; upgrade the \
         packages first"
    );
}

/// 풀 만들기: Ceph 풀을 만들고(호스트 수는 `osd tree`) Orbivisor RBD 풀(사용자 `orbivisor`, 관리 conf)로 등록한다.
/// 같은 이름의 Orbivisor 풀이 있으면 Ceph를 건드리기 전에 실패한다.
#[tokio::test]
async fn creating_a_pool_registers_an_rbd_storage_pool() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.fake.reply(
        "ceph --connect-timeout 10 osd pool ls --format json",
        CmdOutput::ok(r#"[".mgr"]"#),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 osd tree",
        CmdOutput::ok(OSD_TREE),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 osd pool ls detail",
        CmdOutput::ok(r#"[{"pool_name":".mgr","size":3},{"pool_name":"vmpool","size":2}]"#),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 pg ls-by-pool vmpool",
        CmdOutput::ok(r#"{"pg_ready":true,"pg_stats":[{"pgid":"2.0","state":"active+clean"}]}"#),
    );
    let id = c.create(c.ready()).await;
    let op = |name: &str| TaskOp::CephPoolCreate {
        name: name.into(),
        pool: "vmpool".into(),
        size: 2,
        policy: None,
    };
    let task = c.run(op("vmpool"), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let pool = c
        .env
        .cluster
        .get_by_name::<StoragePoolSpec>("vmpool")
        .unwrap()
        .unwrap();
    assert_eq!(
        pool.spec.backend,
        PoolBackend::Rbd {
            pool: "vmpool".into(),
            namespace: None,
            user: Some("orbivisor".into()),
            conf: Some(h.path("etc/orbivisor/ceph/ceph.conf").display().to_string()),
        }
    );
    assert!(pool.spec.shared && pool.spec.nodes.is_empty());
    assert_eq!(
        h.count("ceph --connect-timeout 10 osd pool create vmpool"),
        1
    );
    // 호스트 둘(osd-tree.json) → .mgr을 2로 낮춘다.
    assert_eq!(
        h.count("ceph --connect-timeout 10 osd pool set .mgr size 2"),
        1
    );
    assert_eq!(h.count("rbd pool init vmpool"), 1);
    // Ceph 풀에 등록할 Orbivisor 풀 이름을 표시로 단다.
    assert_eq!(
        h.count(
            "ceph --connect-timeout 10 osd pool application set vmpool rbd orbivisor-pool vmpool"
        ),
        1
    );

    // 같은 이름의 Orbivisor 풀이 이미 있다.
    let before = h.fake.calls().len();
    let task = c.run(op("vmpool"), id).await;
    assert_eq!(error(&task), "storage pool \"vmpool\" already exists");
    assert_eq!(h.fake.calls().len(), before);
}

/// 클라이언트 꾸러미: 빠진 것만 깐다.
#[tokio::test]
async fn installing_client_packages() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.fake.reply(
        "dpkg-query",
        CmdOutput::ok("ceph-common install ok installed\n"),
    );
    h.fake.reply("ceph --version", CmdOutput::ok(VERSION));
    let id = c.create(c.ready()).await;
    let task = c.run(TaskOp::CephClientInstall, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(
        h.count("apt-get install -y -q -o DPkg::Lock::Timeout=600 qemu-block-extra"),
        1
    );
}

/// Ceph 단계가 없는 노드(위트니스 등)는 Ceph Task를 하지 못한다.
#[tokio::test]
async fn a_node_without_ceph_cannot_run_ceph_tasks() {
    let c = Ceph::start().await;
    let id = c.create(CephStatus::default()).await;
    let mut env = c.env;
    env.stop_runner().await;
    env.start_runner().await;
    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::CephInit,
            target: id,
            node: env.node,
        },
    );
    task.name = task.id.to_string();
    env.cluster.create(&task).await.unwrap();
    let task = c.admin.wait_task(&json!({ "id": task.id })).await;
    assert_eq!(error(&task), "this node cannot run Ceph tasks");
}

/// 에이전트: 리소스가 생기면(mon이 있을 때) 비위트니스 노드에 클라이언트 설정을 쓰고, 위트니스에는 쓰지 않는다.
/// 내용이 같으면 다시 쓰지 않고, Orbivisor가 쓰지 않은 `/etc/ceph/ceph.conf`는 그대로 둔다.
#[tokio::test]
async fn the_agent_writes_client_configs() {
    let c = Ceph::start().await;
    let h = &c.host;
    // 위트니스 노드와 그 노드의 에이전트
    let mut witness = Resource::new(
        "witness1",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.2:0".into(),
            maintenance: false,
            witness: true,
            roles: None,
            gpu: None,
        },
    );
    witness.status = NodeStatus {
        online: true,
        ..NodeStatus::default()
    };
    c.env.cluster.create(&witness).await.unwrap();
    let w = Host::new();
    let witness_agent = CephAgent::spawn(c.env.cluster.clone(), witness.id, w.host.clone());

    // 이 노드는 mgr 노드이고 /etc/ceph/ceph.conf는 남의 것이다.
    std::fs::create_dir_all(h.path("etc/ceph")).unwrap();
    std::fs::write(h.path("etc/ceph/ceph.conf"), "[global]\nfsid = x\n").unwrap();
    let agent = CephAgent::spawn(c.env.cluster.clone(), c.env.node, h.host.clone());
    // mon이 없으면 쓰지 않는다.
    let id = c.create(CephStatus::default()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!h.path("etc/orbivisor/ceph").exists());

    let mut status = c.ready();
    status.mgrs.push(c.env.node);
    c.env
        .cluster
        .update_status::<CephSpec>(id, &status)
        .await
        .unwrap();
    let client = h.path("etc/orbivisor/ceph/ceph.conf");
    wait_file(
        &client,
        "mon_host = [v2:127.0.0.9:3300,v1:127.0.0.9:6789]\n",
    )
    .await;
    assert_eq!(
        h.read("etc/orbivisor/ceph/ceph.client.orbivisor.keyring"),
        "[client.orbivisor]\n\tkey = AQclient\n"
    );
    let written = std::fs::metadata(&client).unwrap().modified().unwrap();

    // 클라이언트 설정이 바뀌지 않는 변경(판)
    status.release = Some("19.2.4 squid".into());
    c.env
        .cluster
        .update_status::<CephSpec>(id, &status)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        std::fs::metadata(&client).unwrap().modified().unwrap(),
        written
    );
    assert_eq!(h.read("etc/ceph/ceph.conf"), "[global]\nfsid = x\n");
    assert!(!w.path("etc/orbivisor/ceph").exists());
    agent.shutdown().await;
    witness_agent.shutdown().await;
}

/// 끝난 Ceph Task는 자기가 잡은 자리(`pending`)를 놓는다(성공·실패 모두). 다른 Task의 자리는 그대로 둔다.
#[tokio::test]
async fn a_finished_task_releases_its_pending_slot() {
    async fn hold(c: &Ceph, id: Uuid, task: Uuid) {
        let mut status = c.ready();
        status.pending = Some(CephPending {
            op: TaskOp::CephMgrAdd,
            node: c.env.node,
            task,
        });
        c.env
            .cluster
            .update_status::<CephSpec>(id, &status)
            .await
            .unwrap();
    }
    let c = Ceph::start().await;
    c.host.installed();
    let id = c.create(c.ready()).await;
    for ok in [true, false] {
        if !ok {
            c.host.fake.reply(
                "systemctl enable --now ceph-mgr",
                CmdOutput::fail(1, "Failed to start\n"),
            );
        }
        let mut task: Task = Resource::new(
            "",
            TaskSpec {
                op: TaskOp::CephMgrAdd,
                target: id,
                node: c.env.node,
            },
        );
        task.name = task.id.to_string();
        hold(&c, id, task.id).await;
        c.env.cluster.create(&task).await.unwrap();
        let done = c.admin.wait_task(&json!({ "id": task.id })).await;
        assert_eq!(
            state(&done),
            if ok { "succeeded" } else { "failed" },
            "{done}"
        );
        assert_eq!(c.ceph().pending, None);
    }
    // 남의 자리
    let other = Uuid::now_v7();
    hold(&c, id, other).await;
    let task = c.run(TaskOp::CephMgrAdd, id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert_eq!(c.ceph().pending.map(|p| p.task), Some(other));
}

/// 계획 130-2 OSD 빼기: out → `safe-to-destroy`가 될 때까지 기다림 → 유닛 멈춤 → purge → (zap) 그 OSD의 LV 지우기.
/// 이 노드에 OSD가 남지 않으면 `osd_nodes`에서 뺀다. 이 노드가 mon이라 관리 일은 직접 한다.
#[tokio::test]
async fn removing_an_osd() {
    let c = Ceph::start().await;
    let h = &c.host;
    let volumes =
        std::fs::read("../orbivisor-driver/src/ceph/fixtures/ceph-volume-list.json").unwrap();
    h.fake.reply(
        "ceph --connect-timeout 10 osd safe-to-destroy 0",
        CmdOutput::fail(
            16,
            "Error EBUSY: OSD(s) 0 have 3 pgs currently mapped to them.\n",
        ),
    );
    h.fake.reply_seq(
        "ceph-volume lvm list --format json",
        vec![CmdOutput::ok(volumes), CmdOutput::ok("{}")],
    );
    let mut ready = c.ready();
    ready.mons = vec![mon(c.env.node, "node1", "127.0.0.1")];
    ready.osd_nodes = vec![c.env.node];
    let id = c.create(ready).await;
    let created = Instant::now();
    let run = c.run(TaskOp::CephOsdRemove { id: 0, zap: true }, id);
    // 데이터가 옮겨지는 동안 기다린다.
    let wait = async {
        while h.count("ceph --connect-timeout 10 osd safe-to-destroy 0") < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(h.count("systemctl disable --now ceph-osd@0"), 0);
        h.fake.reply(
            "ceph --connect-timeout 10 osd safe-to-destroy 0",
            CmdOutput::ok("OSD(s) 0 are safe to destroy without reducing data durability.\n"),
        );
    };
    let (task, ()) = tokio::join!(run, wait);
    assert_eq!(state(&task), "succeeded", "{task}");
    assert!(created.elapsed() < WAIT);
    let calls: Vec<String> = h
        .fake
        .calls()
        .into_iter()
        .filter(|c| {
            c.starts_with("ceph --connect-timeout 10 osd")
                || c.starts_with("systemctl")
                || c.starts_with("ceph-volume lvm zap")
        })
        .collect();
    let mut want = vec!["ceph --connect-timeout 10 osd out 0".to_string()];
    let checks = calls
        .iter()
        .filter(|c| c.contains("safe-to-destroy"))
        .count();
    want.extend((0..checks).map(|_| "ceph --connect-timeout 10 osd safe-to-destroy 0".to_string()));
    want.extend([
        "systemctl disable --now ceph-osd@0".to_string(),
        "ceph --connect-timeout 10 osd purge 0 --yes-i-really-mean-it".to_string(),
        "ceph-volume lvm zap --destroy --osd-id 0 --osd-fsid 0851efa7-c274-4d7d-a734-b3a881914253"
            .to_string(),
    ]);
    assert_eq!(calls, want);
    assert!(c.ceph().osd_nodes.is_empty());

    // 다시 해도(이미 없는 OSD) 성공한다.
    h.fake.reply(
        "ceph --connect-timeout 10 osd out 0",
        CmdOutput::fail(2, "Error ENOENT: osd.0 does not exist\n"),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 osd purge 0",
        CmdOutput::fail(2, "Error ENOENT: osd.0 does not exist\n"),
    );
    let task = c.run(TaskOp::CephOsdRemove { id: 0, zap: true }, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
}

/// 계획 130-2 mon·mgr 빼기: mon은 `ok-to-rm`을 보고 monmap과 Raft에서 뺀 뒤 유닛을 멈추고 저장소를 옮긴다. mgr은 유닛을
/// 멈추고 키를 지우고 Raft에서 뺀다. 둘 다 빠지면 admin 키링을 지운다. `ok-to-rm`이 거절하면 아무것도 바꾸지 않는다.
#[tokio::test]
async fn removing_a_monitor_and_a_manager() {
    let c = Ceph::start().await;
    let h = &c.host;
    let me = c.env.node;
    let mut ready = c.ready();
    ready.mons.push(mon(me, "node1", "127.0.0.1"));
    ready.mgrs.push(me);
    let id = c.create(ready).await;
    std::fs::create_dir_all(h.path("var/lib/ceph/mon/ceph-node1")).unwrap();
    std::fs::create_dir_all(h.path("etc/ceph")).unwrap();
    std::fs::write(h.path("etc/ceph/ceph.client.admin.keyring"), "x").unwrap();

    h.fake.reply(
        "ceph --connect-timeout 10 mon ok-to-rm node1",
        CmdOutput::fail(16, "Error EBUSY: removing mon.node1 would break quorum\n"),
    );
    let task = c.run(TaskOp::CephMonRemove, id).await;
    assert_eq!(
        error(&task),
        "cannot remove monitor node1: removing mon.node1 would break quorum"
    );
    assert_eq!(c.ceph().mons.len(), 2);
    assert_eq!(h.count("ceph --connect-timeout 10 mon remove"), 0);

    h.fake.reply(
        "ceph --connect-timeout 10 mon ok-to-rm node1",
        CmdOutput::ok("quorum should be preserved\n"),
    );
    let task = c.run(TaskOp::CephMonRemove, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count("ceph --connect-timeout 10 mon remove node1"), 1);
    assert_eq!(h.count("systemctl disable --now ceph-mon@node1"), 1);
    assert!(!c.ceph().mons.iter().any(|m| m.node == me));
    assert!(!h.path("var/lib/ceph/mon/ceph-node1").exists());
    // mgr이 남아 admin 키링은 그대로다.
    assert!(h.path("etc/ceph/ceph.client.admin.keyring").exists());

    let task = c.run(TaskOp::CephMgrRemove, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count("systemctl disable --now ceph-mgr@node1"), 1);
    assert_eq!(h.count("ceph --connect-timeout 10 auth del mgr.node1"), 1);
    assert_eq!(c.ceph().mgrs, vec![Uuid::nil()]);
    assert!(!h.path("etc/ceph/ceph.client.admin.keyring").exists());
}

/// 계획 130-3 차례 재시작(이 노드 하나가 mon·mgr·OSD 노드): 꾸러미를 한 번 올리고 mon → mgr → (noout 걸고) OSD 차례로 다시
/// 켜고 noout을 푼다. 유지보수로 Orbivisor가 건 noout은 풀지 않는다. 끝나면 판을 적는다.
#[tokio::test]
async fn rolling_restart_goes_daemon_by_daemon() {
    let c = Ceph::start().await;
    let h = &c.host;
    let me = c.env.node;
    let fixture = |name: &str| {
        std::fs::read(format!("../orbivisor-driver/src/ceph/fixtures/{name}")).unwrap()
    };
    for (cmd, file) in [
        ("status", "status-ok.json"),
        ("mgr dump", "mgr-dump.json"),
        ("osd tree", "osd-tree.json"),
        ("osd df", "osd-df.json"),
        ("df", "df.json"),
        ("osd metadata", "osd-metadata.json"),
        ("osd pool ls detail", "pool-ls-detail.json"),
    ] {
        h.fake.reply(
            &format!("ceph --connect-timeout 10 {cmd}"),
            CmdOutput::ok(fixture(file)),
        );
    }
    h.fake.reply(
        "ceph --connect-timeout 10 quorum_status",
        CmdOutput::ok(
            r#"{"quorum_names":["node1"],"monmap":{"mons":[{"name":"node1","public_addrs":{"addrvec":[{"type":"v2","addr":"127.0.0.1:3300"}]}}]}}"#,
        ),
    );
    h.fake.reply(
        "ceph-volume lvm list --format json",
        CmdOutput::ok(fixture("ceph-volume-list.json")),
    );
    h.fake.reply(
        &format!(
            "ceph --conf {} --id orbivisor --connect-timeout 10 osd tree",
            h.path("etc/orbivisor/ceph/ceph.conf").display()
        ),
        CmdOutput::ok(OSD_TREE),
    );
    h.fake.reply(
        "ceph --version",
        CmdOutput::ok("ceph version 19.2.7 (0000) squid (stable)\n"),
    );
    let mut ready = c.ready();
    ready.mons = vec![mon(me, "node1", "127.0.0.1")];
    ready.mgrs = vec![me];
    ready.osd_nodes = vec![me];
    let id = c.create(ready.clone()).await;
    let task = c
        .run(TaskOp::CephRollingRestart { upgrade: true }, id)
        .await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let steps = |calls: Vec<String>| -> Vec<String> {
        calls
            .into_iter()
            .filter(|c| {
                c.starts_with("systemctl restart")
                    || c.contains("noout")
                    || c.starts_with("apt-get install")
            })
            .collect()
    };
    assert_eq!(
        steps(h.fake.calls()),
        [
            "apt-get install -y -q --only-upgrade ceph-mon ceph-mgr ceph-osd ceph-volume ceph-common",
            "systemctl restart ceph-mon@node1",
            "systemctl restart ceph-mgr@node1",
            "ceph --connect-timeout 10 osd set-group noout node1",
            "systemctl restart ceph-osd@0",
            "ceph --connect-timeout 10 osd unset-group noout node1",
        ]
    );
    assert_eq!(c.ceph().release.as_deref(), Some("19.2.7 squid"));

    // 유지보수로 건 noout은 그대로 둔다.
    let mut kept = ready;
    kept.noout = vec![CephNoout {
        node: me,
        host: "node1".into(),
    }];
    let before = h.count("ceph --connect-timeout 10 osd unset-group");
    c.env
        .cluster
        .update_status::<CephSpec>(id, &kept)
        .await
        .unwrap();
    let task = c
        .run(TaskOp::CephRollingRestart { upgrade: false }, id)
        .await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count("ceph --connect-timeout 10 osd unset-group"), before);
}

/// 계획 131-3 키 교체: 새 세대 키를 Raft에 적고 `ceph auth import`(키는 0600 임시 파일 — 명령 줄에 없음)로 넣은 뒤 에이전트가
/// 키링에 쓰고 세대를 알리면 지금 키로 바꾸고 관리 RBD 풀의 사용자를 새 이름으로 한다. 옛 키 지우기는 옛 이름으로 붙은 mon
/// 세션이 있으면 실패하고, 없으면 `ceph auth del` 뒤 Raft에서 뺀다.
#[tokio::test]
async fn rotating_the_client_key_switches_pools_and_revoke_waits_for_sessions() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.fake.reply(
        "ceph --connect-timeout 10 osd pool ls --format json",
        CmdOutput::ok(r#"[".mgr"]"#),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 osd tree",
        CmdOutput::ok(OSD_TREE),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 osd pool ls detail",
        CmdOutput::ok(r#"[{"pool_name":".mgr","size":3},{"pool_name":"vmpool","size":2}]"#),
    );
    h.fake.reply(
        "ceph --connect-timeout 10 pg ls-by-pool vmpool",
        CmdOutput::ok(r#"{"pg_ready":true,"pg_stats":[{"pgid":"2.0","state":"active+clean"}]}"#),
    );
    let id = c.create(c.ready()).await;
    let task = c
        .run(
            TaskOp::CephPoolCreate {
                name: "vmpool".into(),
                pool: "vmpool".into(),
                size: 2,
                policy: None,
            },
            id,
        )
        .await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let agent = CephAgent::spawn(c.env.cluster.clone(), c.env.node, h.host.clone());
    let keyring = h.path("etc/orbivisor/ceph/ceph.client.orbivisor.keyring");
    wait_file(&keyring, "[client.orbivisor]").await;

    let task = c.run(TaskOp::CephKeyRotate { generation: 1 }, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let ceph = c
        .env
        .cluster
        .get_by_name::<CephSpec>(CEPH_NAME)
        .unwrap()
        .unwrap();
    let keys = &ceph.spec.keys;
    assert_eq!(keys.client_gen, 1);
    assert!(keys.client_next.is_none());
    assert_eq!(keys.client_old.len(), 1);
    assert_eq!(keys.client_old[0].generation, 0);
    assert_eq!(keys.client_old[0].key, "AQclient");
    assert_ne!(keys.client, "AQclient");
    let imports: Vec<String> = h
        .fake
        .calls()
        .into_iter()
        .filter(|l| l.contains("auth import"))
        .collect();
    assert_eq!(imports.len(), 1, "{imports:?}");
    let tmp = h.path("var/lib/ceph/tmp/opl-client-key.keyring");
    assert!(
        imports[0].ends_with(&format!("auth import -i {}", tmp.display())),
        "{imports:?}"
    );
    assert!(!imports[0].contains(&keys.client));
    assert!(!tmp.exists());
    let node = c.env.cluster.get::<NodeSpec>(c.env.node).unwrap().unwrap();
    assert_eq!(node.status.ceph_key_gen, Some(1));
    let text = wait_file(&keyring, "[client.orbivisor-1]").await;
    assert!(
        text.contains("[client.orbivisor]\n\tkey = AQclient\n"),
        "{text}"
    );
    let pool = c
        .env
        .cluster
        .get_by_name::<StoragePoolSpec>("vmpool")
        .unwrap()
        .unwrap();
    let PoolBackend::Rbd { user, .. } = &pool.spec.backend else {
        panic!("{:?}", pool.spec.backend);
    };
    assert_eq!(user.as_deref(), Some("orbivisor-1"));
    // 다시 해도 같다(이미 그 세대).
    let task = c.run(TaskOp::CephKeyRotate { generation: 1 }, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count("ceph --connect-timeout 10 auth import"), 1);

    // 옛 이름으로 붙은 세션이 있으면 지우지 않는다.
    h.fake.reply(
        "ceph --connect-timeout 10 tell mon.node0 sessions",
        CmdOutput::ok(
            r#"[{"entity_name":"client.orbivisor","addrs":{"addrvec":[{"addr":"10.0.0.5:0"}]}}]"#,
        ),
    );
    let task = c.run(TaskOp::CephKeyRevoke { force: false }, id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert!(
        error(&task).contains("client.orbivisor (10.0.0.5:0)"),
        "{task}"
    );
    assert_eq!(h.count("ceph --connect-timeout 10 auth del"), 0);
    // 세션이 없으면 지운다.
    h.fake.reply(
        "ceph --connect-timeout 10 tell mon.node0 sessions",
        CmdOutput::ok("[]"),
    );
    let task = c.run(TaskOp::CephKeyRevoke { force: false }, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(
        h.count("ceph --connect-timeout 10 auth del client.orbivisor"),
        1
    );
    let ceph = c
        .env
        .cluster
        .get_by_name::<CephSpec>(CEPH_NAME)
        .unwrap()
        .unwrap();
    assert!(ceph.spec.keys.client_old.is_empty());
    // 에이전트가 옛 키를 키링에서 뺀다.
    let deadline = Instant::now() + WAIT;
    while std::fs::read_to_string(&keyring)
        .unwrap()
        .contains("AQclient")
    {
        assert!(
            Instant::now() < deadline,
            "the old key stays in the keyring"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent.shutdown().await;
}

const C: &str = "ceph --connect-timeout 10 ";

/// 파일 시스템을 만들 수 있는 클러스터: 풀은 `.mgr`과 RBD 풀 `vms`뿐이고, 만들면 다 된다.
fn fresh_fs(h: &Host) {
    h.installed();
    for (args, out) in [
        ("fs ls", "[]"),
        (
            "osd pool ls detail",
            r#"[{"pool_name":".mgr","size":2,"application_metadata":{"mgr":{}}},
                {"pool_name":"vms","size":2,"application_metadata":{"rbd":{}}}]"#,
        ),
        (
            "pg ls-by-pool",
            r#"{"pg_ready":true,"pg_stats":[{"pgid":"2.0","state":"active+clean"}]}"#,
        ),
        (
            "fs status",
            r#"{"clients":[{"clients":0,"fs":"files"}],"mdsmap":[{"rank":0,"name":"node1","state":"active"}],"pools":[]}"#,
        ),
    ] {
        h.fake.reply(&format!("{C}{args}"), CmdOutput::ok(out));
    }
    h.fake
        .reply(&format!("{C}osd tree"), CmdOutput::ok(OSD_TREE));
}

fn fs_create(mds: Vec<Uuid>) -> TaskOp {
    TaskOp::CephFsCreate {
        name: "files".into(),
        size: 2,
        policy: Default::default(),
        mds,
    }
}

/// 관리 RBD 풀 `vms`의 디스크 하나를 쓰는, 이 노드에서 `phase`인 VM(풀이 없으면 만든다)
async fn rbd_vm(c: &Ceph, name: &str, phase: VmPhase) -> Vm {
    let cluster = &c.env.cluster;
    if cluster
        .get_by_name::<StoragePoolSpec>("vms")
        .unwrap()
        .is_none()
    {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": {"kind": "rbd", "pool": "vms", "user": "orbivisor",
                        "conf": c.host.path("etc/orbivisor/ceph/ceph.conf")}, "shared": true,
        }))
        .unwrap();
        cluster.create(&Resource::new("vms", spec)).await.unwrap();
    }
    let disk = format!("{name}-disk");
    let volume: VolumeSpec = serde_json::from_value(serde_json::json!({
        "pool": "vms", "format": "raw", "size_bytes": 1 << 20,
    }))
    .unwrap();
    cluster.create(&Resource::new(&disk, volume)).await.unwrap();
    let mut vm = Vm::new(
        name,
        serde_json::from_value(serde_json::json!({
            "cpu": {"cores": 1}, "memory_mib": 512, "machine": "q35", "disks": [{"volume": disk, "bus": "virtio-blk"}],
        }))
        .unwrap(),
    );
    vm.status.phase = phase;
    vm.status.node = Some(c.env.node);
    vm.status.started_at = Some(1);
    cluster.create(&vm).await.unwrap();
    vm
}

/// MDS 더하기·빼기(계획 194): 꾸러미를 확인하고 키링과 유닛을 만들어 `mds`에 더한다. mon·mgr이 아닌 노드에는 admin 키링이 남지
/// 않는다(실패해도).
#[tokio::test]
async fn adding_and_removing_an_mds() {
    let c = Ceph::start().await;
    let h = &c.host;
    h.installed();
    let id = c.create(c.ready()).await;
    h.fake.reply(
        &format!("{C}auth get-or-create mds.node1"),
        CmdOutput::fail(13, "Error EACCES: access denied"),
    );
    let task = c.run(TaskOp::CephMdsAdd, id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert!(c.ceph().mds.is_empty());
    assert!(!h.path("etc/ceph/ceph.client.admin.keyring").exists());

    h.fake.reply(
        &format!("{C}auth get-or-create mds.node1"),
        CmdOutput::default(),
    );
    let task = c.run(TaskOp::CephMdsAdd, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(c.ceph().mds, [c.env.node]);
    assert_eq!(h.count("systemctl enable --now ceph-mds@node1"), 1);
    let queried = h.fake.calls().into_iter().any(|l| {
        (l.starts_with("dpkg-query") || l.starts_with("apt-get")) && l.contains("ceph-mds")
    });
    assert!(queried, "{:?}", h.fake.calls());
    assert!(!h.path("etc/ceph/ceph.client.admin.keyring").exists());

    // 이어받을 MDS가 살아 있지 않으면 빼지 않는다.
    let ask = format!("{C}mds ok-to-stop node1");
    h.fake.reply(
        &ask,
        CmdOutput::fail(16, "Error EBUSY: insufficent standby MDS daemons"),
    );
    let task = c.run(TaskOp::CephMdsRemove, id).await;
    assert!(error(&task).contains("insufficent standby"), "{task}");
    assert_eq!(h.count("systemctl disable --now ceph-mds@node1"), 0);
    assert_eq!(c.ceph().mds, [c.env.node]);
    assert!(!h.path("etc/ceph/ceph.client.admin.keyring").exists());
    h.fake.reply(&ask, CmdOutput::default());
    let task = c.run(TaskOp::CephMdsRemove, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert!(c.ceph().mds.is_empty());
    assert_eq!(h.count("systemctl disable --now ceph-mds@node1"), 1);
    assert_eq!(h.count(&format!("{C}auth del mds.node1")), 1);
    assert!(!h.path("etc/ceph/ceph.client.admin.keyring").exists());
}

/// 파일 시스템 만들기(계획 194): MDS → RBD 키 권한 좁히기 → 풀 → `fs new` → 마운트 키 → 등록. 키는 명령 줄과 Task 오류에 없다.
#[tokio::test]
async fn creating_a_file_system_registers_a_cephfs_pool() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    let id = c.create(c.ready()).await;
    let running = rbd_vm(&c, "web", VmPhase::Running).await;
    rbd_vm(&c, "off", VmPhase::Stopped).await;
    let task = c.run(fs_create(vec![c.env.node]), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let status = c.ceph();
    assert_eq!(status.fs.as_deref(), Some("files"));
    assert_eq!(status.mds, [c.env.node]);
    let calls = h.fake.calls();
    let at = |args: &str| {
        let want = format!("{C}{args}");
        let found: Vec<usize> = (0..calls.len())
            .filter(|i| calls[*i].starts_with(&want))
            .collect();
        assert_eq!(found.len(), 1, "{args}: {calls:?}");
        found[0]
    };
    // 좁히기 전부터 관리 RBD 풀의 디스크로 켜져 있던 VM만 적는다.
    assert_eq!(status.wide, CephWideVm::of(&running));
    let order = [
        at("auth get-or-create mds.node1"),
        at(
            "auth caps client.orbivisor mon profile rbd osd profile rbd pool=vms \
            mgr profile rbd pool=vms",
        ),
        at("osd pool create files-meta"),
        at("osd pool create files-data"),
        at("osd pool set files-data bulk true"),
        at("fs new files files-meta files-data"),
        at("auth import"),
    ];
    assert!(order.is_sorted(), "{order:?} {calls:?}");
    let cluster = &c.env.cluster;
    let ceph = cluster.get_by_name::<CephSpec>(CEPH_NAME).unwrap().unwrap();
    let key = ceph.spec.keys.fs.unwrap().key;
    assert!(!key.is_empty());
    assert!(!calls.iter().any(|l| l.contains(&key)));
    let pool = cluster
        .get_by_name::<StoragePoolSpec>("files")
        .unwrap()
        .unwrap();
    assert!(pool.spec.shared);
    assert_eq!(
        pool.spec.backend,
        PoolBackend::Cephfs {
            fs: "files".into(),
            path: None,
            user: Some("orbivisor-fs".into()),
            conf: Some(h.path("etc/orbivisor/ceph/ceph.conf").display().to_string()),
        }
    );
    // 다시 부르면 이미 있다.
    let task = c.run(fs_create(vec![]), id).await;
    assert_eq!(error(&task), "storage pool \"files\" already exists");
}

/// RBD 키의 권한을 좁히지 못하면 파일 시스템을 만들지 않는다. 좁히기 전에 이름이 겹치면 아무것도 바꾸지 않는다.
#[tokio::test]
async fn a_file_system_is_not_made_when_the_rbd_key_cannot_be_narrowed() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    let id = c.create(c.ready()).await;
    h.fake.reply(
        &format!("{C}auth caps"),
        CmdOutput::fail(13, "Error EACCES: access denied"),
    );
    let task = c.run(fs_create(vec![]), id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert!(
        error(&task).starts_with("cannot narrow the RBD client key to its pools"),
        "{task}"
    );
    assert_eq!(h.count(&format!("{C}osd pool create")), 0);
    assert_eq!(h.count(&format!("{C}fs new")), 0);

    // `fs new`에서 멈춘 뒤 다시 하면 풀을 다시 만들지 않고 이어서 한다.
    h.fake.reply(&format!("{C}auth caps"), CmdOutput::default());
    h.fake.reply(
        &format!("{C}fs new"),
        CmdOutput::fail(22, "Error EINVAL: pool already in use"),
    );
    let task = c.run(fs_create(vec![]), id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert_eq!(h.count(&format!("{C}osd pool create")), 2);
    let ceph = c.env.cluster.get_by_name::<CephSpec>(CEPH_NAME);
    assert!(ceph.unwrap().unwrap().spec.keys.fs.is_none());
    h.fake.reply(
        &format!("{C}osd pool ls detail"),
        CmdOutput::ok(
            r#"[{"pool_name":"vms","size":2,"application_metadata":{"rbd":{}}},
                {"pool_name":"files-meta","size":2,"application_metadata":{}},
                {"pool_name":"files-data","size":2,"application_metadata":{}}]"#,
        ),
    );
    h.fake.reply(&format!("{C}fs new"), CmdOutput::default());
    let task = c.run(fs_create(vec![]), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count(&format!("{C}osd pool create")), 2);
    // 아직 용도 표시가 없는 새 풀에 RBD 키의 권한을 주지 않는다.
    let given = h
        .fake
        .calls()
        .into_iter()
        .filter(|l| l.contains("auth caps"));
    assert!(given.clone().count() > 1);
    assert!(!given.clone().any(|l| l.contains("files-")));

    // 남의 풀과 이름이 겹친다: 권한도 상태도 바꾸지 않는다.
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    h.fake.reply(
        &format!("{C}osd pool ls detail"),
        CmdOutput::ok(r#"[{"pool_name":"files-data","size":2,"application_metadata":{"rbd":{}}}]"#),
    );
    let id = c.create(c.ready()).await;
    let task = c.run(fs_create(vec![]), id).await;
    assert!(error(&task).contains("already exists for rbd"), "{task}");
    assert_eq!(h.count(&format!("{C}auth caps")), 0);
    assert_eq!(c.ceph().fs, None);
}

/// 파일 시스템까지 만들고 멈췄으면 다른 이름으로 하나 더 만들지 않는다. 만들기 전에 멈췄으면 이름을 바꿀 수 있다.
#[tokio::test]
async fn an_unfinished_file_system_keeps_its_name() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    let mut ready = c.ready();
    ready.fs = Some("old".into());
    let id = c.create(ready).await;
    h.fake.reply(
        &format!("{C}fs ls"),
        CmdOutput::ok(r#"[{"name":"old","metadata_pool":"old-meta","data_pools":["old-data"]}]"#),
    );
    let task = c.run(fs_create(vec![]), id).await;
    assert!(
        error(&task).contains("\"old\" was made but not finished"),
        "{task}"
    );
    assert_eq!(h.count(&format!("{C}auth caps")), 0);
    assert_eq!(c.ceph().fs.as_deref(), Some("old"));
    h.fake.reply(&format!("{C}fs ls"), CmdOutput::ok("[]"));
    let task = c.run(fs_create(vec![]), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(c.ceph().fs.as_deref(), Some("files"));
}

/// 권한을 좁힐 때 옮기는 중이던 VM은 받는 QEMU가 이미 붙었을 수 있어, 끝나기 전에는 파일 시스템을 만들지 않는다. 켜는 중인 VM은
/// 기다림 한도까지만 기다린다.
#[tokio::test]
async fn vms_that_move_while_the_key_is_narrowed_are_counted() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    let id = c.create(c.ready()).await;
    let mut web = rbd_vm(&c, "web", VmPhase::Migrating).await;
    rbd_vm(&c, "loop", VmPhase::Starting).await;
    let task = c.run(fs_create(vec![]), id).await;
    assert!(
        error(&task).contains("VM \"web\" is still moving"),
        "{task}"
    );
    assert_eq!(h.count(&format!("{C}osd pool create")), 0);

    web.status.phase = VmPhase::Running;
    web.status.node = Some(Uuid::now_v7());
    c.env
        .cluster
        .update_status::<VmSpec>(web.id, &web.status)
        .await
        .unwrap();
    let task = c.run(fs_create(vec![]), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert!(c.ceph().wide.contains(&CephWideVm::of(&web)[0]));
}

/// 파일 시스템이 있는 클러스터에서 만든 RBD 풀은 키 권한에 더해진 뒤에 등록되고, 바꾼 키도 풀마다의 권한으로 들어간다.
#[tokio::test]
async fn new_rbd_pools_are_added_to_the_narrow_key() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    h.fake.reply(
        &format!("{C}osd pool ls --format json"),
        CmdOutput::ok(r#"[".mgr","vms"]"#),
    );
    let mut ready = c.ready();
    ready.fs = Some("files".into());
    let id = c.create(ready).await;
    let op = TaskOp::CephPoolCreate {
        name: "vmpool".into(),
        pool: "vmpool".into(),
        size: 2,
        policy: None,
    };
    let task = c.run(op, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let pools = "profile rbd pool=vmpool, profile rbd pool=vms";
    assert_eq!(
        h.count(&format!(
            "{C}auth caps client.orbivisor mon profile rbd osd {pools} mgr {pools}"
        )),
        1,
        "{:?}",
        h.fake.calls()
    );
}

/// 파일 시스템 키가 있는 Ceph(지금 세대 0)
async fn with_fs_key(c: &Ceph, status: CephStatus) -> Uuid {
    let id = c.create(status).await;
    let ceph = c.env.cluster.get_by_name::<CephSpec>(CEPH_NAME);
    let ceph = ceph.unwrap().unwrap();
    let mut spec = ceph.spec.clone();
    spec.keys.fs = Some(orbivisor_types::ceph::CephFsKeys {
        key: "AQfs".into(),
        ..Default::default()
    });
    let labels = ceph.labels.clone();
    c.env
        .cluster
        .update_spec(ceph.id, Some(ceph.revision), labels, &spec)
        .await
        .unwrap();
    id
}

fn fs_pool() -> orbivisor_types::storage::StoragePool {
    let spec = serde_json::from_value(serde_json::json!({
        "backend": {"kind": "cephfs", "fs": "files", "user": "orbivisor-fs"}, "shared": true,
    }))
    .unwrap();
    Resource::new("files", spec)
}

async fn update_spec(c: &Ceph, id: Uuid, change: impl FnOnce(&mut CephSpec)) {
    let ceph = c.env.cluster.get::<CephSpec>(id).unwrap().unwrap();
    let mut spec = ceph.spec;
    change(&mut spec);
    let write = c.env.cluster.update_spec(id, None, ceph.labels, &spec);
    write.await.unwrap();
}

/// 차례 재시작(계획 194): MDS는 뒤쪽이고, 한 노드가 다시 standby가 되어야 끝난다. 꾸러미에 `ceph-mds`가 든다.
#[tokio::test]
async fn rolling_restart_ends_with_the_metadata_servers() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    h.fake.reply(
        &format!("{C}quorum_status"),
        CmdOutput::ok(r#"{"quorum_names":["node1"],"monmap":{"mons":[{"name":"node1","public_addrs":{"addrvec":[{"type":"v2","addr":"127.0.0.1:3300"}]}}]}}"#),
    );
    for (cmd, file) in [
        ("status", "status-ok.json"),
        ("mgr dump", "mgr-dump.json"),
        ("osd df", "osd-df.json"),
        ("df", "df.json"),
        ("osd metadata", "osd-metadata.json"),
    ] {
        let out = std::fs::read(format!("../orbivisor-driver/src/ceph/fixtures/{file}")).unwrap();
        h.fake.reply(&format!("{C}{cmd}"), CmdOutput::ok(out));
    }
    let me = c.env.node;
    let mut ready = c.ready();
    ready.mons = vec![mon(me, "node1", "127.0.0.1")];
    ready.mgrs = vec![me];
    ready.mds = vec![me];
    ready.rgw = vec![me];
    ready.fs = Some("files".into());
    let id = with_fs_key(&c, ready).await;
    // 게이트웨이(계획 195)는 MDS보다도 뒤다.
    let on = update_spec(&c, id, |spec| spec.s3 = Some(s3()));
    on.await;
    let rgw = h.path("var/lib/ceph/radosgw/ceph-rgw.node1");
    std::fs::create_dir_all(&rgw).unwrap();
    std::fs::write(rgw.join("keyring"), "k").unwrap();
    let task = c
        .run(TaskOp::CephRollingRestart { upgrade: true }, id)
        .await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let restarts: Vec<String> = h
        .fake
        .calls()
        .into_iter()
        .filter(|l| l.starts_with("systemctl restart"))
        .collect();
    assert_eq!(
        restarts,
        [
            "systemctl restart ceph-mon@node1",
            "systemctl restart ceph-mgr@node1",
            "systemctl restart ceph-mds@node1",
            "systemctl restart ceph-radosgw@rgw.node1",
        ]
    );
    let upgrades: Vec<String> = h
        .fake
        .calls()
        .into_iter()
        .filter(|l| l.contains("--only-upgrade"))
        .collect();
    assert_eq!(upgrades.len(), 1, "{upgrades:?}");
    assert!(upgrades[0].ends_with(" ceph-mds radosgw"), "{upgrades:?}");
}

/// 키 교체(계획 194): 마운트 키도 새 이름으로 만들어 노드의 비밀 파일에 쓰고 풀의 사용자를 바꾼다. 옛 마운트 이름의 세션이 있으면
/// 옛 키를 지우지 않는다.
#[tokio::test]
async fn rotating_the_client_key_also_rotates_the_mount_key() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    let mut ready = c.ready();
    ready.fs = Some("files".into());
    let id = with_fs_key(&c, ready).await;
    c.env.cluster.create(&fs_pool()).await.unwrap();
    // 풀의 conf는 관리 conf다.
    let pool = c.env.cluster.get_by_name::<StoragePoolSpec>("files");
    let pool = pool.unwrap().unwrap();
    let mut spec = pool.spec.clone();
    let PoolBackend::Cephfs { conf, .. } = &mut spec.backend else {
        panic!("{:?}", spec.backend);
    };
    *conf = Some(h.path("etc/orbivisor/ceph/ceph.conf").display().to_string());
    let labels = pool.labels.clone();
    c.env
        .cluster
        .update_spec(pool.id, Some(pool.revision), labels, &spec)
        .await
        .unwrap();
    let agent = CephAgent::spawn(c.env.cluster.clone(), c.env.node, h.host.clone());
    let secret = |id: &str| h.path(&format!("etc/orbivisor/ceph/ceph.client.{id}.secret"));
    assert_eq!(
        wait_file(&secret("orbivisor-fs"), "AQfs").await.trim(),
        "AQfs"
    );

    let task = c.run(TaskOp::CephKeyRotate { generation: 1 }, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let ceph = c.env.cluster.get_by_name::<CephSpec>(CEPH_NAME);
    let fs = ceph.unwrap().unwrap().spec.keys.fs.unwrap();
    assert!(fs.next.is_none() && fs.key != "AQfs", "{fs:?}");
    assert_eq!((fs.old[0].generation, fs.old[0].key.as_str()), (0, "AQfs"));
    wait_file(&secret("orbivisor-fs-1"), &fs.key).await;
    assert_eq!(h.count(&format!("{C}auth import")), 2);
    let pool = c.env.cluster.get_by_name::<StoragePoolSpec>("files");
    let PoolBackend::Cephfs { user, .. } = pool.unwrap().unwrap().spec.backend else {
        panic!("not cephfs");
    };
    assert_eq!(user.as_deref(), Some("orbivisor-fs-1"));

    h.fake.reply(
        &format!("{C}tell mon.node0 sessions"),
        CmdOutput::ok(
            r#"[{"entity_name":"client.orbivisor-fs","addrs":{"addrvec":[{"addr":"10.0.0.5:0"}]}}]"#,
        ),
    );
    let task = c.run(TaskOp::CephKeyRevoke { force: false }, id).await;
    assert!(
        error(&task).contains("client.orbivisor-fs (10.0.0.5:0)")
            && error(&task).contains("maintenance"),
        "{task}"
    );
    assert_eq!(h.count(&format!("{C}auth del")), 0);
    h.fake
        .reply(&format!("{C}tell mon.node0 sessions"), CmdOutput::ok("[]"));
    let task = c.run(TaskOp::CephKeyRevoke { force: false }, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count(&format!("{C}auth del client.orbivisor-fs")), 1);
    let ceph = c.env.cluster.get_by_name::<CephSpec>(CEPH_NAME);
    let keys = ceph.unwrap().unwrap().spec.keys;
    assert!(keys.client_old.is_empty() && keys.fs.unwrap().old.is_empty());
    // 지운 세대의 비밀 파일은 노드에서도 지워진다.
    let deadline = Instant::now() + WAIT;
    while secret("orbivisor-fs").exists() {
        assert!(
            Instant::now() < deadline,
            "the old secret file is still there"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent.shutdown().await;
}

/// 에이전트(계획 194): 등록된 RBD 풀이 바뀌면 RBD 키의 권한을 다시 맞추고, MDS가 모자라면 상태에 적었다가 돌아오면 지운다.
#[tokio::test]
async fn the_agent_keeps_caps_and_the_file_system_state() {
    use orbivisor_types::ceph::CephFsTrouble;
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_fs(h);
    let dump = include_str!("../../orbivisor-driver/src/ceph/fixtures/fs-dump.json");
    let alone = {
        let mut dump: serde_json::Value = serde_json::from_str(dump).unwrap();
        dump["standbys"] = serde_json::json!([]);
        dump.to_string()
    };
    h.fake.reply(&format!("{C}fs dump"), CmdOutput::ok(alone));
    let me = c.env.node;
    let mut ready = c.ready();
    ready.mons = vec![mon(me, "node1", "127.0.0.1")];
    ready.fs = Some("files".into());
    with_fs_key(&c, ready).await;
    let agent = CephAgent::spawn(c.env.cluster.clone(), me, h.host.clone());
    let until = async |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "{what}: {:?}", h.fake.calls());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let caps = |tail: &str| h.count(&format!("{C}auth caps client.orbivisor {tail}"));
    until("no pool", &|| caps("mon profile rbd") == 1).await;
    until("trouble", &|| {
        c.ceph().fs_trouble == Some(CephFsTrouble::NoStandby)
    })
    .await;

    h.fake.reply(&format!("{C}fs dump"), CmdOutput::ok(dump));
    let spec = serde_json::from_value(serde_json::json!({
        "backend": {"kind": "rbd", "pool": "vms", "user": "orbivisor",
                    "conf": h.path("etc/orbivisor/ceph/ceph.conf")}, "shared": true,
    }))
    .unwrap();
    let pool: orbivisor_types::storage::StoragePool = Resource::new("vms", spec);
    c.env.cluster.create(&pool).await.unwrap();
    until("the new pool", &|| {
        caps("mon profile rbd osd profile rbd pool=vms mgr profile rbd pool=vms") == 1
    })
    .await;
    until("healthy", &|| c.ceph().fs_trouble.is_none()).await;

    // 좁히기 전의 권한을 쥔 VM은 껐다 켜면(켠 때가 달라짐) 빠진다.
    let web = rbd_vm(&c, "web", VmPhase::Running).await;
    let db = rbd_vm(&c, "db", VmPhase::Running).await;
    let wide = [&web, &db].map(CephWideVm::of).concat();
    let mut again = web.status.clone();
    again.started_at = Some(2);
    c.env
        .cluster
        .update_status::<VmSpec>(web.id, &again)
        .await
        .unwrap();
    let mut status = c.ceph();
    status.wide = wide.clone();
    // 등록된 풀이 그대로여도 Ceph의 풀이 달라지면 권한을 다시 맞춘다.
    h.fake.reply(
        &format!("{C}osd pool ls detail"),
        CmdOutput::ok(
            r#"[{"pool_name":"byhand","size":2,"application_metadata":{}},
                {"pool_name":"vms","size":2,"application_metadata":{"rbd":{}}}]"#,
        ),
    );
    let ceph = c.env.cluster.get_by_name::<CephSpec>(CEPH_NAME);
    let id = ceph.unwrap().unwrap().id;
    c.env
        .cluster
        .update_status::<CephSpec>(id, &status)
        .await
        .unwrap();
    until("the restarted VM", &|| c.ceph().wide == wide[1..]).await;
    let pools = "profile rbd pool=byhand, profile rbd pool=vms";
    until("the changed pools", &|| {
        caps(&format!("mon profile rbd osd {pools} mgr {pools}")) == 1
    })
    .await;
    agent.shutdown().await;
}

/// 공유 폴더(계획 194 2부): Orbivisor가 만든 CephFS에서는 폴더마다 subvolume 하나이고, 관리자 키를 쓰는 mon 노드에서 만든다.
async fn shares_ready(c: &Ceph) {
    let me = c.env.node;
    let mut ready = c.ready();
    ready.mons = vec![mon(me, "node1", "127.0.0.1")];
    ready.fs = Some("files".into());
    with_fs_key(c, ready).await;
    c.env.cluster.create(&fs_pool()).await.unwrap();
    common::mark_pool_ready(&c.env.cluster, me, "files").await;
    let info = include_bytes!("../../orbivisor-driver/src/ceph/fixtures/subvolume-info.json");
    c.host.fake.reply(
        &format!("{C}fs subvolume info"),
        CmdOutput::ok(info.to_vec()),
    );
}

/// 부른 `ceph fs subvolume …` 명령들. `id`는 `ID`로 바꾼다.
fn subvolume_calls(c: &Ceph, id: &str) -> Vec<String> {
    let head = format!("{C}fs subvolume ");
    let calls = c.host.fake.calls().into_iter();
    calls
        .filter_map(|l| l.strip_prefix(&head).map(|l| l.replace(id, "ID")))
        .collect()
}

#[tokio::test]
async fn a_managed_shared_folder_is_a_subvolume() {
    let c = Ceph::start().await;
    shares_ready(&c).await;
    let body = json!({ "name": "docs", "spec": {
        "pool": "files", "quota_bytes": 1 << 30, "snapshots": { "every_hours": 24, "keep": 7 },
    }});
    let (status, task) = c.admin.post("/shares", body).await;
    assert_eq!(status, 202, "{task}");
    let task = c.admin.wait_task(&task).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let (_, share) = c.admin.get("/shares/docs").await;
    assert_eq!(share["status"]["ready"], true, "{share}");
    // 파일 시스템 안의 경로는 저장만 하고 답에 없다.
    assert!(!share.to_string().contains("/volumes/"), "{share}");
    let stored = c
        .env
        .cluster
        .get_by_name::<orbivisor_types::share::ShareSpec>("docs")
        .unwrap()
        .unwrap();
    assert!(
        stored
            .status
            .path
            .unwrap()
            .starts_with("/volumes/orbivisor/")
    );
    let id = share["id"].as_str().unwrap();

    let (status, task) = c
        .admin
        .patch("/shares/docs", json!({ "quota_bytes": null }), None)
        .await;
    assert_eq!(status, 202, "{task}");
    assert_eq!(state(&c.admin.wait_task(&task).await), "succeeded");

    // 손으로 만든 스냅샷은 이름이 겹치지 않아야 하고, 지울 수 있다.
    let snapshots = "/shares/docs/snapshots";
    let (status, task) = c.admin.post(snapshots, json!({ "name": "before" })).await;
    assert_eq!(status, 202, "{task}");
    assert_eq!(state(&c.admin.wait_task(&task).await), "succeeded");
    let (status, body) = c.admin.post(snapshots, json!({ "name": "before" })).await;
    assert_eq!(status, 409);
    assert_eq!(body["code"], "share_snapshot_exists", "{body}");
    let (status, _) = c.admin.post(snapshots, json!({ "name": "../x" })).await;
    assert_eq!(status, 400);
    let (_, share) = c.admin.get("/shares/docs").await;
    assert_eq!(share["status"]["snapshots"][0]["name"], "before", "{share}");

    // 지우기는 Ceph가 가진 스냅샷까지 지운다(기록하기 전에 끊긴 `lost`도).
    c.host.fake.reply(
        &format!("{C}fs subvolume snapshot ls"),
        CmdOutput::ok(r#"[{"name":"before"},{"name":"lost"}]"#),
    );
    let (status, task) = c.admin.delete("/shares/docs").await;
    assert_eq!(status, 202, "{task}");
    assert_eq!(state(&c.admin.wait_task(&task).await), "succeeded");
    assert_eq!(c.admin.get("/shares/docs").await.0, 404);
    assert_eq!(
        subvolume_calls(&c, id),
        [
            "create files ID --uid 2000000000 --gid 2000000000 --mode 0755 --size 1073741824 --group_name orbivisor",
            "info files ID --format json --group_name orbivisor",
            "resize files ID 1073741824 --group_name orbivisor",
            "resize files ID inf --group_name orbivisor",
            "snapshot create files ID before --group_name orbivisor",
            "snapshot ls files ID --format json --group_name orbivisor",
            "snapshot rm files ID before --group_name orbivisor",
            "snapshot rm files ID lost --group_name orbivisor",
            "rm files ID --group_name orbivisor",
        ]
    );
}

#[tokio::test]
async fn a_scheduled_snapshot_replaces_the_oldest_one_it_took() {
    let c = Ceph::start().await;
    shares_ready(&c).await;
    let body = json!({ "name": "docs", "spec": {
        "pool": "files", "snapshots": { "every_hours": 1, "keep": 1 },
    }});
    let (_, task) = c.admin.post("/shares", body).await;
    assert_eq!(state(&c.admin.wait_task(&task).await), "succeeded");
    let id: Uuid = task["spec"]["target"].as_str().unwrap().parse().unwrap();
    for (name, scheduled) in [("by-hand", false), ("auto-1", true), ("auto-2", true)] {
        let op = TaskOp::ShareSnapshotCreate {
            name: name.into(),
            scheduled,
        };
        let task = c.run(op, id).await;
        assert_eq!(state(&task), "succeeded", "{task}");
    }
    let (_, share) = c.admin.get("/shares/docs").await;
    let names: Vec<&str> = share["status"]["snapshots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["by-hand", "auto-2"]);

    // 상한까지 찬 것이 일정의 것이면(보존 수를 줄인 뒤) 그것을 지우고 찍는다.
    let mut status = c
        .env
        .cluster
        .get::<orbivisor_types::share::ShareSpec>(id)
        .unwrap()
        .unwrap()
        .status;
    let left = (0..98).map(|n| orbivisor_types::share::ShareSnapshot {
        name: format!("old-{n}"),
        created_at: n,
        scheduled: true,
    });
    status.snapshots.extend(left);
    c.env
        .cluster
        .update_status::<orbivisor_types::share::ShareSpec>(id, &status)
        .await
        .unwrap();
    let op = TaskOp::ShareSnapshotCreate {
        name: "auto-3".into(),
        scheduled: true,
    };
    let task = c.run(op, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let (_, share) = c.admin.get("/shares/docs").await;
    let names: Vec<&str> = share["status"]["snapshots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["by-hand", "auto-3"]);
}

/// S3(계획 195)의 풀이 모두 있는 Ceph의 풀 목록
fn s3_pools() -> String {
    let rgw = orbivisor_driver::ceph::rgw::POOLS
        .map(|p| json!({ "pool_name": p, "size": 2, "application_metadata": { "rgw": {} } }));
    let mut all = vec![json!({ "pool_name": "vms", "size": 2,
                               "application_metadata": { "rbd": {} } })];
    all.extend(rgw);
    Value::from(all).to_string()
}

const DETAIL: &str = "ceph --connect-timeout 10 osd pool ls detail";
const TLS: &str = "var/lib/ceph/radosgw/ceph-rgw.node1/tls.pem";

/// 게이트웨이가 없는 Ceph. 풀은 만든 뒤부터 보인다(처음 세 번은 확인, 권한 좁히기, 만들기 전 목록).
fn fresh_s3(h: &Host) {
    fresh_fs(h);
    let none = r#"[{"pool_name":"vms","size":2,"application_metadata":{"rbd":{}}}]"#;
    let mut seen = vec![CmdOutput::ok(none); 3];
    seen.push(CmdOutput::ok(s3_pools()));
    h.fake.reply_seq(DETAIL, seen);
    for (cmd, out) in [
        ("realm list", r#"{"realms":[]}"#),
        ("zonegroup list", r#"{"zonegroups":[]}"#),
        ("zone list", r#"{"zones":[]}"#),
        ("bucket list", "[]"),
    ] {
        let cmd = format!("radosgw-admin {cmd}");
        h.fake.reply(&cmd, CmdOutput::ok(out));
    }
    h.fake.reply(
        "ip -o -4 addr show",
        CmdOutput::ok("2: eth0    inet 10.0.0.1/24 brd 10.0.0.255 scope global eth0\n"),
    );
}

fn s3() -> CephS3 {
    CephS3 {
        host: "s3.example.com".into(),
        addresses: vec!["10.0.0.50/24".into()],
        port: 443,
        certificate: None,
    }
}

fn s3_enable(nodes: Vec<Uuid>) -> TaskOp {
    TaskOp::CephS3Enable {
        s3: s3(),
        size: 2,
        policy: Default::default(),
        nodes,
    }
}

/// S3를 켠 클러스터의 `Ceph` 리소스를 만든다. `rgw`면 이 노드에 이미 만든 게이트웨이가 돈다.
async fn with_s3(c: &Ceph, s3: CephS3, rgw: bool) -> Uuid {
    let mut spec = spec();
    spec.s3 = Some(s3);
    let mut ceph = Resource::new(CEPH_NAME, spec);
    ceph.status = c.ready();
    if rgw {
        ceph.status.rgw = vec![c.env.node];
        let dir = c.host.path("var/lib/ceph/radosgw/ceph-rgw.node1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keyring"), "k").unwrap();
    }
    c.env.cluster.create(&ceph).await.unwrap();
    ceph.id
}

fn ceph_spec(c: &Ceph) -> CephSpec {
    let ceph = c.env.cluster.get_by_name::<CephSpec>(CEPH_NAME);
    ceph.unwrap().unwrap().spec
}

/// `calls`에서 `want`로 시작하는 단 하나의 명령의 자리
fn only(calls: &[String], want: &str) -> usize {
    let found: Vec<usize> = (0..calls.len())
        .filter(|i| calls[*i].starts_with(want))
        .collect();
    assert_eq!(found.len(), 1, "{want}: {calls:#?}");
    found[0]
}

/// S3 켜기: 객체 풀을 만들기 전에 RBD 키의 권한을 좁힌다. 클러스터 CA가 낸 인증서로 게이트웨이를 켜고, 개인 키는 명령 줄에 없다.
#[tokio::test]
async fn enabling_s3_narrows_the_rbd_key_first() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    let id = c.create(c.ready()).await;
    let running = rbd_vm(&c, "web", VmPhase::Running).await;
    let task = c.run(s3_enable(vec![c.env.node]), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(ceph_spec(&c).s3, Some(s3()));
    let status = c.ceph();
    assert_eq!(status.rgw, [c.env.node]);
    assert_eq!(status.wide, CephWideVm::of(&running));
    let calls = h.fake.calls();
    let order = [
        only(
            &calls,
            "ceph --connect-timeout 10 auth caps client.orbivisor mon profile rbd osd profile \
             rbd pool=vms mgr profile rbd pool=vms",
        ),
        only(&calls, &format!("{C}osd pool create .rgw.root")),
        only(&calls, &format!("{C}osd pool create s3.rgw.buckets.data")),
        only(&calls, "radosgw-admin zone create"),
        only(&calls, &format!("{C}auth get-or-create client.rgw.node1")),
        only(&calls, "systemctl enable --now ceph-radosgw@rgw.node1"),
    ];
    assert!(order.is_sorted(), "{order:?} {calls:#?}");
    let served = h.read(TLS);
    let names = orbivisor_peer::pki::cert_names(&served).unwrap();
    assert_eq!(names, ["s3.example.com", "*.s3.example.com", "10.0.0.50"]);
    let key = served.lines().rev().nth(1).unwrap().to_string();
    assert!(!calls.iter().any(|l| l.contains(&key)));
    assert!(!task.to_string().contains(&key));
}

/// S3만 켠 클러스터에서도 새 RBD 풀은 좁은 권한에 더해진다.
#[tokio::test]
async fn a_new_rbd_pool_gets_caps_when_only_s3_is_on() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    h.fake.reply(DETAIL, CmdOutput::ok(s3_pools()));
    h.fake.reply(
        &format!("{C}osd pool ls --format json"),
        CmdOutput::ok(r#"[".mgr"]"#),
    );
    let id = with_s3(&c, s3(), true).await;
    let op = TaskOp::CephPoolCreate {
        name: "db".into(),
        pool: "vms".into(),
        size: 2,
        policy: None,
    };
    let task = c.run(op, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let caps = format!("{C}auth caps client.orbivisor mon profile rbd osd profile rbd pool=vms");
    assert_eq!(h.count(&caps), 1, "{:#?}", h.fake.calls());
}

/// 풀을 만들다 멈춘 켜기를 다시 하면 이어서 한다. 앞에서 센 뒤에 게이트웨이를 만든 적이 없으므로 다시 세도 된다.
#[tokio::test]
async fn enable_again_goes_on_where_it_stopped() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    let log = format!("{C}osd pool create s3.rgw.log");
    h.fake
        .reply(&log, CmdOutput::fail(34, "Error ERANGE: too many PGs"));
    let id = c.create(c.ready()).await;
    let task = c.run(s3_enable(vec![c.env.node]), id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert!(error(&task).contains("too many PGs"), "{task}");
    assert_eq!(ceph_spec(&c).s3, Some(s3()));
    assert!(c.ceph().rgw.is_empty());
    assert_eq!(h.count("systemctl enable --now ceph-radosgw"), 0);

    // 앞 셋은 이미 있다.
    let mut some: Value = serde_json::from_str(&s3_pools()).unwrap();
    some.as_array_mut().unwrap().truncate(4);
    let mut seen = vec![CmdOutput::ok(some.to_string()); 3];
    seen.push(CmdOutput::ok(s3_pools()));
    h.fake.reply_seq(DETAIL, seen);
    h.fake.reply(&log, CmdOutput::default());
    let task = c.run(s3_enable(vec![c.env.node]), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    for (pool, times) in [
        (".rgw.root", 1),
        ("s3.rgw.log", 2),
        ("s3.rgw.buckets.index", 1),
    ] {
        let made = h.count(&format!("{C}osd pool create {pool}"));
        assert_eq!(made, times, "{pool}");
    }
    assert_eq!(c.ceph().rgw, [c.env.node]);
}

/// Orbivisor가 만들지 않은 게이트웨이가 있으면 아무것도 바꾸지 않는다.
#[tokio::test]
async fn a_foreign_gateway_is_left_alone() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    h.fake.reply(DETAIL, CmdOutput::ok(s3_pools()));
    h.fake.reply(
        "radosgw-admin realm list",
        CmdOutput::ok(r#"{"realms":["prod"]}"#),
    );
    let id = c.create(c.ready()).await;
    let task = c.run(s3_enable(vec![c.env.node]), id).await;
    assert!(
        error(&task).contains("prod was not made by Orbivisor"),
        "{task}"
    );
    assert_eq!(ceph_spec(&c).s3, None);
    assert_eq!(h.count(&format!("{C}auth caps")), 0);
    assert_eq!(h.count(&format!("{C}osd pool create")), 0);
}

/// mon·mgr이 아닌 노드에는 게이트웨이 Task의 admin 키링이 남지 않는다(실패해도).
#[tokio::test]
async fn the_admin_keyring_is_dropped_after_a_gateway_task() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    h.fake.reply(DETAIL, CmdOutput::ok(s3_pools()));
    let id = with_s3(&c, s3(), false).await;
    let admin = h.path("etc/ceph/ceph.client.admin.keyring");
    c.probe.0.store(false, Ordering::SeqCst);
    let task = c.run(TaskOp::CephRgwAdd, id).await;
    assert!(
        error(&task).contains("does not answer on port 443"),
        "{task}"
    );
    assert!(!admin.exists());
    c.probe.0.store(true, Ordering::SeqCst);
    let task = c.run(TaskOp::CephRgwAdd, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(c.ceph().rgw, [c.env.node]);
    assert!(!admin.exists());
    let task = c.run(TaskOp::CephRgwRemove, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert!(!admin.exists());
    assert!(c.ceph().rgw.is_empty());
    // 인증서와 키도 남기지 않는다.
    assert!(!h.path(TLS).exists());
    assert_eq!(std::fs::read_dir(h.path("pki")).unwrap().count(), 0);
}

/// S3 주소의 서브넷에 인터페이스가 없는 노드는 게이트웨이를 만들지 않는다.
#[tokio::test]
async fn a_node_outside_the_s3_subnet_gets_no_gateway() {
    let c = Ceph::start().await;
    fresh_s3(&c.host);
    let mut other = s3();
    other.addresses = vec!["172.16.0.50/24".into()];
    let id = with_s3(&c, other, false).await;
    let task = c.run(TaskOp::CephRgwAdd, id).await;
    assert!(
        error(&task).contains("has no address in the subnet"),
        "{task}"
    );
    assert!(c.ceph().rgw.is_empty());
}

/// RBD 키의 권한을 S3를 켜기 전으로 되돌리는 명령
fn wide_caps() -> String {
    format!("{C}auth caps client.orbivisor mon profile rbd osd profile rbd mgr profile rbd")
}

/// 주소 `ip`의 주인을 적는다. `s3`면 리더가 S3 주소에 다는 표시도 단다.
async fn hold(c: &Ceph, ip: &str, s3: bool) {
    let mut holder = Resource::new(ip, VipHolderSpec { node: c.env.node });
    if s3 {
        let label = "orbivisor.io/s3-address".to_string();
        holder.labels.insert(label, String::new());
    }
    c.env.cluster.create(&holder).await.unwrap();
}

fn holders(c: &Ceph) -> Vec<String> {
    let all = c.env.cluster.list::<VipHolderSpec>().unwrap().1;
    all.into_iter().map(|h| h.name).collect()
}

/// 첫 켜기가 게이트웨이에서 실패하면 다시 켜기는 새로 더할 노드가 없다고 본다. 그래도 적어 둔 노드의 게이트웨이를 끝까지 만든다.
#[tokio::test]
async fn enabling_again_makes_the_gateway_that_failed() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    h.fake.reply(DETAIL, CmdOutput::ok(s3_pools()));
    let id = c.create(c.ready()).await;
    let (install, unit) = ("apt-get", "systemctl enable --now ceph-radosgw@rgw.node1");
    h.fake
        .reply(install, CmdOutput::fail(100, "Unable to locate package"));
    let task = c.run(s3_enable(vec![c.env.node]), id).await;
    assert_eq!(state(&task), "failed", "{task}");
    assert_eq!(c.ceph().rgw, [c.env.node]);
    assert_eq!(h.count(unit), 0);
    h.fake.reply(install, CmdOutput::ok(""));
    h.installed();
    let task = c.run(s3_enable(vec![]), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count(unit), 1);
}

/// 끄기가 끝부분에서 실패하면 S3는 아직 켜진 것으로 남아 다시 끌 수 있다.
#[tokio::test]
async fn a_disable_that_stopped_near_the_end_can_be_repeated() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    h.fake.reply(DETAIL, CmdOutput::ok(s3_pools()));
    let id = with_s3(&c, s3(), true).await;
    hold(&c, "10.0.0.50", true).await;
    h.fake
        .reply(&wide_caps(), CmdOutput::fail(1, "Error ETIMEDOUT"));
    let task = c.run(TaskOp::CephS3Disable, id).await;
    assert!(error(&task).contains("ETIMEDOUT"), "{task}");
    assert!(ceph_spec(&c).s3.is_some());
    h.fake.reply(&wide_caps(), CmdOutput::ok(""));
    let task = c.run(TaskOp::CephS3Disable, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(ceph_spec(&c).s3, None);
    assert!(holders(&c).is_empty());
}

/// 새 포트를 다른 프로그램이 쓰면 게이트웨이를 멈추지 않고, 클라이언트에게 알려 주는 설정도 옛 포트로 되돌린다.
#[tokio::test]
async fn a_taken_port_leaves_the_gateway_running() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    h.fake
        .reply("firewall-cmd --state", CmdOutput::ok("running\n"));
    let addr = "2: eth0    inet 10.0.0.1/24 brd 10.0.0.255 scope global eth0\n";
    h.fake.reply("ip -o addr show", CmdOutput::ok(addr));
    let zone = "firewall-cmd --get-zone-of-interface=eth0";
    h.fake.reply(zone, CmdOutput::ok("public\n"));
    let closed = CmdOutput::fail(1, "");
    for query in [
        "firewall-cmd --permanent --zone=public --query-port",
        "firewall-cmd --zone=public --query-port",
    ] {
        h.fake.reply(query, closed.clone());
    }
    let id = with_s3(&c, s3(), false).await;
    let task = c.run(TaskOp::CephRgwAdd, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let closing = "firewall-cmd --permanent --zone=public --remove-port=";
    assert_eq!(h.count(closing), 0);

    let set = |port| TaskOp::CephS3Set {
        s3: CephS3 { port, ..s3() },
    };
    // 가짜 `ceph`는 키링을 쓰지 않는다.
    let keyring = "var/lib/ceph/radosgw/ceph-rgw.node1/keyring";
    std::fs::write(h.path(keyring), "k").unwrap();
    // 진짜 `ceph`처럼 적은 설정을 그대로 답한다.
    let set_config = format!("{C}config set client.rgw.node1 ");
    for call in h.fake.calls() {
        let written = call.strip_prefix(&set_config);
        if let Some((key, value)) = written.and_then(|w| w.split_once(' ')) {
            let get = format!("{C}config get client.rgw.node1 {key}");
            h.fake.reply(&get, CmdOutput::ok(value));
        }
    }
    let listener = CmdOutput::ok("LISTEN 0 128 *:9443 *:*\n");
    h.fake.reply("ss -Hltn sport = :9443", listener);
    let task = c.run(set(9443), id).await;
    assert!(
        error(&task).contains("port 9443 is already in use"),
        "{task}"
    );
    assert_eq!(h.count("systemctl stop ceph-radosgw"), 0);
    let record = || h.read("pki/s3-gateway.json");
    assert!(record().contains(r#""port":443,"#), "{}", record());
    assert_eq!(ceph_spec(&c).s3, Some(s3()));

    // 빈 포트로 옮기면 옛 포트를 닫는다.
    let task = c.run(set(8443), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count(&format!("{closing}443/tcp")), 1);
    assert_eq!(h.count(&format!("{closing}8443/tcp")), 0);
    assert!(record().contains(r#""port":8443,"#), "{}", record());
    // 빼면 연 것을 모두 닫고 기록도 지운다.
    let task = c.run(TaskOp::CephRgwRemove, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(h.count(&format!("{closing}8443/tcp")), 1);
    assert!(!h.path("pki/s3-gateway.json").exists());
}

/// 바꾸기가 도중에 끊겨 남은 옛 S3 주소의 주인도 다음 바꾸기가 지운다. 관리 VIP의 주인은 그대로 둔다.
#[tokio::test]
async fn a_left_over_s3_address_is_released_later() {
    let c = Ceph::start().await;
    fresh_s3(&c.host);
    let id = with_s3(&c, s3(), true).await;
    hold(&c, "10.0.0.50", true).await;
    hold(&c, "10.0.0.51", true).await;
    hold(&c, "10.0.0.60", false).await;
    let task = c.run(TaskOp::CephS3Set { s3: s3() }, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let mut left = holders(&c);
    left.sort();
    assert_eq!(left, ["10.0.0.50", "10.0.0.60"]);
}

/// 버킷이 있으면 끄지도, 마지막 게이트웨이를 빼지도 않는다. 비었으면 모두 지우고 RBD 키의 권한을 되돌린다.
#[tokio::test]
async fn disable_refuses_while_buckets_exist() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    h.fake.reply(DETAIL, CmdOutput::ok(s3_pools()));
    h.fake
        .reply("radosgw-admin bucket list", CmdOutput::ok(r#"["photos"]"#));
    let id = with_s3(&c, s3(), true).await;
    hold(&c, "10.0.0.50", true).await;
    hold(&c, "10.0.0.60", false).await;
    for op in [TaskOp::CephS3Disable, TaskOp::CephRgwRemove] {
        let task = c.run(op, id).await;
        assert!(error(&task).contains("still 1 S3 buckets"), "{task}");
        assert_eq!(c.ceph().rgw, [c.env.node]);
        assert_eq!(h.count("systemctl disable --now ceph-radosgw"), 0);
    }
    h.fake
        .reply("radosgw-admin bucket list", CmdOutput::ok("[]"));
    let task = c.run(TaskOp::CephS3Disable, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    assert_eq!(ceph_spec(&c).s3, None);
    assert!(c.ceph().rgw.is_empty());
    let calls = h.fake.calls();
    let caps = calls.iter().position(|l| l.starts_with(&wide_caps()));
    let order = [
        only(&calls, "systemctl disable --now ceph-radosgw@rgw.node1"),
        only(&calls, &format!("{C}osd pool delete .rgw.root")),
        caps.unwrap(),
    ];
    assert!(order.is_sorted(), "{order:?} {calls:#?}");
    // S3 주소의 주인만 지운다.
    assert_eq!(holders(&c), ["10.0.0.60"]);
}

/// 포트가 바뀌면 이 노드가 S3 주소를 뗀 뒤에 멈추고, 멈춘 뒤에 설정을 적는다.
#[tokio::test]
async fn a_new_port_waits_until_the_addresses_have_left() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    let id = with_s3(&c, s3(), true).await;
    for (key, value) in [
        ("dns_name", "s3.example.com"),
        ("frontends", "beast ssl_endpoint=0.0.0.0:443"),
    ] {
        let get = format!("{C}config get client.rgw.node1 rgw_{key}");
        h.fake.reply(&get, CmdOutput::ok(value));
    }
    let health = c.gateway.health().clone();
    // 주소를 떼지 않으면 게이트웨이를 멈추지 않는다.
    health.round(false, 1);
    let mut new = s3();
    new.port = 8443;
    let set = || TaskOp::CephS3Set { s3: new.clone() };
    let task = c.run(set(), id).await;
    assert!(
        error(&task).contains("did not give up its S3 addresses"),
        "{task}"
    );
    assert_eq!(h.count("systemctl stop ceph-radosgw"), 0);
    assert!(!health.draining());

    let agent = tokio::spawn({
        let health = health.clone();
        async move {
            loop {
                let draining = health.draining();
                health.round(draining, usize::from(!draining));
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    });
    let task = c.run(set(), id).await;
    agent.abort();
    assert_eq!(state(&task), "succeeded", "{task}");
    let calls = h.fake.calls();
    let order = [
        only(&calls, "systemctl stop ceph-radosgw@rgw.node1"),
        only(
            &calls,
            &format!(
                "{C}config set client.rgw.node1 rgw_frontends beast ssl_endpoint=0.0.0.0:8443"
            ),
        ),
        only(&calls, "systemctl enable --now ceph-radosgw@rgw.node1"),
    ];
    assert!(order.is_sorted(), "{order:?} {calls:#?}");
    assert_eq!(ceph_spec(&c).s3.unwrap().port, 8443);
}

/// 차례 재시작은 게이트웨이를 맨 뒤에 다시 켜고 답할 때까지 기다린다. 꾸러미를 올리면 게이트웨이의 것도 올린다.
#[tokio::test]
async fn restarting_a_gateway_waits_for_its_answer() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    let id = with_s3(&c, s3(), true).await;
    let op = |upgrade| TaskOp::CephNodeRestart {
        daemons: vec![CephDaemon::Rgw],
        upgrade,
    };
    let task = c.run(op(true), id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let calls = h.fake.calls();
    let upgrade = calls.iter().find(|l| l.contains("--only-upgrade")).unwrap();
    assert!(upgrade.ends_with(" radosgw"), "{upgrade}");
    only(&calls, "systemctl restart ceph-radosgw@rgw.node1");
    c.probe.0.store(false, Ordering::SeqCst);
    let task = c.run(op(false), id).await;
    assert!(error(&task).contains("does not answer"), "{task}");
}

/// CA 키가 잠겼으면 서명을 기다리라고 알린다(`rgw`에는 이미 있어 `CertKeeper`가 요청한다). 두었던 것이 있으면 그것으로 돈다. 이름이
/// 바뀌면 그것도 쓰지 않는다.
#[tokio::test]
async fn a_locked_ca_needs_a_signed_certificate() {
    let c = Ceph::start().await;
    let h = &c.host;
    fresh_s3(h);
    let id = with_s3(&c, s3(), false).await;
    let info = c.env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let ca = ClusterCa {
        cert_pem: info.spec.ca_cert_pem.clone(),
        key_pem: info.spec.ca_key_pem.clone(),
    };
    let locked = ClusterSpec {
        ca_key_pem: String::new(),
        ..info.spec
    };
    let cluster = &c.env.cluster;
    let written = cluster.update_spec(info.id, None, info.labels, &locked);
    written.await.unwrap();
    // `CertKeeper`는 몇 초마다 본다. 서명하라고 알릴 때에는 서명할 요청이 올라가 있어야 한다.
    let keeper = {
        let (cluster, node) = (cluster.clone(), c.env.node);
        tokio::spawn(async move {
            let serving = || {
                let ceph = cluster.get_by_name::<CephSpec>(CEPH_NAME).unwrap();
                ceph.unwrap().status.rgw.contains(&node)
            };
            while !serving() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            let request = SignRequest {
                node,
                purpose: CertPurpose::S3,
                csr_pem: String::new(),
                names: s3().cert_names(),
                reason: String::new(),
                cert_pem: String::new(),
                signature: String::new(),
            };
            let spec = CaRequestSpec {
                request,
                created_at: 0,
            };
            let request = Resource::new("s3", spec);
            cluster.create(&request).await.unwrap();
        })
    };
    let task = c.run(TaskOp::CephRgwAdd, id).await;
    assert!(
        error(&task).contains("orbivisorctl cluster ca sign"),
        "{task}"
    );
    let (_, requests) = cluster.list::<CaRequestSpec>().unwrap();
    assert_eq!(requests.len(), 1, "nothing to sign yet");
    keeper.await.unwrap();
    assert_eq!(c.ceph().rgw, [c.env.node]);
    assert!(!h.path(TLS).exists());

    // 관리자가 서명하자마자 다시 해도, 노드가 그것을 받아 올 때까지 기다린다.
    let signed = s3_cert(&ca, &s3().cert_names()).unwrap();
    let issued = CaRequestStatus {
        cert_pem: Some(signed.cert_pem.clone()),
    };
    let given = cluster.update_status::<CaRequestSpec>(requests[0].id, &issued);
    given.await.unwrap();
    let keeper = {
        let (signed, pki) = (signed.clone(), h.path("pki"));
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            signed.save_s3(&pki).unwrap();
        })
    };
    let task = c.run(TaskOp::CephRgwAdd, id).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    keeper.await.unwrap();
    assert!(h.read(TLS).starts_with(signed.cert_pem.trim()));

    let mut renamed = s3();
    renamed.host = "s4.example.com".into();
    let task = c.run(TaskOp::CephS3Set { s3: renamed }, id).await;
    assert!(
        error(&task).contains("orbivisorctl cluster ca sign"),
        "{task}"
    );
    assert!(h.read(TLS).starts_with(signed.cert_pem.trim()));
}

/// 에이전트는 도는 게이트웨이의 인증서 파일만 바꾼다(유닛은 그대로). 새 인증서를 얻지 못하면 쓰던 것을 둔다.
#[tokio::test]
async fn the_gateway_gets_a_renewed_certificate_without_a_restart() {
    let c = Ceph::start().await;
    let h = &c.host;
    let cluster = &c.env.cluster;
    let other = ClusterCa::generate("other").unwrap();
    let own = s3_cert(&other, &["s3.example.com".into()]).unwrap();
    let cert = Resource::new(
        "s3",
        TlsCertificateSpec {
            folder: None,
            chain_pem: own.cert_pem.clone(),
            key_pem: own.key_pem.clone().into(),
        },
    );
    cluster.create(&cert).await.unwrap();
    let mut with_own = s3();
    with_own.certificate = Some(LbCertRef::Uploaded(cert.id));
    let id = with_s3(&c, with_own, true).await;
    let agent = S3Agent::spawn(c.gateway.clone());
    let wait = async |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + 2 * WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let serves =
        |pem: &str| std::fs::read_to_string(h.path(TLS)).is_ok_and(|t| t.starts_with(pem.trim()));
    wait("the uploaded certificate", &|| serves(&own.cert_pem)).await;
    wait("healthy", &|| c.gateway.health().answers()).await;
    let next = s3_cert(&other, &["s3.example.com".into()]).unwrap();
    let mut spec = cert.spec.clone();
    spec.chain_pem = next.cert_pem.clone();
    // 짝이 맞지 않는 동안에는 쓰던 것을 둔다.
    let put = async |spec: &TlsCertificateSpec| {
        let labels = cert.labels.clone();
        cluster
            .update_spec(cert.id, None, labels, spec)
            .await
            .unwrap();
    };
    put(&spec).await;
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert!(serves(&own.cert_pem));
    spec.key_pem = next.key_pem.clone().into();
    put(&spec).await;
    wait("the new certificate", &|| serves(&next.cert_pem)).await;
    assert_eq!(h.count("systemctl"), 0, "{:?}", h.fake.calls());
    // 두 번 잇달아 답하지 않으면 건강하지 않다.
    c.probe.0.store(false, Ordering::SeqCst);
    wait("unhealthy", &|| !c.gateway.health().answers()).await;
    c.probe.0.store(true, Ordering::SeqCst);
    wait("healthy again", &|| c.gateway.health().answers()).await;
    // 게이트웨이 노드가 아니게 되면 쥐지 않는다.
    cluster
        .update_status::<CephSpec>(id, &c.ready())
        .await
        .unwrap();
    wait("not a gateway", &|| !c.gateway.health().answers()).await;
    agent.shutdown().await;
}
