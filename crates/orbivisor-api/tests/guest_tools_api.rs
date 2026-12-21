//! 게스트 도구 API(계획 96 §7): 다시 깔기(`pending`으로 되돌림, `install`이 아니면 400), 노드마다 도구 ISO 목록.

mod common;

use common::{Env, vm_request};
use orbivisor_types::guest_tools::{GuestToolsState, GuestToolsStatus, NodeGuestTools};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::json;

#[tokio::test]
async fn reinstall_resets_the_install_state() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut req = vm_request("web");
    req["spec"]["guest_agent"] = json!({ "install": true });
    req["spec"]["power"] = json!("stopped");
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 설치가 끝난 것으로 둔다.
    let vm = env.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    let mut st = vm.status.clone();
    st.guest_tools = Some(GuestToolsStatus {
        state: GuestToolsState::Done,
        since: 1,
        ..Default::default()
    });
    env.cluster
        .update_status::<VmSpec>(vm.id, &st)
        .await
        .unwrap();

    let (status, body) = admin
        .post("/vms/web/guest/tools/reinstall", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "pending");
    let vm = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    let tools = vm.status.guest_tools.unwrap();
    assert_eq!(tools.state, GuestToolsState::Pending);
    // 계획 141: 새 다시 깔기 표(16자 16진)를 함께 쓴다 — 청할 때마다 다르다.
    let first = tools.reinstall.unwrap();
    assert!(
        orbivisor_types::guest_tools::is_reinstall_token(&first),
        "{first}"
    );
    assert_eq!(body["reinstall"], first.as_str());
    let (status, body) = admin
        .post("/vms/web/guest/tools/reinstall", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let second = body["reinstall"].as_str().unwrap();
    assert!(orbivisor_types::guest_tools::is_reinstall_token(second));
    assert_ne!(second, first);

    // 읽기 권한으로는 못 한다.
    let viewer = env.user("v", "viewer").await;
    let (status, _) = viewer
        .post("/vms/web/guest/tools/reinstall", json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 옛 노드(`guest-tools-rerun` 모름)가 있으면 표 없이 지금처럼(409 아님)
    env.without_feature(orbivisor_types::node::GUEST_TOOLS_RERUN)
        .await;
    let (status, body) = admin
        .post("/vms/web/guest/tools/reinstall", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "pending");
    assert!(body.get("reinstall").is_none(), "{body}");
    let vm = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(vm.status.guest_tools.unwrap().reinstall, None);

    // 자동 설치가 아닌 VM은 400
    let (status, body) = admin.post("/vms", vm_request("plain")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .post("/vms/plain/guest/tools/reinstall", json!({}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("turn on guest_agent.install"),
        "{body}"
    );
}

#[tokio::test]
async fn guest_tools_are_listed_per_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.get("/guest-tools").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body[0]["tools"], json!(null), "{body}");
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.guest_tools = Some(NodeGuestTools {
        version: "1.0.0".into(),
        sha256: "ab".repeat(32),
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    let (status, body) = admin.get("/guest-tools").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body[0]["tools"]["version"], "1.0.0", "{body}");
    assert_eq!(body[0]["node"], node.name, "{body}");
}

/// 시험용 게스트 에이전트 소스: 에이전트 업데이트(계획 140)의 부름을 적고, `refuse`면 그 까닭으로 거절한다.
#[derive(Default)]
struct UpdatingGuest {
    calls: std::sync::Mutex<Vec<bool>>,
    refuse: std::sync::Mutex<Option<orbivisor_types::guest_tools::AgentUpdateRefusal>>,
}

#[async_trait::async_trait]
impl orbivisor_peer::GuestAgentSource for UpdatingGuest {
    async fn info(
        &self,
        _vm: uuid::Uuid,
        _refresh: bool,
    ) -> orbivisor_types::guest::GuestInfoResponse {
        orbivisor_types::guest::GuestInfoResponse {
            state: orbivisor_types::guest::GuestInfoState::Answered,
            info: None,
        }
    }

    async fn set_password(
        &self,
        _vm: uuid::Uuid,
        _user: &str,
        _password: &str,
    ) -> Result<(), orbivisor_peer::GuestAgentError> {
        Ok(())
    }

    async fn update_agent(
        &self,
        _vm: uuid::Uuid,
        dry_run: bool,
    ) -> Result<orbivisor_types::guest_tools::AgentUpdate, orbivisor_peer::GuestAgentError> {
        self.calls.lock().unwrap().push(dry_run);
        if let Some(why) = self.refuse.lock().unwrap().clone() {
            return Err(orbivisor_peer::GuestAgentError::UpdateRefused(why));
        }
        Ok(orbivisor_types::guest_tools::AgentUpdate {
            from: Some("0.1.0".into()),
            to: Some("0.1.1".into()),
        })
    }
}

/// 에이전트 업데이트(계획 140): 미리 보기로 할 수 있는지 본 뒤 Task를 만들고, Task가 옛 판 → 새 판을 남기며 자동 설치 상태의 판을
/// 고친다. 까닭마다 409 코드, 읽기 권한은 403, 옛 노드가 있으면 409 `cluster_upgrading`.
#[tokio::test]
async fn agent_update_runs_as_a_task_and_records_the_versions() {
    use orbivisor_types::guest_tools::AgentUpdateRefusal;
    let guest = std::sync::Arc::new(UpdatingGuest::default());
    let source = guest.clone();
    let env = Env::start_with_state(|s| s.guest = Some(source)).await;
    let admin = env.admin().await;
    let mut req = vm_request("web");
    req["spec"]["guest_agent"] = json!({ "install": true });
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.post("/vms/web/guest/tools/update", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_not_running");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let vm = env.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    let mut st = vm.status.clone();
    st.guest_tools = Some(GuestToolsStatus {
        state: GuestToolsState::Done,
        version: Some("0.1.0".into()),
        since: 1,
        ..Default::default()
    });
    env.cluster
        .update_status::<VmSpec>(vm.id, &st)
        .await
        .unwrap();

    // 읽기 권한으로는 못 한다.
    let viewer = env.user("v", "viewer").await;
    let (status, _) = viewer.post("/vms/web/guest/tools/update", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(guest.calls.lock().unwrap().is_empty());

    let (status, task) = admin.post("/vms/web/guest/tools/update", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"]["op"]["kind"], "vm-guest-agent-update",
        "{task}"
    );
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(
        task["status"]["error"], "guest agent 0.1.0 → 0.1.1",
        "{task}"
    );
    assert_eq!(*guest.calls.lock().unwrap(), [true, false]);
    let vm = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(
        vm.status.guest_tools.and_then(|t| t.version).as_deref(),
        Some("0.1.1")
    );

    // 할 수 없으면 Task를 만들지 않고 까닭마다 409
    for (why, code) in [
        (AgentUpdateRefusal::NoTools, "guest_tools_missing"),
        (
            AgentUpdateRefusal::Unsigned("orbivisor-guest-tools-0.1.1.iso".into()),
            "guest_tools_unsigned",
        ),
        (AgentUpdateRefusal::NotOrbivisor, "agent_update_unsupported"),
        (
            AgentUpdateRefusal::Unsupported("no release key".into()),
            "agent_update_unsupported",
        ),
    ] {
        *guest.refuse.lock().unwrap() = Some(why);
        let (status, body) = admin.post("/vms/web/guest/tools/update", json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], code, "{body}");
    }
    assert_eq!(guest.calls.lock().unwrap().len(), 6);

    // 감사: 받은 요청에 옛 판 → 새 판
    let deadline = std::time::Instant::now() + common::WAIT;
    loop {
        let entries = env
            .state
            .audit
            .read(orbivisor_types::audit::AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: None,
                limit: 1000,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap();
        let found = entries.iter().any(|e| {
            e.action == "POST /vms/{key}/guest/tools/update"
                && e.status == 202
                && e.detail.as_deref() == Some("vm guest tools update web 0.1.0 → 0.1.1")
        });
        if found {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{entries:#?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // 옛 노드가 있으면 VM을 찾기 전에 409
    env.without_feature(orbivisor_types::node::GUEST_AGENT_UPDATE)
        .await;
    let (status, body) = admin
        .post("/vms/no-such-vm/guest/tools/update", json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
}
