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
    assert_eq!(
        vm.status.guest_tools.map(|t| t.state),
        Some(GuestToolsState::Pending)
    );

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
