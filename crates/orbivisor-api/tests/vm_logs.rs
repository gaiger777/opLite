//! 계획 138-2: `GET /vms/{key}/logs` — VM이 놓인 노드의 QEMU·직렬 로그 끝(가짜 하이퍼바이저의 `set_log`). 권한은 `vm.console`,
//! 감사 `vm.logs.read`(글 없음), 글은 비밀 같은 값을 가린다. 옛 노드에 있는 VM은 409 `node_too_old`, 꺼진 노드는 503.

mod common;

use std::time::{Duration, Instant};

use common::{Env, vm_request};
use orbivisor_types::audit::AuditQuery;
use orbivisor_types::node::{FEATURES, NodeSpec, NodeStatus, VM_SERIAL_LOG};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::VmSpec;
use orbivisor_types::vm_log::VmLogKind;
use reqwest::StatusCode;
use uuid::Uuid;

/// `name` VM을 노드 `node`에 두고 만든다(`machine`: virt·q35).
async fn create_vm(env: &Env, name: &str, node: Uuid, machine: &str) -> Uuid {
    let admin = env.admin().await;
    let mut body = vm_request(name);
    body["spec"]["node"] = node.to_string().into();
    body["spec"]["machine"] = machine.into();
    let (status, vm) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    serde_json::from_value(vm["id"].clone()).unwrap()
}

/// 클러스터 멤버가 아닌 다른 노드 리소스
async fn add_node(env: &Env, name: &str, online: bool, features: &[&str]) -> Uuid {
    let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    r.status.online = online;
    r.status.cpus = 4;
    r.status.memory_mib = 8192;
    r.status.features = features.iter().map(|f| f.to_string()).collect();
    env.cluster.create(&r).await.unwrap();
    r.id
}

#[tokio::test]
async fn reads_the_tail_of_a_local_log_and_masks_secrets() {
    let env = Env::start().await;
    let id = create_vm(&env, "web", env.node, "virt").await;
    env.hv.set_log(
        id,
        VmLogKind::Serial,
        "early line\nlogin: root password=hunter2\nready\n",
    );
    let admin = env.admin().await;

    let (status, body) = admin.get("/vms/web/logs?kind=serial").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["kind"], "serial");
    assert_eq!(body["exists"], true);
    assert_eq!(body["serial_port"], true);
    assert_eq!(body["truncated"], false);
    assert_eq!(body["node"], env.node.to_string());
    assert_eq!(
        body["text"],
        "early line\nlogin: root password=••••\nready\n"
    );
    assert!(!body.to_string().contains("hunter2"));

    // 끝만 — 잘린 첫 줄 조각은 뺀다.
    let (_, body) = admin.get("/vms/web/logs?kind=serial&tail_bytes=10").await;
    assert_eq!(body["text"], "ready\n");
    assert_eq!(body["truncated"], true);

    // 파일이 없으면 빈 글. 종류를 주지 않으면 QEMU 이번 실행이다.
    let (status, body) = admin.get("/vms/web/logs").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["kind"], "qemu");
    assert_eq!(body["exists"], false);
    assert_eq!(body["text"], "");
}

#[tokio::test]
async fn rejects_bad_parameters() {
    let env = Env::start().await;
    create_vm(&env, "web", env.node, "virt").await;
    let admin = env.admin().await;
    for query in [
        "kind=journal",
        "kind=../../etc/shadow",
        "tail_bytes=0",
        "tail_bytes=1048577",
        "path=/etc/shadow",
    ] {
        let (status, body) = admin.get(&format!("/vms/web/logs?{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
    }
    let (status, _) = admin.get("/vms/web/logs?tail_bytes=1048576").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_q35_vm_has_no_serial_port() {
    let env = Env::start().await;
    // q35 VM은 x86_64 노드에만 놓인다.
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.arch = Some(orbivisor_types::vm::Arch::X86_64);
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    create_vm(&env, "pc", env.node, "q35").await;
    let (status, body) = env
        .admin()
        .await
        .get("/vms/pc/logs?kind=serial_previous")
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["serial_port"], false);
    assert_eq!(body["exists"], false);
}

#[tokio::test]
async fn a_confidential_vm_does_not_record_its_serial_console() {
    let env = Env::start().await;
    let id = create_vm(&env, "cvm", env.node, "virt").await;
    // 제어기가 상태를 바꾸는 사이에 판이 오를 수 있어 될 때까지 다시 한다.
    loop {
        let current = env.cluster.get::<VmSpec>(id).unwrap().unwrap();
        let mut spec = current.spec.clone();
        spec.confidential = Some(orbivisor_types::cvm::CvmTech::SevSnp);
        if env
            .cluster
            .update_spec(id, Some(current.revision), current.labels.clone(), &spec)
            .await
            .is_ok()
        {
            break;
        }
    }
    let (status, body) = env.admin().await.get("/vms/cvm/logs?kind=serial").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["serial_port"], false);
}

#[tokio::test]
async fn needs_vm_console_and_is_audited_without_the_text() {
    let env = Env::start().await;
    let id = create_vm(&env, "web", env.node, "virt").await;
    env.hv.set_log(id, VmLogKind::Qemu, "qemu: secret stuff\n");
    // 보기만 있는 사용자는 콘솔도 로그도 못 본다.
    let viewer = env.user("viewer", "viewer").await;
    let (status, body) = viewer.get("/vms/web/logs").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let admin = env.admin().await;
    assert_eq!(admin.get("/vms/web/logs").await.0, StatusCode::OK);
    // 따라 보기의 되풀이는 다시 적지 않는다.
    assert_eq!(admin.get("/vms/web/logs").await.0, StatusCode::OK);
    let entries = audit_entries(&env, "vm.logs.read").await;
    assert_eq!(entries.len(), 1, "{entries:#?}");
    let e = &entries[0];
    assert_eq!(e.user.as_deref(), Some("admin"));
    assert_eq!(e.target.as_ref().unwrap().key, id.to_string());
    assert_eq!(e.detail.as_deref(), Some("vm=web kind=qemu"));
    assert!(!format!("{e:?}").contains("secret stuff"));
}

#[tokio::test]
async fn a_vm_on_an_old_or_offline_node_cannot_be_read() {
    let env = Env::start().await;
    let old: Vec<&str> = FEATURES
        .iter()
        .copied()
        .filter(|f| *f != VM_SERIAL_LOG)
        .collect();
    let old_node = add_node(&env, "node2", true, &old).await;
    create_vm(&env, "on-old", old_node, "virt").await;
    let off_node = add_node(&env, "node3", false, FEATURES).await;
    create_vm(&env, "on-off", off_node, "virt").await;
    let admin = env.admin().await;

    let (status, body) = admin.get("/vms/on-old/logs").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_too_old");
    let (status, body) = admin.get("/vms/on-off/logs").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "node_unreachable");
}

async fn audit_entries(env: &Env, action: &str) -> Vec<orbivisor_types::audit::AuditEntry> {
    let start = Instant::now();
    loop {
        let entries: Vec<_> = env
            .state
            .audit
            .read(AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: None,
                limit: 1000,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.action == action)
            .collect();
        if !entries.is_empty() || start.elapsed() > Duration::from_secs(5) {
            return entries;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
