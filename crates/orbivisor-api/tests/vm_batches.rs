//! 계획 124: 여러 VM 한꺼번에 만들기 — `POST /vm-batch-checks`(미리 보기: 앞 대를 본 SDN 주소, 주소 모자람, LAN 고정 범위가
//! 다른 VM의 cloud-init 주소를 건너뜀, 할당량 합계, 아무것도 만들지 않음, 감사 없음)와 `POST /vm-batches`(Task가 대마다 볼륨·VM을
//! 만듦, 평문 비밀번호 없음, 나누기 규칙, 한 대 실패면 나머지는 만들고 `vm_batch_partial`, 끝나지 않은 묶음 3개면 409, 본문 모양
//! 400, 섞인 판 409).

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Client, Env, FakeStorage, WAIT};
use orbivisor_types::audit::AuditQuery;
use orbivisor_types::network::Network;
use orbivisor_types::node::VM_BATCH;
use orbivisor_types::placement::PlacementRuleSpec;
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

const GIB: u64 = 1 << 30;

async fn start() -> Env {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    env
}

async fn local_pool(env: &Env, admin: &Client, name: &str) {
    let dir = env.dir.path().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": name, "spec": { "backend": { "kind": "dir", "path": dir } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    env.pool_ready(name).await;
}

async fn sdn_network(env: &Env, name: &str, cidr: &str) {
    let net: Network = Resource::new(
        name,
        serde_json::from_value(json!({ "sdn": {}, "subnets": [{ "cidr": cidr }] })).unwrap(),
    );
    env.cluster.create(&net).await.unwrap();
}

async fn lan(admin: &Client) {
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "lan", "spec": { "bridge": "vmbr0" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn names(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("web-{i:02}")).collect()
}

/// 디스크 없는 작은 VM 묶음 본문(꺼진 채)
fn batch(n: usize, network: &str) -> Value {
    json!({
        "names": names(n),
        "spec": {
            "cpu": { "cores": 1 },
            "memory_mib": 256,
            "machine": "virt",
            "nics": [{ "network": network, "model": "virtio" }],
        },
    })
}

/// 새 디스크(`{name}-disk0`, 풀 `local`)가 붙은 묶음
fn with_disk(mut body: Value) -> Value {
    body["spec"]["disks"] = json!([{ "volume": "{name}-disk0", "bus": "virtio-blk" }]);
    body["volumes"] = json!([{ "name": "{name}-disk0",
        "spec": { "pool": "local", "size_bytes": GIB, "format": "qcow2" } }]);
    body
}

async fn preview(client: &Client, body: Value) -> Value {
    let (status, answer) = client.post("/vm-batch-checks", body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

fn codes(problems: &Value) -> Vec<(String, String)> {
    problems
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["at"].as_str().unwrap().to_string(),
                p["code"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn count<S: ResourceSpec>(env: &Env) -> usize {
    env.cluster.list::<S>().unwrap().1.len()
}

#[tokio::test]
async fn the_preview_gives_each_vm_its_own_address_and_creates_nothing() {
    let env = start().await;
    let admin = env.admin().await;
    // /29: .1은 게이트웨이, .2~.6의 다섯 주소
    sdn_network(&env, "tenant", "10.10.0.0/29").await;
    let answer = preview(&admin, batch(3, "tenant")).await;
    assert_eq!(answer["ok"], true, "{answer}");
    let ips: Vec<Value> = answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["ips"][0].clone())
        .collect();
    assert_eq!(
        ips,
        [
            json!(["10.10.0.2"]),
            json!(["10.10.0.3"]),
            json!(["10.10.0.4"])
        ]
    );
    assert_eq!(answer["spread_rule"], "web-01-spread");
    assert_eq!(count::<VmSpec>(&env), 0);
    assert_eq!(count::<PlacementRuleSpec>(&env), 0);

    // 여섯 대면 여섯째가 모자란다 — 그 줄만 오류
    let answer = preview(&admin, batch(6, "tenant")).await;
    assert_eq!(answer["ok"], false);
    let rows = answer["rows"].as_array().unwrap();
    assert!(rows[..5].iter().all(|r| r["ok"] == true), "{answer}");
    assert_eq!(
        codes(&rows[5]["problems"]),
        [("nics.0".into(), "ip_exhausted".into())]
    );
}

#[tokio::test]
async fn a_lan_static_range_skips_addresses_the_cluster_knows() {
    let env = start().await;
    let admin = env.admin().await;
    lan(&admin).await;
    // 다른 VM이 cloud-init 고정 주소로 .11을 쓴다
    let (status, body) = admin
        .post(
            "/vms",
            json!({ "name": "db", "spec": {
                "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt",
                "nics": [{ "network": "lan", "model": "virtio" }],
                "cloud_init": { "networks": [{ "ipv4": { "mode": "static", "address": "192.168.5.11/24" } }] },
            }}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut body = batch(3, "lan");
    body["static_ips"] =
        json!([{ "start": "192.168.5.10", "prefix": 24, "gateway": "192.168.5.12" }]);
    let answer = preview(&admin, body.clone()).await;
    assert_eq!(answer["ok"], true, "{answer}");
    let ips: Vec<Value> = answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["ips"][0].clone())
        .collect();
    assert_eq!(
        ips,
        [
            json!(["192.168.5.10"]),
            json!(["192.168.5.13"]),
            json!(["192.168.5.14"])
        ]
    );
    // 클러스터 밖 장비는 모른다는 경고
    assert!(
        codes(&answer["problems"]).contains(&("static_ips.0".into(), "lan_unverified".into())),
        "{answer}"
    );
    // 범위 끝에서 모자라면 묶음 문제
    body["static_ips"] = json!([{ "start": "192.168.5.253", "prefix": 24 }]);
    let answer = preview(&admin, body.clone()).await;
    assert_eq!(answer["ok"], false);
    assert!(codes(&answer["problems"]).contains(&("static_ips.0".into(), "ip_exhausted".into())));
    // QEMU NAT·브로드캐스트·IPv6은 400
    let mut nat = batch(2, "user");
    nat["static_ips"] = json!([{ "start": "10.0.2.20", "prefix": 24 }]);
    let (status, err) = admin.post("/vm-batch-checks", nat).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "static_ip_managed");
    body["static_ips"] = json!([{ "start": "192.168.5.255", "prefix": 24 }]);
    let (status, _) = admin.post("/vm-batch-checks", body.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 만들면 대마다 cloud-init 고정 주소와 호스트 이름 = VM 이름
    body["static_ips"] =
        json!([{ "start": "192.168.5.10", "prefix": 24, "gateway": "192.168.5.1" }]);
    body["spec"]["cloud_init"] = json!({ "hostname": "same-for-all" });
    let (status, task) = admin.post("/vm-batches", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, vm) = admin.get("/vms/web-02").await;
    assert_eq!(
        vm["spec"]["cloud_init"]["networks"][0],
        json!({ "ipv4": { "mode": "static", "address": "192.168.5.12/24", "gateway": "192.168.5.1" } })
    );
    assert!(vm["spec"]["cloud_init"].get("hostname").is_none(), "{vm}");
}

#[tokio::test]
async fn the_quota_is_counted_for_the_whole_batch() {
    let env = start().await;
    let admin = env.admin().await;
    let (status, folder) = admin
        .post(
            "/folders",
            json!({ "name": "team", "kind": "vm", "quota": { "vms": 2 } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let mut body = batch(3, "user");
    body["spec"]["folder"] = folder["id"].clone();
    let answer = preview(&admin, body.clone()).await;
    assert_eq!(answer["ok"], false, "{answer}");
    // 한 대씩은 되지만 합치면 넘는다
    assert!(
        answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["ok"] == true)
    );
    assert_eq!(
        codes(&answer["problems"]),
        [("quota".into(), "quota_exceeded".into())]
    );
    let (status, err) = admin.post("/vm-batches", body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "vm_batch_invalid");
    assert_eq!(err["details"]["problems"][0]["code"], "quota_exceeded");
    assert_eq!(count::<VmSpec>(&env), 0);
    body["names"] = json!(["a-1", "a-2"]);
    assert_eq!(preview(&admin, body).await["ok"], true);
}

#[tokio::test]
async fn a_batch_creates_volumes_and_vms_without_plain_passwords() {
    let env = start().await;
    let admin = env.admin().await;
    local_pool(&env, &admin, "local").await;
    let mut body = with_disk(batch(3, "user"));
    body["spec"]["cloud_init"] = json!({ "user": "ops", "password": "plain-secret-1" });
    let (status, task) = admin.post("/vm-batches", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["kind"], "vm-batch-create");
    assert_eq!(task["spec"]["op"]["names"], json!(names(3)));
    assert!(!task.to_string().contains("plain-secret-1"));
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, vms) = env.cluster.list::<VmSpec>().unwrap();
    assert_eq!(vms.len(), 3);
    for vm in &vms {
        let password = vm
            .spec
            .cloud_init
            .as_ref()
            .unwrap()
            .password
            .clone()
            .unwrap();
        assert!(password.starts_with("$6$"), "{password}");
        assert_eq!(vm.spec.disks[0].volume, format!("{}-disk0", vm.name));
    }
    // 같은 비밀번호도 대마다 다른 솔트
    assert_ne!(
        vms[0].spec.cloud_init.as_ref().unwrap().password,
        vms[1].spec.cloud_init.as_ref().unwrap().password
    );
    assert_eq!(count::<VolumeSpec>(&env), 3);
    // admin은 나누기 규칙을 남긴다
    let rule = env
        .cluster
        .get_by_name::<PlacementRuleSpec>("web-01-spread")
        .unwrap()
        .expect("spread rule");
    assert_eq!(rule.spec.vms, names(3));
    // 대마다 감사 줄, 미리 보기는 적지 않음
    preview(&admin, batch(1, "user")).await;
    let start = Instant::now();
    let entries = loop {
        let entries = env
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
            .unwrap();
        if entries
            .iter()
            .filter(|e| e.action == "vm-batch.create")
            .count()
            == 3
            && entries.iter().any(|e| e.action == "POST /vm-batches")
        {
            break entries;
        }
        assert!(start.elapsed() < WAIT, "{entries:#?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(entries.iter().all(|e| e.action != "POST /vm-batch-checks"));
    assert!(
        entries
            .iter()
            .filter(|e| e.action == "vm-batch.create")
            .all(|e| e.user.as_deref() == Some("admin"))
    );
}

#[tokio::test]
async fn a_failed_vm_does_not_stop_the_others() {
    let mut env = start().await;
    let admin = env.admin().await;
    local_pool(&env, &admin, "local").await;
    // 실행기를 멈춘 채 묶음을 받고, 그사이 web-02 이름을 가져간다.
    env.stop_runner().await;
    let (status, task) = admin.post("/vm-batches", with_disk(batch(3, "user"))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    // 한 사용자의 끝나지 않은 묶음이 둘이면 더 받지 않는다(클러스터 전체로는 셋).
    let mut other = batch(1, "user");
    other["names"] = json!(["x-0"]);
    let (status, body) = admin.post("/vm-batches", other).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let (status, body) = admin.post("/vm-batches", batch(1, "user")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "too_many_batches");
    let (status, body) = admin.post("/vms", common::vm_request("web-02")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let failure = &task["status"]["failure"];
    assert_eq!(failure["code"], "vm_batch_partial", "{task}");
    assert_eq!(failure["params"]["created"], "2");
    assert_eq!(failure["params"]["failed"], "web-02");
    assert_eq!(failure["params"]["total"], "3");
    assert_eq!(failure["params"]["reason_code"], "name_taken");
    // 만든 대는 남고, 실패한 대의 볼륨은 지웠다.
    for name in ["web-01", "web-03"] {
        let (status, _) = admin.get(&format!("/vms/{name}")).await;
        assert_eq!(status, StatusCode::OK);
    }
    let deadline = Instant::now() + WAIT;
    while env
        .cluster
        .get_by_name::<VolumeSpec>("web-02-disk0")
        .unwrap()
        .is_some()
    {
        assert!(Instant::now() < deadline, "the failed VM's volume was kept");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn bad_batches_are_refused_up_front() {
    let env = start().await;
    let admin = env.admin().await;
    let refused = |body: Value| {
        let admin = &admin;
        async move {
            let (status, err) = admin.post("/vm-batches", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
            err
        }
    };
    refused(batch(101, "user")).await;
    let mut empty = batch(1, "user");
    empty["names"] = json!([]);
    refused(empty).await;
    let mut dup = batch(1, "user");
    dup["names"] = json!(["a", "a"]);
    refused(dup).await;
    let mut bad = batch(1, "user");
    bad["names"] = json!(["Web/1"]);
    refused(bad).await;
    // 2대 이상인데 볼륨 이름에 {name}이 없으면 모두 같은 볼륨이다.
    let mut shared = with_disk(batch(2, "user"));
    shared["volumes"][0]["name"] = json!("disk0");
    let err = refused(shared).await;
    assert!(err["message"].as_str().unwrap().contains("{name}"), "{err}");
    assert_eq!(count::<VmSpec>(&env), 0);
}

#[tokio::test]
async fn a_mixed_cluster_refuses_batches_before_reading_the_body() {
    let env = start().await;
    let admin = env.admin().await;
    env.without_feature(VM_BATCH).await;
    let mut body = batch(1, "user");
    body["names"] = json!([]);
    for path in ["/vm-batches", "/vm-batch-checks"] {
        let (status, err) = admin.post(path, body.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{err}");
        assert_eq!(err["code"], "cluster_upgrading");
    }
}

#[tokio::test]
async fn a_folder_user_needs_vm_create_in_the_folder() {
    let env = start().await;
    let admin = env.admin().await;
    let (status, folder) = admin
        .post("/folders", json!({ "name": "team", "kind": "vm" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let viewer = env.user("viewer1", "viewer").await;
    let mut body = batch(2, "user");
    body["spec"]["folder"] = folder["id"].clone();
    let (status, err) = viewer.post("/vm-batch-checks", body.clone()).await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
        "{status} {err}"
    );
    let (status, _) = viewer.post("/vm-batches", body).await;
    assert!(status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND);
    assert_eq!(count::<VmSpec>(&env), 0);

    // 폴더에 vm.create가 있어도 붙일 수 없는 LAN(다른 네트워크 폴더)의 고정 범위는 미리 볼 수 없다(쓰는 주소를 드러내지 않게).
    let (status, nets) = admin
        .post("/folders", json!({ "name": "nets", "kind": "network" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{nets}");
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "lan", "spec": { "bridge": "vmbr0", "folder": nets["id"] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "maker", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "builtin", "role": "operator" },
                "target": { "type": "folder", "id": folder["id"] },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let maker = env.login("maker", "password-1").await;
    let mut body = batch(2, "lan");
    body["spec"]["folder"] = folder["id"].clone();
    body["static_ips"] = json!([{ "start": "192.168.5.10", "prefix": 24 }]);
    let (status, err) = maker.post("/vm-batch-checks", body).await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
        "{status} {err}"
    );
    assert!(err.get("rows").is_none(), "{err}");
}

#[tokio::test]
async fn the_ip_map_shows_used_addresses_and_only_visible_vm_names() {
    let env = start().await;
    let admin = env.admin().await;
    sdn_network(&env, "tenant", "10.10.0.0/29").await;
    lan(&admin).await;
    let (status, body) = admin
        .post(
            "/vms",
            json!({ "name": "app", "spec": {
                "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt",
                "nics": [{ "network": "tenant", "model": "virtio" }, { "network": "lan", "model": "virtio" }],
                "cloud_init": { "networks": [{}, { "ipv4": { "mode": "static", "address": "192.168.5.20/24" } }] },
            }}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // IPAM: 범위를 주지 않으면 첫 서브넷 — 망·게이트웨이·브로드캐스트와 VM 주소
    let (status, map) = admin.get("/networks/tenant/ip-map").await;
    assert_eq!(status, StatusCode::OK, "{map}");
    assert_eq!(map["cidr"], "10.10.0.0/29");
    assert_eq!(map["gateway"], "10.10.0.1");
    assert_eq!(map["managed"], true);
    assert_eq!(
        map["used"],
        json!([
            { "ip": "10.10.0.0", "kind": "reserved" },
            { "ip": "10.10.0.1", "kind": "reserved" },
            { "ip": "10.10.0.2", "kind": "vm", "vm": "app" },
            { "ip": "10.10.0.7", "kind": "reserved" },
        ])
    );
    // LAN: 범위를 꼭 주고, cloud-init 고정 주소가 보인다
    let (status, _) = admin.get("/networks/lan/ip-map").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, map) = admin.get("/networks/lan/ip-map?cidr=192.168.5.0/24").await;
    assert_eq!(status, StatusCode::OK, "{map}");
    assert_eq!(map["managed"], false);
    assert_eq!(
        map["used"],
        json!([{ "ip": "192.168.5.20", "kind": "vm", "vm": "app" }])
    );
    // 너무 넓은 범위·IPv6은 400
    for bad in ["10.0.0.0/8", "2001:db8::/120", "192.168.5.0/31"] {
        let (status, _) = admin
            .get(&format!(
                "/networks/lan/ip-map?cidr={}",
                bad.replace('/', "%2F")
            ))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    // 네트워크는 읽지만 VM은 못 읽는 사용자: 주소는 쓰는 것으로 보이되 VM 이름은 없다
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "netonly", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (_, net) = admin.get("/networks/lan").await;
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "builtin", "role": "viewer" },
                "target": { "type": "object", "kind": "network", "id": net["id"] },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let netonly = env.login("netonly", "password-1").await;
    let (status, map) = netonly
        .get("/networks/lan/ip-map?cidr=192.168.5.0/24")
        .await;
    assert_eq!(status, StatusCode::OK, "{map}");
    assert_eq!(map["used"], json!([{ "ip": "192.168.5.20", "kind": "vm" }]));
    let (status, _) = netonly.get("/vms/app").await;
    assert_ne!(status, StatusCode::OK);
}
