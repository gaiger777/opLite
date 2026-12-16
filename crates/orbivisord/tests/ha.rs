//! 실제 HA 복구: 한 호스트의 opld 둘(`[ha] fencing = "process"`)과 위트니스로 클러스터를 만들고, 노드 A에서
//! 도는 HA VM과 HA 아닌 VM을 둔 채 A의 opld와 그 QEMU들을 kill -9 한다. 리더가 A의 리스가 끝난 것을 보고
//! HA VM만 노드 B로 옮겨 켜는지(기록 Task `vm-ha-recover`), A를 다시 띄워도 그 VM을 건드리지 않는지 본다.
//! HA 그룹 {A:1, B:2}의 VM이 B에 놓이고, B가 죽으면 A로 복구됐다가 B가 돌아오면 라이브 마이그레이션으로
//! 되돌아가는지도 본다(이 Mac에서는 TCG). A에서 두 번 크래시한(`max_restart` 1을 넘은) HA VM이 B로 옮겨
//! 켜지는지도 본다. 호스트 종료 정책: 끄기 + `failover`면 A가 끝나기 전에 HA VM을 끄고 B에서 켜는지, 재부팅 +
//! 기본(`conditional`)이면 얼려 두었다가 A가 돌아와 켜는지, 끄기 + `migrate`면 비우기로 미리 옮기는지 본다
//! (`[test] host_shutdown`). 기본(`fast`) 프로필에서 kill -9·망 끊기·SIGSTOP 뒤 복구 시간이 25초 이하인지 잰다.
//! 전원 끄기 펜싱(명령 방법)으로 끈 노드의 HA VM을 `recover_after`(`[test] recover_margin_secs`로 늘림)를 기다리지
//! 않고 복구하는지 본다.
//! HA 상태 검사(`[test] health_root`의 가짜 sysfs): B에서 `storage` 검사가 실패하면 B가 그 HA VM의 QEMU를 SIGKILL로
//! 끄고 리더가 A에서 켜는지 본다(`restart_elsewhere`).
//! 로컬 디스크 복제: 노드 로컬 풀 디스크의 HA VM을 B로 복제해 두고 A를 죽이면 B의 복제본으로 켜는지 본다.
//! `cargo test -p orbivisord --features ha-it --test ha`
//! QEMU(`qemu-it`와 같다)와 qemu-img, qemu-io가 필요하다. 이 Mac에서도 돈다.
//!
//! 한 호스트의 두 노드는 systemd 스코프 이름(`opl-vm-{id}.scope`)이 겹치므로 스코프를 끈다(`migration.rs`).
#![cfg(feature = "ha-it")]

mod common;

use std::future::Future;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Daemon, eventually};
use orbivisorctl::Client;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::Value;

/// 복구를 기다리는 시간. A의 recover_after(fence_after 2초 + 여유 2초 = 4초), 리더 선거, 대상 노드의
/// QEMU 시작(CI의 KVM, 이 Mac의 HVF·TCG)을 넉넉히 덮는다.
const RECOVER_WAIT: Duration = Duration::from_secs(180);

/// 두 노드의 설정: 프로세스 펜싱, 리스가 2초 끊기면 HA VM을 끈다. UEFI만 있는 게스트는 ACPI 종료에
/// 응하지 않을 수 있다.
const CONFIG: &str =
    "[reconciler]\nacpi_timeout_secs = 5\n[ha]\nfencing = \"process\"\nfence_after_secs = 2\n";

/// `oplctl login`이 저장한 로그인 정보로 API 클라이언트를 만든다.
fn client(d: &Daemon) -> Client {
    let config: Value =
        serde_json::from_slice(&std::fs::read(d.path("oplctl.json")).unwrap()).unwrap();
    Client::new(
        config["server"].as_str().unwrap(),
        config["token"].as_str().map(str::to_string),
        config["ca_pem"].as_str().map(str::to_string),
    )
    .unwrap()
}

/// 조건이 맞을 때까지 `wait` 동안 다시 확인한다.
async fn eventually_within<F, Fut>(what: &str, wait: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + wait;
    while !check().await {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// 위트니스까지 세 노드가 모두 투표 멤버가 될 때까지 기다린다. 합류한 노드는 learner로 시작하고 리더가 나중에 올린다 —
/// 위트니스를 올리기 전에 A(리더)를 죽이면 투표 멤버가 {A, B}뿐이라 B 혼자로는 과반수가 없어 복구가 영영 오지 않는다
/// (CI linux-kvm에서 `the_leader_restarts_…`가 그렇게 실패했다). 두 일반 노드가 본 멤버십이 모두 셋이어야 한다.
async fn three_voters(nodes: &[&Daemon]) {
    eventually("three voting members", || async {
        let mut ok = true;
        for d in nodes {
            let status = d.ctl_json(&["cluster", "status"]).await;
            ok &= status["members"]
                .as_array()
                .is_some_and(|m| m.len() == 3 && m.iter().all(|m| m["voter"] == true));
        }
        ok
    })
    .await;
}

/// 프로세스가 살아 있는지
fn alive(pid: u64) -> bool {
    test_kill_process(Pid::from_raw(pid as i32).unwrap()).is_ok()
}

/// 명령줄에 `pattern`이 든 프로세스가 있는지(그 노드의 VM 실행 디렉터리로 그 노드의 QEMU를 찾는다)
fn process_with(pattern: &Path) -> bool {
    Command::new("pgrep")
        .arg("-f")
        .arg(pattern)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run pgrep")
        .success()
}

/// 이 시험이 띄운 QEMU 하나를 pid로 kill -9 하고 사라질 때까지 기다린다.
async fn kill_qemu(pid: u64) {
    let _ = kill_process(Pid::from_raw(pid as i32).unwrap(), Signal::KILL);
    eventually(&format!("QEMU {pid} gone"), || async { !alive(pid) }).await;
}

/// 노드 이름 → id
async fn node_id(c: &Client, name: &str) -> String {
    c.get(&format!("/nodes/{name}")).await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// 노드 `node`에서 도는 VM의 QEMU pid
async fn running_pid(c: &Client, vm: &str, node: &str) -> u64 {
    let deadline = Instant::now() + RECOVER_WAIT;
    loop {
        if let Ok(v) = c.get(&format!("/vms/{vm}")).await
            && v["status"]["phase"] == "running"
            && v["status"]["node"] == node
            && let Some(pid) = v["status"]["pid"].as_u64()
        {
            return pid;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for vm {vm} running on {node}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test]
async fn the_leader_restarts_an_ha_vm_of_a_dead_node_on_another_node() {
    let daemon = |name: &str| Daemon::with_hypervisor(name, CONFIG, "systemd_scope = false");
    let mut a = daemon("node-a");
    let mut b = daemon("node-b");
    let mut w = Daemon::witness("wit");
    a.start().await;
    b.start().await;
    w.start().await;
    a.init("ha").await;
    a.login().await;
    let url = a.join_url.clone().unwrap();
    b.join(&url).await.unwrap();
    b.login_with(
        a.admin_password.as_deref().unwrap(),
        a.ca_fingerprint.as_deref().unwrap(),
    )
    .await;
    let url = a.ctl(&["cluster", "join-token"]).await.unwrap();
    w.join(url.trim()).await.unwrap();
    let (ca, cb) = (client(&a), client(&b));
    // 두 일반 노드가 온라인이고 HA를 돌릴 수 있다(펜싱 설정을 등록했다).
    eventually("both nodes online and HA capable", || async {
        let nodes = ca.get("/nodes").await.unwrap();
        let nodes = nodes["items"].as_array().unwrap().clone();
        nodes.len() == 3
            && nodes.iter().all(|n| n["status"]["online"] == true)
            && nodes
                .iter()
                .filter(|n| n["spec"]["witness"] != true)
                .all(|n| n["status"]["ha"]["fencing"] == "process")
    })
    .await;
    three_voters(&[&a, &b]).await;
    let (id_a, id_b) = (node_id(&ca, "node-a").await, node_id(&ca, "node-b").await);

    // 두 노드가 같은 경로로 여는 공유 디렉터리 풀과 그 위의 디스크
    let shared = tempfile::Builder::new()
        .prefix("oplha")
        .tempdir_in("/tmp")
        .unwrap();
    a.ctl(&[
        "pool",
        "create",
        "shared",
        "--path",
        shared.path().to_str().unwrap(),
        "--shared",
    ])
    .await
    .unwrap();
    a.wait_pool_ready("shared").await;
    b.wait_pool_ready("shared").await;
    a.ctl(&[
        "volume", "create", "db-root", "--pool", "shared", "--size", "64M",
    ])
    .await
    .unwrap();

    // 실행 중인 VM의 HA는 켤 수 없으므로 만들 때 켠다. HA 아닌 VM은 디스크 없이 둔다.
    a.ctl(&[
        "vm",
        "create",
        "db",
        "--memory",
        "256",
        "--disk",
        "db-root",
        "--node",
        "node-a",
        "--ha",
        "--restart",
        "on-failure",
        "--start",
    ])
    .await
    .unwrap();
    a.ctl(&[
        "vm", "create", "plain", "--memory", "256", "--node", "node-a", "--start",
    ])
    .await
    .unwrap();
    let db_pid = running_pid(&ca, "db", &id_a).await;
    let plain_pid = running_pid(&ca, "plain", &id_a).await;

    // 노드 A가 죽는다: opld를 먼저(QEMU를 다시 띄우지 않게), 그 다음 이 시험이 띄운 A의 QEMU들
    a.kill();
    kill_qemu(db_pid).await;
    kill_qemu(plain_pid).await;

    // 리더(B, 위트니스와 과반수)가 A의 리스가 끝난 것을 보고 HA VM을 B로 옮겨 켠다.
    eventually_within("HA VM running on node B", RECOVER_WAIT, || async {
        let Ok(vm) = cb.get("/vms/db").await else {
            return false;
        };
        vm["spec"]["node"] == id_b.as_str()
            && vm["status"]["phase"] == "running"
            && vm["status"]["node"] == id_b.as_str()
    })
    .await;
    let recovered_pid = running_pid(&cb, "db", &id_b).await;
    assert_ne!(recovered_pid, db_pid);
    assert!(alive(recovered_pid));

    // 기록 Task: A에서 B로, 처음부터 성공
    let vm_db = cb.get("/vms/db").await.unwrap();
    let db_id = vm_db["id"].as_str().unwrap().to_string();
    let tasks = cb.get("/tasks").await.unwrap();
    let records: Vec<&Value> = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["spec"]["op"]["kind"] == "vm-ha-recover")
        .collect();
    assert_eq!(records.len(), 1, "{tasks}");
    let record = records[0];
    assert_eq!(record["spec"]["op"]["from"], id_a.as_str(), "{record}");
    assert_eq!(record["spec"]["target"], vm_db["id"], "{record}");
    assert_eq!(record["spec"]["node"], id_b.as_str(), "{record}");
    assert_eq!(record["status"]["state"], "succeeded", "{record}");

    // HA 아닌 VM은 A에 남는다.
    let plain = cb.get("/vms/plain").await.unwrap();
    assert_eq!(plain["spec"]["node"], id_a.as_str(), "{plain}");

    // A를 다시 띄워도 HA VM은 B에서 그대로 돈다(A는 그 VM의 QEMU를 띄우지 않는다).
    a.start().await;
    eventually_within("node A back online", RECOVER_WAIT, || async {
        let Ok(node) = cb.get("/nodes/node-a").await else {
            return false;
        };
        node["status"]["online"] == true
    })
    .await;
    // A의 워커가 자리를 잡을 동안 몇 번 본다. A가 옛 상태로 잠깐 쓴 status("waiting for the cluster
    // majority …", 노드 A)는 B의 워커가 곧 다시 쓰므로 status는 끝에 한 번 본다.
    for _ in 0..20 {
        let vm = cb.get("/vms/db").await.unwrap();
        assert_eq!(vm["spec"]["node"], id_b.as_str(), "{vm}");
        assert!(alive(recovered_pid));
        assert!(!process_with(&a.path("run").join("vm").join(&db_id)));
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(running_pid(&cb, "db", &id_b).await, recovered_pid);
    let plain = cb.get("/vms/plain").await.unwrap();
    assert_eq!(plain["spec"]["node"], id_a.as_str(), "{plain}");

    b.ctl(&["vm", "stop", "db", "--force"]).await.unwrap();
    b.ctl(&["vm", "stop", "plain", "--force"]).await.unwrap();
    b.ctl(&["vm", "delete", "db"]).await.unwrap();
    b.ctl(&["vm", "delete", "plain"]).await.unwrap();
    b.ctl(&["volume", "delete", "db-root"]).await.unwrap();
    b.ctl(&["pool", "delete", "shared"]).await.unwrap();
}

/// 되돌아가기 시험 노드의 `[hypervisor]`. HVF(macOS)는 마이그레이션을 거절하므로 이 Mac에서는 TCG다.
fn migrating_hypervisor() -> &'static str {
    if cfg!(target_os = "macos") {
        "systemd_scope = false\naccel = \"tcg\""
    } else {
        "systemd_scope = false"
    }
}

#[tokio::test]
async fn an_ha_vm_recovers_to_the_next_group_node_and_fails_back() {
    // 그룹 {A:1, B:2}의 HA VM은 B에 놓인다. B가 죽으면 A로 복구되고, B가 돌아와 리더가 30초 넘게 리스를
    // 본 뒤 B로 라이브 마이그레이션해 되돌아간다.
    let daemon = |name: &str, ports: &str| {
        Daemon::with_hypervisor(
            name,
            &format!("{CONFIG}[migration]\nports = \"{ports}\"\n"),
            migrating_hypervisor(),
        )
    };
    let mut a = daemon("node-a", "49630-49639");
    let mut b = daemon("node-b", "49640-49649");
    let mut w = Daemon::witness("wit");
    a.start().await;
    b.start().await;
    w.start().await;
    a.init("ha-fb").await;
    a.login().await;
    let url = a.join_url.clone().unwrap();
    b.join(&url).await.unwrap();
    b.login_with(
        a.admin_password.as_deref().unwrap(),
        a.ca_fingerprint.as_deref().unwrap(),
    )
    .await;
    let url = a.ctl(&["cluster", "join-token"]).await.unwrap();
    w.join(url.trim()).await.unwrap();
    let ca = client(&a);
    eventually("both nodes online and HA capable", || async {
        let nodes = ca.get("/nodes").await.unwrap();
        let nodes = nodes["items"].as_array().unwrap().clone();
        nodes.len() == 3
            && nodes.iter().all(|n| n["status"]["online"] == true)
            && nodes
                .iter()
                .filter(|n| n["spec"]["witness"] != true)
                .all(|n| n["status"]["ha"]["fencing"] == "process")
    })
    .await;
    three_voters(&[&a, &b]).await;
    let (id_a, id_b) = (node_id(&ca, "node-a").await, node_id(&ca, "node-b").await);

    let shared = tempfile::Builder::new()
        .prefix("oplhafb")
        .tempdir_in("/tmp")
        .unwrap();
    a.ctl(&[
        "pool",
        "create",
        "shared",
        "--path",
        shared.path().to_str().unwrap(),
        "--shared",
    ])
    .await
    .unwrap();
    a.wait_pool_ready("shared").await;
    b.wait_pool_ready("shared").await;
    a.ctl(&[
        "volume", "create", "db-root", "--pool", "shared", "--size", "64M",
    ])
    .await
    .unwrap();
    a.ctl(&[
        "ha-group", "create", "g", "--node", "node-a:1", "--node", "node-b:2",
    ])
    .await
    .unwrap();
    // 노드를 주지 않으면 스케줄러가 그룹 우선순위가 높은 B를 고른다.
    a.ctl(&[
        "vm",
        "create",
        "db",
        "--memory",
        "256",
        "--disk",
        "db-root",
        "--ha-group",
        "g",
        "--restart",
        "on-failure",
        "--start",
    ])
    .await
    .unwrap();
    let db_pid = running_pid(&ca, "db", &id_b).await;

    // B가 죽는다: A(위트니스와 과반수)가 A로 복구한다.
    b.kill();
    kill_qemu(db_pid).await;
    eventually_within("HA VM running on node A", RECOVER_WAIT, || async {
        let Ok(vm) = ca.get("/vms/db").await else {
            return false;
        };
        vm["spec"]["node"] == id_a.as_str()
            && vm["status"]["phase"] == "running"
            && vm["status"]["node"] == id_a.as_str()
    })
    .await;
    let recovered_pid = running_pid(&ca, "db", &id_a).await;

    // B가 돌아오면 30초 뒤 리더가 B로 라이브 마이그레이션한다.
    b.start().await;
    eventually_within("HA VM failed back to node B", RECOVER_WAIT, || async {
        let Ok(vm) = ca.get("/vms/db").await else {
            return false;
        };
        vm["spec"]["node"] == id_b.as_str()
            && vm["status"]["phase"] == "running"
            && vm["status"]["node"] == id_b.as_str()
    })
    .await;
    let tasks = ca.get("/tasks").await.unwrap();
    let migrations: Vec<&Value> = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["spec"]["op"]["kind"] == "vm-migrate")
        .collect();
    assert_eq!(migrations.len(), 1, "{tasks}");
    assert_eq!(migrations[0]["spec"]["node"], id_a.as_str());
    assert_eq!(migrations[0]["spec"]["op"]["node"], id_b.as_str());
    // 원본 QEMU는 마이그레이션 뒤 끝난다.
    eventually("source QEMU gone", || async { !alive(recovered_pid) }).await;
    // VM이 B에서 돌아도 Task가 끝나기 전에는 멈추기가 vm_busy다.
    let migration = format!("/tasks/{}", migrations[0]["id"].as_str().unwrap());
    eventually("failback migration task finished", || async {
        ca.get(&migration)
            .await
            .is_ok_and(|t| t["status"]["state"] == "succeeded")
    })
    .await;

    a.ctl(&["vm", "stop", "db", "--force"]).await.unwrap();
    a.ctl(&["vm", "delete", "db"]).await.unwrap();
    a.ctl(&["volume", "delete", "db-root"]).await.unwrap();
    a.ctl(&["pool", "delete", "shared"]).await.unwrap();
}

#[tokio::test]
async fn an_ha_vm_crashing_past_max_restart_is_relocated_to_another_node() {
    // 기본 정책(`max_restart` 1): A의 QEMU가 한 번 죽으면 A에서 다시 켜고, 두 번째에는 A의 reconciler가 옮겨
    // 달라고 해 리더가 B로 옮겨 켠다. 노드 장애가 아니므로 A는 살아 있다.
    let daemon = |name: &str| Daemon::with_hypervisor(name, CONFIG, "systemd_scope = false");
    let mut a = daemon("node-a");
    let mut b = daemon("node-b");
    let mut w = Daemon::witness("wit");
    a.start().await;
    b.start().await;
    w.start().await;
    a.init("ha-rl").await;
    a.login().await;
    let url = a.join_url.clone().unwrap();
    b.join(&url).await.unwrap();
    b.login_with(
        a.admin_password.as_deref().unwrap(),
        a.ca_fingerprint.as_deref().unwrap(),
    )
    .await;
    let url = a.ctl(&["cluster", "join-token"]).await.unwrap();
    w.join(url.trim()).await.unwrap();
    let ca = client(&a);
    eventually("both nodes online and HA capable", || async {
        let nodes = ca.get("/nodes").await.unwrap();
        let nodes = nodes["items"].as_array().unwrap().clone();
        nodes.len() == 3
            && nodes.iter().all(|n| n["status"]["online"] == true)
            && nodes
                .iter()
                .filter(|n| n["spec"]["witness"] != true)
                .all(|n| n["status"]["ha"]["fencing"] == "process")
    })
    .await;
    three_voters(&[&a, &b]).await;
    let (id_a, id_b) = (node_id(&ca, "node-a").await, node_id(&ca, "node-b").await);

    let shared = tempfile::Builder::new()
        .prefix("oplharl")
        .tempdir_in("/tmp")
        .unwrap();
    a.ctl(&[
        "pool",
        "create",
        "shared",
        "--path",
        shared.path().to_str().unwrap(),
        "--shared",
    ])
    .await
    .unwrap();
    a.wait_pool_ready("shared").await;
    b.wait_pool_ready("shared").await;
    a.ctl(&[
        "volume", "create", "db-root", "--pool", "shared", "--size", "64M",
    ])
    .await
    .unwrap();
    a.ctl(&[
        "vm", "create", "db", "--memory", "256", "--disk", "db-root", "--node", "node-a", "--ha",
        "--start",
    ])
    .await
    .unwrap();
    let first = running_pid(&ca, "db", &id_a).await;

    // 첫 크래시: A에서 다시 켠다.
    kill_qemu(first).await;
    let deadline = Instant::now() + RECOVER_WAIT;
    let second = loop {
        let pid = running_pid(&ca, "db", &id_a).await;
        if pid != first {
            break pid;
        }
        assert!(Instant::now() < deadline, "db not restarted on node A");
        tokio::time::sleep(Duration::from_millis(500)).await;
    };

    // 두 번째 크래시: B로 옮겨 켜고 옮긴 기록을 하나 남긴다.
    kill_qemu(second).await;
    eventually_within("HA VM relocated to node B", RECOVER_WAIT, || async {
        let Ok(vm) = ca.get("/vms/db").await else {
            return false;
        };
        vm["spec"]["node"] == id_b.as_str()
            && vm["status"]["phase"] == "running"
            && vm["status"]["node"] == id_b.as_str()
    })
    .await;
    let vm = ca.get("/vms/db").await.unwrap();
    assert_eq!(vm["spec"]["power"], "running", "{vm}");
    assert_eq!(
        vm["status"]["ha"]["relocations"].as_array().map(Vec::len),
        Some(1),
        "{vm}"
    );
    assert!(vm["status"]["ha"].get("relocate_from").is_none(), "{vm}");
    assert!(vm["status"]["ha"].get("error").is_none(), "{vm}");
    let pid = running_pid(&ca, "db", &id_b).await;
    assert!(alive(pid));

    a.ctl(&["vm", "stop", "db", "--force"]).await.unwrap();
    a.ctl(&["vm", "delete", "db"]).await.unwrap();
    a.ctl(&["volume", "delete", "db-root"]).await.unwrap();
    a.ctl(&["pool", "delete", "shared"]).await.unwrap();
}

/// 노드 A(설정 `extra_a`가 더해짐)·B와 위트니스로 클러스터를 만들고 두 노드가 HA를 돌릴 수 있을 때까지
/// 기다린다. A가 처음 노드이고 로그인돼 있다.
async fn ha_cluster(name: &str, extra_a: &str) -> (Daemon, Daemon, Daemon) {
    ha_cluster_with(name, CONFIG, extra_a).await
}

/// [`ha_cluster`]와 같고 두 노드의 설정이 `config`다.
async fn ha_cluster_with(name: &str, config: &str, extra_a: &str) -> (Daemon, Daemon, Daemon) {
    let mut a = Daemon::with_hypervisor(
        "node-a",
        &format!("{config}{extra_a}"),
        "systemd_scope = false",
    );
    let mut b = Daemon::with_hypervisor("node-b", config, "systemd_scope = false");
    let mut w = Daemon::witness("wit");
    a.start().await;
    b.start().await;
    w.start().await;
    a.init(name).await;
    a.login().await;
    let url = a.join_url.clone().unwrap();
    b.join(&url).await.unwrap();
    b.login_with(
        a.admin_password.as_deref().unwrap(),
        a.ca_fingerprint.as_deref().unwrap(),
    )
    .await;
    let url = a.ctl(&["cluster", "join-token"]).await.unwrap();
    w.join(url.trim()).await.unwrap();
    let ca = client(&a);
    eventually("both nodes online and HA capable", || async {
        let nodes = ca.get("/nodes").await.unwrap();
        let nodes = nodes["items"].as_array().unwrap().clone();
        nodes.len() == 3
            && nodes.iter().all(|n| n["status"]["online"] == true)
            && nodes
                .iter()
                .filter(|n| n["spec"]["witness"] != true)
                .all(|n| n["status"]["ha"]["fencing"] == "process")
    })
    .await;
    three_voters(&[&a, &b]).await;
    (a, b, w)
}

#[tokio::test]
async fn a_host_poweroff_with_failover_stops_the_ha_vm_and_another_node_runs_it() {
    // 호스트 끄기(`[test] host_shutdown`) + `failover`: A가 끝나기 전에 HA VM만 끄고, 리더가 B에서 켠다. HA 아닌
    // VM은 그대로 돈다.
    let (mut a, b, _w) = ha_cluster("ha-off", "[test]\nhost_shutdown = \"poweroff\"\n").await;
    let (ca, cb) = (client(&a), client(&b));
    let (id_a, id_b) = (node_id(&ca, "node-a").await, node_id(&ca, "node-b").await);
    a.ctl(&["settings", "set", "shutdown_policy=failover"])
        .await
        .unwrap();
    let shared = tempfile::Builder::new()
        .prefix("oplhaoff")
        .tempdir_in("/tmp")
        .unwrap();
    a.ctl(&[
        "pool",
        "create",
        "shared",
        "--path",
        shared.path().to_str().unwrap(),
        "--shared",
    ])
    .await
    .unwrap();
    a.wait_pool_ready("shared").await;
    b.wait_pool_ready("shared").await;
    a.ctl(&[
        "volume", "create", "db-root", "--pool", "shared", "--size", "64M",
    ])
    .await
    .unwrap();
    a.ctl(&[
        "vm", "create", "db", "--memory", "256", "--disk", "db-root", "--node", "node-a", "--ha",
        "--start",
    ])
    .await
    .unwrap();
    a.ctl(&[
        "vm", "create", "plain", "--memory", "256", "--node", "node-a", "--start",
    ])
    .await
    .unwrap();
    let db_pid = running_pid(&ca, "db", &id_a).await;
    let plain_pid = running_pid(&ca, "plain", &id_a).await;

    // SIGTERM: A가 끝났을 때 HA VM의 QEMU는 이미 꺼졌다.
    a.stop();
    assert!(!alive(db_pid), "the HA VM still runs after node A stopped");
    assert!(alive(plain_pid));
    eventually("node A marked failover and offline", || async {
        let node = cb.get("/nodes/node-a").await.unwrap();
        node["status"]["shutdown"]["action"] == "failover" && node["status"]["online"] == false
    })
    .await;

    eventually_within("HA VM running on node B", RECOVER_WAIT, || async {
        let Ok(vm) = cb.get("/vms/db").await else {
            return false;
        };
        vm["spec"]["node"] == id_b.as_str()
            && vm["status"]["phase"] == "running"
            && vm["status"]["node"] == id_b.as_str()
    })
    .await;
    let plain = cb.get("/vms/plain").await.unwrap();
    assert_eq!(plain["spec"]["node"], id_a.as_str(), "{plain}");

    kill_qemu(plain_pid).await;
    b.ctl(&["vm", "stop", "db", "--force"]).await.unwrap();
    b.ctl(&["vm", "delete", "db"]).await.unwrap();
    b.ctl(&["volume", "delete", "db-root"]).await.unwrap();
    b.ctl(&["pool", "delete", "shared"]).await.unwrap();
}

#[tokio::test]
async fn a_host_reboot_with_the_default_policy_freezes_the_ha_vm_on_its_node() {
    // 호스트 재부팅 + 기본 정책(`conditional` → `freeze`): A가 HA VM을 끄고 얼린 표시를 남긴다. 리더는
    // `recover_after`가 지나도 옮기지 않고, A가 돌아오면 A에서 다시 켠다.
    let (mut a, b, _w) = ha_cluster("ha-reboot", "[test]\nhost_shutdown = \"reboot\"\n").await;
    let (ca, cb) = (client(&a), client(&b));
    let id_a = node_id(&ca, "node-a").await;
    a.ctl(&[
        "vm", "create", "db", "--memory", "256", "--node", "node-a", "--ha", "--start",
    ])
    .await
    .unwrap();
    let db_pid = running_pid(&ca, "db", &id_a).await;

    a.stop();
    assert!(!alive(db_pid), "the HA VM still runs after node A stopped");
    eventually("node A frozen and offline", || async {
        let node = cb.get("/nodes/node-a").await.unwrap();
        node["status"]["shutdown"]["action"] == "freeze" && node["status"]["online"] == false
    })
    .await;

    // recover_after(4초)와 리더 선거를 넉넉히 넘겨도 그대로다.
    let until = Instant::now() + Duration::from_secs(25);
    while Instant::now() < until {
        let vm = cb.get("/vms/db").await.unwrap();
        assert_eq!(vm["spec"]["node"], id_a.as_str(), "{vm}");
        assert_eq!(vm["spec"]["power"], "running", "{vm}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let tasks = cb.get("/tasks").await.unwrap();
    assert!(
        !tasks["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["spec"]["op"]["kind"] == "vm-ha-recover"),
        "{tasks}"
    );

    // A가 돌아오면 표시를 지우고 A에서 다시 켠다.
    // (꺼질 때 reconciler가 멈춰 있어 status는 옛 pid를 담고 있다.)
    a.start().await;
    let deadline = Instant::now() + RECOVER_WAIT;
    let pid = loop {
        let pid = running_pid(&cb, "db", &id_a).await;
        if pid != db_pid {
            break pid;
        }
        assert!(Instant::now() < deadline, "db not started again on node A");
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    assert!(alive(pid));
    let node = cb.get("/nodes/node-a").await.unwrap();
    assert!(node["status"].get("shutdown").is_none(), "{node}");

    a.ctl(&["vm", "stop", "db", "--force"]).await.unwrap();
    a.ctl(&["vm", "delete", "db"]).await.unwrap();
}

#[tokio::test]
async fn a_host_poweroff_with_migrate_drains_the_node_before_stopping() {
    // 호스트 끄기 + `migrate`: A가 끝나기 전에 유지보수로 바꾸고 비우기로 HA VM을 B로 라이브 마이그레이션한다.
    // A가 돌아오면 정책이 켠 유지보수를 끈다(이 Mac에서는 TCG).
    let daemon = |name: &str, extra: &str, ports: &str| {
        Daemon::with_hypervisor(
            name,
            &format!("{CONFIG}{extra}[migration]\nports = \"{ports}\"\n"),
            migrating_hypervisor(),
        )
    };
    let mut a = daemon(
        "node-a",
        "[test]\nhost_shutdown = \"poweroff\"\n",
        "49650-49659",
    );
    let mut b = daemon("node-b", "", "49660-49669");
    let mut w = Daemon::witness("wit");
    a.start().await;
    b.start().await;
    w.start().await;
    a.init("ha-mig").await;
    a.login().await;
    let url = a.join_url.clone().unwrap();
    b.join(&url).await.unwrap();
    b.login_with(
        a.admin_password.as_deref().unwrap(),
        a.ca_fingerprint.as_deref().unwrap(),
    )
    .await;
    let url = a.ctl(&["cluster", "join-token"]).await.unwrap();
    w.join(url.trim()).await.unwrap();
    let (ca, cb) = (client(&a), client(&b));
    eventually("both nodes online and HA capable", || async {
        let nodes = ca.get("/nodes").await.unwrap();
        let nodes = nodes["items"].as_array().unwrap().clone();
        nodes.len() == 3
            && nodes.iter().all(|n| n["status"]["online"] == true)
            && nodes
                .iter()
                .filter(|n| n["spec"]["witness"] != true)
                .all(|n| n["status"]["ha"]["fencing"] == "process")
    })
    .await;
    three_voters(&[&a, &b]).await;
    let (id_a, id_b) = (node_id(&ca, "node-a").await, node_id(&ca, "node-b").await);
    a.ctl(&["settings", "set", "shutdown_policy=migrate"])
        .await
        .unwrap();
    let shared = tempfile::Builder::new()
        .prefix("oplhamig")
        .tempdir_in("/tmp")
        .unwrap();
    a.ctl(&[
        "pool",
        "create",
        "shared",
        "--path",
        shared.path().to_str().unwrap(),
        "--shared",
    ])
    .await
    .unwrap();
    a.wait_pool_ready("shared").await;
    b.wait_pool_ready("shared").await;
    a.ctl(&[
        "volume", "create", "db-root", "--pool", "shared", "--size", "64M",
    ])
    .await
    .unwrap();
    a.ctl(&[
        "vm", "create", "db", "--memory", "256", "--disk", "db-root", "--node", "node-a", "--ha",
        "--start",
    ])
    .await
    .unwrap();
    let db_pid = running_pid(&ca, "db", &id_a).await;

    // SIGTERM: A가 끝나기 전에 HA VM이 B로 옮겨 가 돈다(복구가 아니라 마이그레이션).
    a.stop();
    assert!(!alive(db_pid));
    eventually("HA VM assigned to node B", || async {
        cb.get("/vms/db").await.unwrap()["spec"]["node"] == id_b.as_str()
    })
    .await;
    let pid = running_pid(&cb, "db", &id_b).await;
    assert!(alive(pid));
    let tasks = cb.get("/tasks").await.unwrap();
    let kinds: Vec<&Value> = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["spec"]["op"]["kind"])
        .collect();
    assert!(kinds.iter().any(|k| *k == "node-drain"), "{tasks}");
    assert!(kinds.iter().any(|k| *k == "vm-migrate"), "{tasks}");
    assert!(!kinds.iter().any(|k| *k == "vm-ha-recover"), "{tasks}");
    eventually("node A marked migrate and in maintenance", || async {
        let node = cb.get("/nodes/node-a").await.unwrap();
        node["status"]["shutdown"]["action"] == "migrate"
            && node["status"]["shutdown"]["maintenance"] == true
            && node["spec"]["maintenance"] == true
            && node["status"]["online"] == false
    })
    .await;

    // A가 돌아오면 표시를 지우고 정책이 켠 유지보수를 끈다.
    a.start().await;
    eventually("node A back without maintenance", || async {
        let node = cb.get("/nodes/node-a").await.unwrap();
        node["status"]["online"] == true
            && node["spec"]["maintenance"] == false
            && node["status"].get("shutdown").is_none()
    })
    .await;

    b.ctl(&["vm", "stop", "db", "--force"]).await.unwrap();
    b.ctl(&["vm", "delete", "db"]).await.unwrap();
    b.ctl(&["volume", "delete", "db-root"]).await.unwrap();
    b.ctl(&["pool", "delete", "shared"]).await.unwrap();
}

/// `fast` 프로필의 노드: 프로세스 펜싱과 프로필만 정한다(리스 10초, recover_after 10 + 2 = 12초, 갱신 1초). 계획 117부터
/// 링크가 하나뿐인 노드의 기본은 `safe`라 `fast`를 적는다.
const FAST_CONFIG: &str =
    "[reconciler]\nacpi_timeout_secs = 5\n[ha]\nfencing = \"process\"\nprofile = \"fast\"\n";

/// `fast` 프로필에서 노드 장애부터 다른 노드에서 VM이 켜지기까지의 한도(설계 §8.1)
const FAST_RECOVERY: Duration = Duration::from_secs(25);

/// 제어 소켓의 시험 고리(`POST /v1/test/…`)를 부른다.
async fn test_hook(d: &Daemon, path: &str) {
    let http = reqwest::Client::builder()
        .unix_socket(d.path("opld.sock"))
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let resp = http
        .post(format!("http://opld/v1/test/{path}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::NO_CONTENT, "{path}");
}

/// pid에 신호를 보낸다.
fn signal(pid: u64, sig: Signal) {
    kill_process(Pid::from_raw(pid as i32).unwrap(), sig).unwrap();
}

#[tokio::test]
async fn recovery_takes_at_most_25s_with_the_fast_profile() {
    // 리더가 아닌 노드에서 도는 HA VM을 세 가지 장애에서 리더가 다른 노드로 옮겨 켜기까지 잰다. 리스 갱신이 끊긴
    // 뒤 recover_after(12초) + 리더의 틱 + QEMU 시작이다. 디스크 없는 VM을 쓴다: 같은 호스트의 공유 디렉터리
    // 디스크는 SIGSTOP한 QEMU가 이미지 잠금을 쥐고 있어 다른 노드가 켤 수 없다(실제로는 다른 호스트라 펜싱된
    // 노드의 잠금이 남지 않는다). 장애 뒤 다시 이어진 노드의 리더가 바뀔 수 있으므로 회차마다 리더가 아닌
    // 노드를 장애 노드로 고른다(위트니스는 리더가 되지 않는다).
    let (a, b, _w) = ha_cluster_with("ha-fast", FAST_CONFIG, "").await;
    let mut nodes = [a, b];
    let clients = [client(&nodes[0]), client(&nodes[1])];
    let ids = [
        node_id(&clients[0], "node-a").await,
        node_id(&clients[0], "node-b").await,
    ];
    let mut took = Vec::new();
    for (round, fault) in ["kill -9", "isolate", "SIGSTOP"].into_iter().enumerate() {
        let deadline = Instant::now() + RECOVER_WAIT;
        let leader = loop {
            if let Ok(c) = clients[0].get("/cluster").await
                && let Some(leader) = c["leader"].as_str()
            {
                break leader.to_string();
            }
            assert!(Instant::now() < deadline, "no leader");
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        let survivor = ids.iter().position(|id| *id == leader).unwrap();
        let victim = 1 - survivor;
        let (cs, sid, vid) = (&clients[survivor], &ids[survivor], &ids[victim]);
        let vname = nodes[victim].name.clone();
        let vm = format!("fast{round}");
        nodes[survivor]
            .ctl(&[
                "vm", "create", &vm, "--memory", "256", "--node", &vname, "--ha", "--start",
            ])
            .await
            .unwrap();
        let qemu = running_pid(cs, &vm, vid).await;
        let opld = u64::from(nodes[victim].pid().unwrap());

        let start = Instant::now();
        match fault {
            // 노드가 죽는다: opld를 먼저(QEMU를 다시 띄우지 않게), 그 다음 그 QEMU
            "kill -9" => {
                nodes[victim].kill();
                kill_qemu(qemu).await;
            }
            // 노드 간 통신만 끊긴다: 장애 노드가 리스를 잃고 스스로 QEMU를 끈다.
            "isolate" => test_hook(&nodes[victim], "isolate").await,
            // 노드가 멈춘다(opld와 QEMU 모두)
            _ => {
                signal(opld, Signal::STOP);
                signal(qemu, Signal::STOP);
            }
        }
        let deadline = start + RECOVER_WAIT;
        loop {
            if let Ok(v) = cs.get(&format!("/vms/{vm}")).await
                && v["spec"]["node"] == sid.as_str()
                && v["status"]["phase"] == "running"
                && v["status"]["node"] == sid.as_str()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{fault}: {vm} did not start on the other node"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let elapsed = start.elapsed();
        eprintln!("HA recovery after {fault} of {vname}: {elapsed:?}");
        took.push((fault, elapsed));

        // 장애 노드를 되살린다. 리스를 잃은 노드는 이어진 뒤에도 옛 QEMU를 끈 채 둔다.
        match fault {
            "kill -9" => nodes[victim].start().await,
            "isolate" => {
                eventually("the isolated node fenced its QEMU", || async {
                    !alive(qemu)
                })
                .await;
                test_hook(&nodes[victim], "heal").await;
            }
            _ => {
                signal(opld, Signal::CONT);
                signal(qemu, Signal::CONT);
                eventually_within("the resumed node fenced its QEMU", RECOVER_WAIT, || async {
                    !alive(qemu)
                })
                .await;
            }
        }
        eventually_within("the failed node back online", RECOVER_WAIT, || async {
            let Ok(node) = cs.get(&format!("/nodes/{vname}")).await else {
                return false;
            };
            node["status"]["online"] == true && node["status"]["ha"]["fencing"] == "process"
        })
        .await;
        assert!(!alive(qemu));
        let v = cs.get(&format!("/vms/{vm}")).await.unwrap();
        assert_eq!(v["spec"]["node"], sid.as_str(), "{v}");
        nodes[survivor]
            .ctl(&["vm", "stop", &vm, "--force"])
            .await
            .unwrap();
        nodes[survivor].ctl(&["vm", "delete", &vm]).await.unwrap();
    }
    for (fault, elapsed) in took {
        assert!(
            elapsed <= FAST_RECOVERY,
            "recovery after {fault} took {elapsed:?}"
        );
    }
}

#[tokio::test]
async fn a_power_fence_command_recovers_without_waiting_for_recover_after() {
    // 두 노드가 알리는 recover_after는 10 + 300 = 310초다. 리더가 아닌 노드를 망에서 떼면 리더가 fence_after(10초)
    // 뒤 그 노드의 명령 방법으로 끄고(그 노드의 opld와 QEMU를 kill -9) 꺼짐을 확인한 뒤 곧바로 옮긴다.
    let config = format!("{FAST_CONFIG}[test]\nrecover_margin_secs = 300\n");
    let (a, b, _w) = ha_cluster_with("ha-power", &config, "").await;
    let mut nodes = [a, b];
    let ca = client(&nodes[0]);
    let ids = [node_id(&ca, "node-a").await, node_id(&ca, "node-b").await];
    let node = ca.get("/nodes/node-a").await.unwrap();
    assert_eq!(node["status"]["ha"]["recover_after_secs"], 310, "{node}");
    let deadline = Instant::now() + RECOVER_WAIT;
    let leader = loop {
        if let Ok(c) = ca.get("/cluster").await
            && let Some(leader) = c["leader"].as_str()
        {
            break leader.to_string();
        }
        assert!(Instant::now() < deadline, "no leader");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let survivor = ids.iter().position(|id| *id == leader).unwrap();
    let victim = 1 - survivor;
    let cs = client(&nodes[survivor]);
    let (sid, vid) = (&ids[survivor], &ids[victim]);
    let vname = nodes[victim].name.clone();
    nodes[survivor]
        .ctl(&[
            "vm", "create", "pf", "--memory", "256", "--node", &vname, "--ha", "--start",
        ])
        .await
        .unwrap();
    let qemu = running_pid(&cs, "pf", vid).await;
    let opld = nodes[victim].pid().unwrap();

    // 끄기: 그 노드의 opld와 QEMU를 kill -9 하고 표시 파일을 만든다. 전원은 표시 파일이 있으면 off다.
    let dir = tempfile::tempdir().unwrap();
    let mark = dir.path().join("off");
    let fence = serde_json::json!({ "methods": [{
        "kind": "command",
        "off": format!("kill -9 {opld} 2>/dev/null; kill -9 {qemu} 2>/dev/null; touch {}", mark.display()),
        "status": format!("if [ -f {} ]; then echo off; else echo on; fi", mark.display()),
    }] });
    let file = dir.path().join("fence.json");
    std::fs::write(&file, fence.to_string()).unwrap();
    nodes[survivor]
        .ctl(&["node", "fence", "set", &vname, "-f", file.to_str().unwrap()])
        .await
        .unwrap();

    let start = Instant::now();
    test_hook(&nodes[victim], "isolate").await;
    let deadline = start + Duration::from_secs(60);
    loop {
        if let Ok(v) = cs.get("/vms/pf").await
            && v["spec"]["node"] == sid.as_str()
            && v["status"]["phase"] == "running"
            && v["status"]["node"] == sid.as_str()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "pf did not start on the other node within 60s"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!(
        "HA recovery with power fencing of {vname}: {:?}",
        start.elapsed()
    );
    // 끄기 명령이 돌았다(opld는 이 시험의 자식이라 거두기 전까지 남아 보인다).
    assert!(mark.exists());
    assert!(!alive(qemu));
    let tasks = cs.get("/tasks").await.unwrap();
    let power_off: Vec<&Value> = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["spec"]["op"]["kind"] == "node-power-off")
        .collect();
    assert_eq!(power_off.len(), 1, "{tasks}");
    assert_eq!(power_off[0]["spec"]["target"], vid.as_str());
    assert_eq!(power_off[0]["spec"]["op"]["method"], "command");
    assert_eq!(power_off[0]["spec"]["op"]["reason"], "lease expired");
    assert_eq!(power_off[0]["status"]["state"], "succeeded");
    // 끈 노드의 opld는 이미 끝났다(거둔다).
    nodes[victim].kill();
    nodes[survivor]
        .ctl(&["vm", "stop", "pf", "--force"])
        .await
        .unwrap();
    nodes[survivor].ctl(&["vm", "delete", "pf"]).await.unwrap();
}

/// 가짜 sysfs 트리에 인터페이스 `iface`를 만든다(`up`, carrier는 `carrier`).
fn fake_link(root: &Path, iface: &str, carrier: bool) {
    let dir = root.join("sys/class/net").join(iface);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("operstate"), "up\n").unwrap();
    std::fs::write(dir.join("carrier"), if carrier { "1\n" } else { "0\n" }).unwrap();
}

/// 노드가 보고한 검사 `check`의 상태(`status.checks`)
async fn check_state(c: &Client, node: &str, check: &str) -> Option<String> {
    let node = c.get(&format!("/nodes/{node}")).await.ok()?;
    node["status"]["checks"]
        .as_array()?
        .iter()
        .find(|r| r["name"] == check)
        .and_then(|r| r["state"].as_str())
        .map(str::to_string)
}

#[tokio::test]
async fn a_failing_storage_check_restarts_the_ha_vm_on_another_node() {
    // 두 노드는 각자의 가짜 sysfs에서 스토리지 망 인터페이스 `hcstor0`를 본다. B의 carrier가 떨어지면 grace(10초)
    // 뒤 리더가 B에 끄기 요청을 쓰고, B가 QEMU를 SIGKILL로 끈 뒤 옮겨 달라고 하면 리더가 A에서 켠다.
    let roots: Vec<tempfile::TempDir> = (0..2)
        .map(|_| {
            tempfile::Builder::new()
                .prefix("oplhc")
                .tempdir_in("/tmp")
                .unwrap()
        })
        .collect();
    for root in &roots {
        fake_link(root.path(), "hcstor0", true);
    }
    let daemon = |name: &str, root: &Path| {
        Daemon::with_hypervisor(
            name,
            &format!("{CONFIG}[test]\nhealth_root = \"{}\"\n", root.display()),
            "systemd_scope = false",
        )
    };
    let mut a = daemon("node-a", roots[0].path());
    let mut b = daemon("node-b", roots[1].path());
    let mut w = Daemon::witness("wit");
    a.start().await;
    b.start().await;
    w.start().await;
    a.init("ha-check").await;
    a.login().await;
    let url = a.join_url.clone().unwrap();
    b.join(&url).await.unwrap();
    b.login_with(
        a.admin_password.as_deref().unwrap(),
        a.ca_fingerprint.as_deref().unwrap(),
    )
    .await;
    let url = a.ctl(&["cluster", "join-token"]).await.unwrap();
    w.join(url.trim()).await.unwrap();
    let ca = client(&a);
    eventually("both nodes online and HA capable", || async {
        let nodes = ca.get("/nodes").await.unwrap();
        let nodes = nodes["items"].as_array().unwrap().clone();
        nodes.len() == 3
            && nodes.iter().all(|n| n["status"]["online"] == true)
            && nodes
                .iter()
                .filter(|n| n["spec"]["witness"] != true)
                .all(|n| n["status"]["ha"]["fencing"] == "process")
    })
    .await;
    three_voters(&[&a, &b]).await;
    let (id_a, id_b) = (node_id(&ca, "node-a").await, node_id(&ca, "node-b").await);

    let shared = tempfile::Builder::new()
        .prefix("oplhack")
        .tempdir_in("/tmp")
        .unwrap();
    a.ctl(&[
        "pool",
        "create",
        "shared",
        "--path",
        shared.path().to_str().unwrap(),
        "--shared",
    ])
    .await
    .unwrap();
    a.wait_pool_ready("shared").await;
    b.wait_pool_ready("shared").await;
    a.ctl(&[
        "volume", "create", "db-root", "--pool", "shared", "--size", "64M",
    ])
    .await
    .unwrap();
    a.ctl(&[
        "vm", "create", "db", "--memory", "256", "--disk", "db-root", "--node", "node-b", "--ha",
        "--start",
    ])
    .await
    .unwrap();
    let pid = running_pid(&ca, "db", &id_b).await;

    // 대응은 역할 기본(`restart_elsewhere`)
    a.ctl(&[
        "ha-check", "create", "stor", "--role", "storage", "--link", "hcstor0", "--grace", "10",
    ])
    .await
    .unwrap();
    eventually_within("both nodes report the check ok", RECOVER_WAIT, || async {
        check_state(&ca, "node-a", "stor").await.as_deref() == Some("ok")
            && check_state(&ca, "node-b", "stor").await.as_deref() == Some("ok")
    })
    .await;

    let start = Instant::now();
    fake_link(roots[1].path(), "hcstor0", false);
    eventually_within("db running on node A", Duration::from_secs(60), || async {
        let Ok(vm) = ca.get("/vms/db").await else {
            return false;
        };
        vm["spec"]["node"] == id_a.as_str()
            && vm["status"]["phase"] == "running"
            && vm["status"]["node"] == id_a.as_str()
    })
    .await;
    eprintln!(
        "restart elsewhere after a failing storage check: {:?}",
        start.elapsed()
    );
    assert!(!alive(pid), "B's QEMU {pid} is still running");
    assert_eq!(
        check_state(&ca, "node-b", "stor").await.as_deref(),
        Some("failing")
    );
    let vm = ca.get("/vms/db").await.unwrap();
    assert_eq!(vm["spec"]["power"], "running", "{vm}");
    assert_eq!(
        vm["status"]["ha"]["relocations"].as_array().map(Vec::len),
        Some(1),
        "{vm}"
    );
    assert!(vm["status"]["ha"].get("evict").is_none(), "{vm}");
    let tasks = ca.get("/tasks").await.unwrap();
    let records: Vec<&Value> = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["spec"]["op"]["kind"] == "ha-check")
        .collect();
    assert_eq!(records.len(), 1, "{tasks}");
    let record = records[0];
    assert_eq!(record["spec"]["target"], id_b.as_str(), "{record}");
    assert_eq!(record["spec"]["op"]["check"], "stor", "{record}");
    assert_eq!(
        record["spec"]["op"]["action"], "restart_elsewhere",
        "{record}"
    );
    assert_eq!(
        record["spec"]["op"]["vms"],
        serde_json::json!(["db"]),
        "{record}"
    );
    assert_eq!(record["status"]["state"], "succeeded", "{record}");

    a.ctl(&["ha-check", "delete", "stor"]).await.unwrap();
    a.ctl(&["vm", "stop", "db", "--force"]).await.unwrap();
    a.ctl(&["vm", "delete", "db"]).await.unwrap();
    a.ctl(&["volume", "delete", "db-root"]).await.unwrap();
    a.ctl(&["pool", "delete", "shared"]).await.unwrap();
}

/// `qemu-io` 명령 하나를 qcow2 이미지에 실행하고 성공했는지 돌려준다. `read -P`는 패턴이 다르면 실패한다.
fn qemu_io(path: &Path, cmd: &str) -> bool {
    Command::new("qemu-io")
        .args(["-f", "qcow2", "-c", cmd])
        .arg(path)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run qemu-io")
        .success()
}

/// VM `vm`의 `status.replication`에서 노드 `node`(id)의 항목
async fn replica(c: &Client, vm: &str, node: &str) -> Value {
    let vm = c.get(&format!("/vms/{vm}")).await.unwrap();
    vm["status"]["replication"]
        .as_array()
        .and_then(|r| r.iter().find(|e| e["node"] == node))
        .cloned()
        .unwrap_or(Value::Null)
}

/// 노드마다 다른 경로의 로컬 디렉터리 풀(`a`는 A만, `b`는 B만)에 디스크를 둔 HA VM을 B의 풀 `b`로 복제해 두고(전체,
/// 꺼진 디스크에 둘째 무늬를 쓴 뒤 증분) A를 죽이면, 리더가 B의 복제본으로 켠다: 볼륨 기록이 B·풀 `b`로 바뀌고 복제
/// 방향이 뒤집혀(`spec.replication`이 A·풀 `a`) A의 항목은 `stale`이며, B의 디스크에 두 무늬가 있다. A가 돌아오면 다음
/// 회차가 A로 전체 복사해 `ready`가 된다. 복제 없는 로컬 디스크 HA VM은 이유를 남기고 A에 그대로 남는다. 예약이
/// 끼어들지 않게 스케줄러 틱을 늘린다.
#[tokio::test]
async fn an_ha_vm_with_local_disks_restarts_from_its_replica() {
    let config =
        format!("{CONFIG}[migration]\nports = \"60340-60349\"\n[replication]\ntick_secs = 3600\n");
    let (mut a, b, _w) = ha_cluster_with("ha-repl", &config, "").await;
    let (ca, cb) = (client(&a), client(&b));
    let (id_a, id_b) = (node_id(&ca, "node-a").await, node_id(&ca, "node-b").await);
    let dir = |prefix: &str| {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in("/tmp")
            .unwrap()
    };
    let (pa, pb) = (dir("oplhara"), dir("oplharb"));
    for (name, path, node) in [("a", &pa, &id_a), ("b", &pb, &id_b)] {
        a.ctl(&[
            "pool",
            "create",
            name,
            "--path",
            path.path().to_str().unwrap(),
            "--node",
            node,
        ])
        .await
        .unwrap();
    }
    a.wait_pool_ready("a").await;
    b.wait_pool_ready("b").await;
    for volume in ["web-root", "solo-root"] {
        a.ctl(&["volume", "create", volume, "--pool", "a", "--size", "64M"])
            .await
            .unwrap();
    }
    let volume = ca.get("/volumes/web-root").await.unwrap();
    let file = format!("{}.qcow2", volume["id"].as_str().unwrap());
    let (src, dst) = (pa.path().join(&file), pb.path().join(&file));
    assert!(qemu_io(&src, "write -P 0xab 0 1M"));
    a.ctl(&[
        "vm",
        "create",
        "web",
        "--memory",
        "256",
        "--disk",
        "web-root",
        "--node",
        "node-a",
        "--ha",
        "--replicate",
        "node-b,*/60,pool=b",
        "--start",
    ])
    .await
    .unwrap();
    a.ctl(&[
        "vm",
        "create",
        "solo",
        "--memory",
        "256",
        "--disk",
        "solo-root",
        "--node",
        "node-a",
        "--ha",
        "--start",
    ])
    .await
    .unwrap();
    running_pid(&ca, "web", &id_a).await;
    let out = a.ctl(&["vm", "replicate", "web"]).await.unwrap();
    assert!(
        out.starts_with("vm web: replicated to node-b (") && out.ends_with(", full)\n"),
        "{out}"
    );
    a.ctl(&["vm", "stop", "web", "--force"]).await.unwrap();
    assert!(qemu_io(&src, "write -P 0xcd 1M 64k"));
    a.ctl(&["vm", "start", "web"]).await.unwrap();
    let out = a.ctl(&["vm", "replicate", "web"]).await.unwrap();
    assert!(out.ends_with(", incremental)\n"), "{out}");
    let web_pid = running_pid(&ca, "web", &id_a).await;
    let solo_pid = running_pid(&ca, "solo", &id_a).await;

    // 노드 A가 죽는다: opld를 먼저, 그 다음 이 시험이 띄운 A의 QEMU들
    a.kill();
    kill_qemu(web_pid).await;
    kill_qemu(solo_pid).await;
    eventually_within(
        "HA VM running on node B from its replica",
        RECOVER_WAIT,
        || async {
            let Ok(vm) = cb.get("/vms/web").await else {
                return false;
            };
            vm["spec"]["node"] == id_b.as_str()
                && vm["status"]["phase"] == "running"
                && vm["status"]["node"] == id_b.as_str()
        },
    )
    .await;
    let vm = cb.get("/vms/web").await.unwrap();
    assert_eq!(
        vm["spec"]["replication"],
        serde_json::json!([{ "node": id_a, "schedule": "*/60", "pool": "a" }]),
        "{vm}"
    );
    assert_eq!(replica(&cb, "web", &id_a).await["state"], "stale", "{vm}");
    let volume = cb.get("/volumes/web-root").await.unwrap();
    assert_eq!(volume["spec"]["pool"], "b", "{volume}");
    assert_eq!(volume["status"]["node"], id_b.as_str(), "{volume}");
    // VM이 켜진 뒤에도 복제본으로 한 복구가 남는다(그 복제본의 시점과 함께).
    let recovery = &vm["status"]["last_recovery"];
    assert_eq!(recovery["from"], id_a.as_str(), "{vm}");
    assert_eq!(recovery["node"], id_b.as_str(), "{vm}");
    assert!(
        recovery["synced_at"].as_u64().is_some_and(|t| t > 0),
        "{vm}"
    );
    let out = b.ctl(&["vm", "replication", "web"]).await.unwrap();
    assert!(
        out.contains("last recovery: ")
            && out.contains("node-a failed; restarted on node-b from the replica taken at "),
        "{out}"
    );

    // 복제가 없는 로컬 디스크 HA VM은 옮길 곳이 없다는 이유와 함께 A에 남는다.
    eventually("the VM without a replica left with the reason", || async {
        let vm = cb.get("/vms/solo").await.unwrap();
        vm["status"]["last_error"]
            == "HA cannot find a node for this VM: disk \"solo-root\" is on node-local pool \"a\" \
                and has no ready replica on a live node"
    })
    .await;
    let solo = cb.get("/vms/solo").await.unwrap();
    assert_eq!(solo["spec"]["node"], id_a.as_str(), "{solo}");

    // B가 켠 디스크는 두 번째 회차까지 담은 복제본이다.
    b.ctl(&["vm", "stop", "web", "--force"]).await.unwrap();
    assert!(qemu_io(&dst, "read -P 0xab 0 1M"));
    assert!(qemu_io(&dst, "read -P 0xcd 1M 64k"));

    // A가 돌아오면 다음 회차가 A의 옛 원본 위에 전체 복사한다.
    a.start().await;
    eventually_within("node A back online", RECOVER_WAIT, || async {
        let Ok(node) = cb.get("/nodes/node-a").await else {
            return false;
        };
        node["status"]["online"] == true
    })
    .await;
    b.ctl(&["vm", "start", "web"]).await.unwrap();
    running_pid(&cb, "web", &id_b).await;
    let out = b.ctl(&["vm", "replicate", "web"]).await.unwrap();
    assert!(
        out.starts_with("vm web: replicated to node-a (") && out.ends_with(", full)\n"),
        "{out}"
    );
    let entry = replica(&cb, "web", &id_a).await;
    assert_eq!(entry["state"], "ready", "{entry}");
    // 다음 복제가 성공해도 복구 기록은 남는다.
    let vm = cb.get("/vms/web").await.unwrap();
    assert_eq!(vm["status"]["last_recovery"], *recovery, "{vm}");

    for vm in ["web", "solo"] {
        b.ctl(&["vm", "stop", vm, "--force"]).await.unwrap();
        b.ctl(&["vm", "delete", vm]).await.unwrap();
    }
    for volume in ["web-root", "solo-root"] {
        b.ctl(&["volume", "delete", volume]).await.unwrap();
    }
    b.ctl(&["pool", "delete", "a"]).await.unwrap();
    b.ctl(&["pool", "delete", "b"]).await.unwrap();
}

/// 실제 swtpm(`vtpm-it`): A에서 도는 HA TPM VM의 상태 사본을 B에 밀어 두고(`firmware_copies`), A가 죽으면 리더가 사본이
/// 있는 B에서 그 사본으로 켠다. B가 `firmware_node`가 된다.
#[cfg(feature = "vtpm-it")]
#[tokio::test]
async fn an_ha_tpm_vm_recovers_on_the_node_with_its_copy() {
    use sha2::{Digest, Sha256};

    let config = format!("{CONFIG}[test]\nfirmware_sync_secs = 2\n");
    let (mut a, b, _w) = ha_cluster_with("ha-tpm", &config, "").await;
    b.login_with(
        a.admin_password.as_deref().unwrap(),
        a.ca_fingerprint.as_deref().unwrap(),
    )
    .await;
    let (ca, cb) = (client(&a), client(&b));
    let (id_a, id_b) = (node_id(&ca, "node-a").await, node_id(&ca, "node-b").await);
    a.ctl(&[
        "vm",
        "create",
        "tpm",
        "--memory",
        "256",
        "--tpm",
        "on",
        "--node",
        "node-a",
        "--ha",
        "--restart",
        "on-failure",
        "--start",
    ])
    .await
    .unwrap();
    let pid = running_pid(&ca, "tpm", &id_a).await;
    let vm = ca.get("/vms/tpm").await.unwrap();
    let id: uuid::Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    let copy = orbivisor_driver::tpm_state_path(&b.data_dir(), id);
    // 사본은 지금 해시와 같아야 쓸 수 있다. 펌웨어가 상태를 고치는 동안은 사본이 다시 밀린다.
    eventually_within("a current TPM copy on node B", RECOVER_WAIT, || async {
        let vm = ca.get("/vms/tpm").await.unwrap();
        let status = &vm["status"];
        status["firmware_node"] == id_a.as_str()
            && status["firmware_copies"]
                .as_array()
                .is_some_and(|c| c.iter().any(|n| n == id_b.as_str()))
            && copy.exists()
            && status["tpm_sha256"].as_str()
                == Some(hex::encode(Sha256::digest(std::fs::read(&copy).unwrap())).as_str())
    })
    .await;

    a.kill();
    kill_qemu(pid).await;
    eventually_within("HA TPM VM running on node B", RECOVER_WAIT, || async {
        let Ok(vm) = cb.get("/vms/tpm").await else {
            return false;
        };
        vm["status"]["phase"] == "running" && vm["status"]["node"] == id_b.as_str()
    })
    .await;
    eventually_within("node B holds the TPM state", RECOVER_WAIT, || async {
        let vm = cb.get("/vms/tpm").await.unwrap();
        vm["status"]["firmware_node"] == id_b.as_str()
    })
    .await;
    let log = b.log();
    assert!(!log.contains("fetched the TPM state"), "{log}");

    b.ctl(&["vm", "stop", "tpm", "--force"]).await.unwrap();
    b.ctl(&["vm", "delete", "tpm"]).await.unwrap();
}
