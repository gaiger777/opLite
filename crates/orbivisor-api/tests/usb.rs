//! VM에 USB 장치 붙이기(계획 187)의 요청 검사: 권한, 꽂힌 장치, 막힌 장치, 한 장치에 VM 하나, 메모리 스냅샷, 복제.

mod common;

use common::usb::{device, plug};
use common::{Client, Env, vm_request};
use orbivisor_types::usb::{UsbBlock, UsbState, VmUsbStatus};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn created(client: &Client, path: &str, body: Value) -> Value {
    let (status, body) = client.post(path, body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

/// 노드의 포트 `port`(일련번호 `serial`)의 장치를 쓰는 VM
fn usb_vm(env: &Env, name: &str, at: Value) -> Value {
    let mut usb = json!({ "node": env.node, "vendor_id": "0529", "product_id": "0001" });
    usb.as_object_mut()
        .unwrap()
        .extend(at.as_object().unwrap().clone());
    let mut req = vm_request(name);
    req["spec"]["usb"] = json!([usb]);
    req
}

#[tokio::test]
async fn a_usb_device_goes_to_one_vm_and_only_when_it_is_free() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut keyboard = device("1-9", None);
    keyboard.blocked = Some(UsbBlock::Console);
    let list = [device("1-1", Some("A")), device("1-2", None), keyboard];
    plug(&env.cluster, env.node, &list).await;
    let refused = |req: Value| {
        let admin = &admin;
        async move {
            let (status, body) = admin.post("/vms", req).await;
            assert!(status.is_client_error(), "{body}");
            body["code"].as_str().unwrap().to_string()
        }
    };

    let at = |v: Value| usb_vm(&env, "x", v);
    assert_eq!(refused(at(json!({ "port": "1-7" }))).await, "usb_not_found");
    assert_eq!(refused(at(json!({ "port": "1-9" }))).await, "usb_blocked");
    let both = at(json!({ "port": "1-1", "serial": "A" }));
    assert_eq!(refused(both).await, "invalid_request");

    created(
        &admin,
        "/vms",
        usb_vm(&env, "one", json!({ "serial": "A" })),
    )
    .await;
    // 같은 장치를 일련번호로도 포트로도 다시 주지 못한다.
    for other in [json!({ "serial": "A" }), json!({ "port": "1-1" })] {
        assert_eq!(refused(at(other)).await, "usb_in_use");
    }
    env.audit_written().await;
    let (_, audit) = admin.get("/audit").await;
    assert!(audit.to_string().contains("/0529:0001/A"), "{audit}");

    // 동시에 온 두 요청도 저장소의 독점 키로 막히게 한 장치는 한 꼴로만 가리킨다(Q-1992): 하나뿐인 일련번호가 있으면 그것.
    let spare = device("1-3", Some("B"));
    plug(&env.cluster, env.node, &[&list[..], &[spare]].concat()).await;
    assert_eq!(refused(at(json!({ "port": "1-3" }))).await, "usb_by_serial");

    // 뽑힌 뒤에도 VM의 다른 고치기는 된다.
    plug(&env.cluster, env.node, &list[1..]).await;
    let (_, vm) = admin.get("/vms/one").await;
    let mut spec = vm["spec"].clone();
    spec["memory_mib"] = json!(768);
    let (status, body) = admin.put("/vms/one", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn attaching_needs_usb_use_but_removing_does_not() {
    let env = Env::start().await;
    let admin = env.admin().await;
    plug(&env.cluster, env.node, &[device("1-1", Some("A"))]).await;
    let op = env.user("op", "operator").await;
    let (status, body) = (op.post("/vms", usb_vm(&env, "a", json!({ "serial": "A" })))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        "permission denied: giving a VM a USB device needs usb.use on its folder"
    );
    created(&admin, "/vms", usb_vm(&env, "a", json!({ "serial": "A" }))).await;
    let (_, vm) = op.get("/vms/a").await;
    let mut spec = vm["spec"].clone();
    spec["usb"] = json!([]);
    let (status, body) = op.put("/vms/a", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn memory_and_clones_do_not_take_the_device() {
    let env = Env::start().await;
    let admin = env.admin().await;
    plug(&env.cluster, env.node, &[device("1-1", Some("A"))]).await;
    created(&admin, "/vms", usb_vm(&env, "a", json!({ "serial": "A" }))).await;
    let snapshot = json!({ "name": "s", "memory": true });
    let (status, body) = admin.post("/vms/a/snapshots", snapshot).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "usb_state_not_savable");
    // 뗐지만 아직 게스트가 쥔 장치도 같다(Q-1994). 적지 않은 요청은 디스크만 담는다.
    let vm = env.cluster.get_by_name::<VmSpec>("a").unwrap().unwrap();
    let mut spec = vm.spec.clone();
    spec.usb.clear();
    let write = (env.cluster).update_spec(vm.id, None, vm.labels.clone(), &spec);
    write.await.unwrap();
    let mut status = vm.status.clone();
    status.usb = vec![VmUsbStatus {
        state: UsbState::Waiting,
        reason: Some("the guest has not released the device".into()),
    }];
    (env.cluster)
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    let snapshot = json!({ "name": "s", "memory": true });
    let (status, body) = admin.post("/vms/a/snapshots", snapshot).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "usb_state_not_savable");
    let (status, task) = admin.post("/vms/a/clone", json!({ "name": "b" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let b = env.cluster.get_by_name::<VmSpec>("b").unwrap().unwrap();
    assert!(b.spec.usb.is_empty());
}

/// 템플릿을 되돌리는 데는 `usb.use`가 들지 않으므로 장치를 돌려주지 않는다. 미리 확인도 만들기와 같은 답을 한다.
#[tokio::test]
async fn a_template_turned_back_into_a_vm_has_no_device() {
    let env = Env::start().await;
    let admin = env.admin().await;
    plug(&env.cluster, env.node, &[device("1-1", Some("A"))]).await;
    created(&admin, "/vms", usb_vm(&env, "a", json!({ "serial": "A" }))).await;
    let mut vm = env.cluster.get_by_name::<VmSpec>("a").unwrap().unwrap();
    vm.spec.template = true;
    let write = (env.cluster).update_spec(vm.id, None, vm.labels.clone(), &vm.spec);
    write.await.unwrap();
    let (status, task) = admin.delete("/vms/a/template").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let vm = env.cluster.get_by_name::<VmSpec>("a").unwrap().unwrap();
    assert!(!vm.spec.template && vm.spec.usb.is_empty());
}
