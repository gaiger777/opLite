//! 공용 자원(계획 102 §4.1): 어느 공간에도 들지 않은 네트워크·스토리지 풀·템플릿은 공간 구성원이 보고 쓴다(NIC 붙이기,
//! VM 디스크, 템플릿 배포). 바꾸기·지우기·따로 두는 볼륨은 안 되고, 공용 풀의 남의 볼륨은 보이지 않는다(ISO만 보인다).
//! 공간 grant가 없는 사용자에게는 그대로 보이지 않는다. 계획 102-3: 보안 그룹도 공간에 들고, 루트 그룹은 공용이다.

mod common;

use common::{Client, Env, vm_request};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{VolumePhase, VolumeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

fn names(list: &Value) -> Vec<String> {
    let mut v: Vec<String> = list["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{list}"))
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

async fn created(client: &Client, path: &str, body: Value) {
    let (status, body) = client.post(path, body).await;
    assert_eq!(status, StatusCode::CREATED, "{path}: {body}");
}

async fn volume(env: &Env, name: &str, pool: &str, content: &str) {
    let mut v: Resource<VolumeSpec, _> = Resource::new(
        name,
        serde_json::from_value(
            json!({ "pool": pool, "size_bytes": 1048576, "format": "raw", "content": content }),
        )
        .unwrap(),
    );
    env.cluster.create(&v).await.unwrap();
    v.status.phase = VolumePhase::Ready;
    env.cluster
        .update_status::<VolumeSpec>(v.id, &v.status)
        .await
        .unwrap();
}

#[tokio::test]
async fn space_members_use_shared_networks_pools_and_templates() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, team) = admin
        .post("/folders", json!({ "name": "team-a", "kind": "workspace" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{team}");
    let team = team["id"].as_str().unwrap().to_string();
    // 공용(루트) 자원: 네트워크·풀·템플릿 하나씩, 템플릿이 아닌 VM 하나
    created(
        &admin,
        "/networks",
        json!({ "name": "shared-lan", "spec": { "bridge": "vmbr0" } }),
    )
    .await;
    let dir = env.dir.path().join("shared-pool");
    created(
        &admin,
        "/storage-pools",
        json!({ "name": "shared-pool", "spec": { "backend": { "kind": "dir", "path": dir } } }),
    )
    .await;
    created(&admin, "/vms", vm_request("tpl")).await;
    let (status, body) = admin.post("/vms/tpl/template", Value::Null).await;
    assert!(status.is_success(), "{status} {body}");
    created(&admin, "/vms", vm_request("admin-vm")).await;
    volume(&env, "shared-iso", "shared-pool", "iso").await;
    volume(&env, "admin-disk", "shared-pool", "disk").await;

    // alice: 전역 역할 없음 + 공간 operator(사용자). bob: 전역 역할 없음 + grant 없음
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let alice_id = body["id"].as_str().unwrap().to_string();
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "bob", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    created(
        &admin,
        "/grants",
        json!({
            "principal": { "type": "user", "id": alice_id },
            "role": { "type": "builtin", "role": "operator" },
            "target": { "type": "folder", "id": team },
        }),
    )
    .await;
    let alice = env.login("alice", "password-1").await;
    let bob = env.login("bob", "password-1").await;

    // 보기: 공용 네트워크·풀·템플릿과 공용 풀의 ISO. 템플릿이 아닌 VM과 남의 디스크는 아니다.
    assert_eq!(names(&alice.get("/networks").await.1), ["shared-lan"]);
    assert_eq!(names(&alice.get("/storage-pools").await.1), ["shared-pool"]);
    assert_eq!(names(&alice.get("/vms").await.1), ["tpl"]);
    assert_eq!(names(&alice.get("/volumes").await.1), ["shared-iso"]);
    assert_eq!(alice.get("/vms/admin-vm").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        alice.get("/volumes/admin-disk").await.0,
        StatusCode::NOT_FOUND
    );
    // 공간 grant가 없으면 공용도 보이지 않는다.
    for path in ["/networks", "/storage-pools", "/vms", "/volumes"] {
        assert_eq!(
            names(&bob.get(path).await.1),
            Vec::<String>::new(),
            "{path}"
        );
    }
    assert_eq!(bob.get("/image-catalog").await.0, StatusCode::FORBIDDEN);
    assert_eq!(alice.get("/image-catalog").await.0, StatusCode::OK);

    // 쓰기: 공간에 VM을 만들며 공용 네트워크에 NIC, 공용 ISO를 CD-ROM에
    let mut req = vm_request("a-web");
    req["spec"]["folder"] = team.clone().into();
    req["spec"]["nics"] = json!([{ "network": "shared-lan", "model": "virtio" }]);
    req["spec"]["cdroms"] = json!([{ "iso": "shared-iso" }]);
    created(&alice, "/vms", req).await;
    // 템플릿에서 공간으로 배포하며 디스크는 공용 풀에(VM 디스크)
    let (status, body) = alice
        .post(
            "/vms/tpl/clone",
            json!({ "name": "a-from-tpl", "folder": team, "pool": "shared-pool" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    // 템플릿이 아닌 루트 VM은 복제하지 못한다(보이지도 않는다).
    let (status, body) = alice
        .post(
            "/vms/admin-vm/clone",
            json!({ "name": "stolen", "folder": team }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 바꾸기·지우기·따로 두는 볼륨은 클러스터 관리자만
    let (status, body) = alice.delete("/networks/shared-lan").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = alice.delete("/storage-pools/shared-pool").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = alice.delete("/volumes/shared-iso").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = alice.delete("/vms/tpl").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = alice
        .post(
            "/volumes",
            json!({ "name": "loose", "spec": { "pool": "shared-pool", "size_bytes": 1048576, "format": "raw" } }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // 웹이 단추를 고를 수 있게 내 권한에 공용 권한을 싣는다.
    let (status, me) = alice.get("/permissions/mine").await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(
        me["shared"]["network"],
        json!(["system.read", "network.assign"])
    );
    assert_eq!(me["shared"]["template"], json!(["system.read", "vm.clone"]));
    let (_, me) = bob.get("/permissions/mine").await;
    assert!(me.get("shared").is_none(), "{me}");
    // 근거: 공용 자원
    let (status, eff) = alice
        .get("/permissions/effective?object=network/shared-lan")
        .await;
    assert_eq!(status, StatusCode::OK, "{eff}");
    assert_eq!(
        eff["sources"]["network.assign"],
        json!([{ "type": "shared" }])
    );
}

/// 사용자를 만들고 공간에 내장 역할로 넣는다.
async fn member(admin: &Client, name: &str, role: &str, folder: &str) {
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": name, "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    created(
        admin,
        "/grants",
        json!({
            "principal": { "type": "user", "id": user["id"] },
            "role": { "type": "builtin", "role": role },
            "target": { "type": "folder", "id": folder },
        }),
    )
    .await;
}

async fn workspace(admin: &Client, name: &str) -> String {
    let (status, body) = admin
        .post("/folders", json!({ "name": name, "kind": "workspace" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

fn group(name: &str, folder: Option<&str>) -> Value {
    json!({ "name": name, "spec": { "rules": [], "folder": folder } })
}

/// 계획 102-3: 보안 그룹은 공간에 든다. 공간 관리자는 자기 공간에 만들고 바꾸며, 구성원은 자기 공간과 공용(루트) 그룹을
/// 보고 NIC에 건다. 다른 공간의 그룹은 404, 공용 그룹 바꾸기는 403, 루트에 만들기는 400 `folder_required`.
#[tokio::test]
async fn security_groups_live_in_workspaces_and_root_ones_are_shared() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let a = workspace(&admin, "team-a").await;
    let b = workspace(&admin, "team-b").await;
    created(
        &admin,
        "/networks",
        json!({ "name": "lan", "spec": { "bridge": "vmbr0" } }),
    )
    .await;
    created(&admin, "/security-groups", group("shared-sg", None)).await;
    created(&admin, "/security-groups", group("b-sg", Some(&b))).await;
    member(&admin, "alice", "admin", &a).await;
    member(&admin, "carol", "operator", &a).await;
    let alice = env.login("alice", "password-1").await;
    let carol = env.login("carol", "password-1").await;

    // 공간 관리자(network.config)는 자기 공간에만 만든다.
    created(&alice, "/security-groups", group("a-sg", Some(&a))).await;
    let (status, body) = alice.post("/security-groups", group("x", None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "folder_required");
    let (status, body) = alice.post("/security-groups", group("y", Some(&b))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = carol.post("/security-groups", group("z", Some(&a))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // 보기: 자기 공간 + 공용
    for c in [&alice, &carol] {
        assert_eq!(
            names(&c.get("/security-groups").await.1),
            ["a-sg", "shared-sg"]
        );
        assert_eq!(
            c.get("/security-groups/b-sg").await.0,
            StatusCode::NOT_FOUND
        );
    }
    // 바꾸기: 자기 공간의 것만(공용은 읽기만)
    let rules = json!({ "rules": [{ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" }] });
    let (status, body) = alice
        .patch("/security-groups/a-sg", rules.clone(), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = alice
        .patch("/security-groups/shared-sg", rules.clone(), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // 다른 공간의 그룹을 원격 그룹으로 가리키지 못한다.
    let remote =
        json!({ "rules": [{ "direction": "in", "action": "accept", "remote_group": "b-sg" }] });
    let (status, body) = alice.patch("/security-groups/a-sg", remote, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // NIC에 걸기: 공용·자기 공간은 되고, 다른 공간은 404
    let vm = |name: &str, groups: Value| {
        let mut req = vm_request(name);
        req["spec"]["folder"] = json!(a);
        req["spec"]["nics"] =
            json!([{ "network": "lan", "model": "virtio", "security_groups": groups }]);
        req
    };
    created(&carol, "/vms", vm("web", json!(["shared-sg", "a-sg"]))).await;
    let (status, body) = carol.post("/vms", vm("db", json!(["b-sg"]))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // 공용 권한 표
    let (_, me) = carol.get("/permissions/mine").await;
    assert_eq!(
        me["shared"]["security-group"],
        json!(["system.read", "network.assign"])
    );
    // 관리자가 그룹을 다른 공간으로 옮기면 보이지 않는다.
    let (status, body) = admin
        .post(
            &format!("/folders/{b}/members"),
            json!({ "items": [{ "kind": "security-group", "key": "a-sg" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["items"][0]["ok"] == true, "{body}");
    assert_eq!(names(&carol.get("/security-groups").await.1), ["shared-sg"]);
}

/// 인벤토리의 공용 자리(계획 102-4): `root-shared`는 어느 폴더에도 들지 않은 모든 종류, 공간 구성원에게도 공용 자원이
/// 보이고(남의 루트 VM은 아니다), 보안 그룹은 인벤토리 자원이다.
#[tokio::test]
async fn the_shared_place_lists_root_resources_of_every_kind() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let a = workspace(&admin, "team-a").await;
    created(
        &admin,
        "/networks",
        json!({ "name": "lan", "spec": { "bridge": "vmbr0" } }),
    )
    .await;
    created(&admin, "/security-groups", group("shared-sg", None)).await;
    created(&admin, "/security-groups", group("a-sg", Some(&a))).await;
    created(&admin, "/vms", vm_request("root-vm")).await;
    member(&admin, "carol", "operator", &a).await;
    let carol = env.login("carol", "password-1").await;

    let shown = |body: &Value| -> Vec<String> {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                format!(
                    "{}:{}",
                    i["kind"].as_str().unwrap(),
                    i["name"].as_str().unwrap()
                )
            })
            .collect()
    };
    let (status, all) = admin.get("/folders/root-shared/contents").await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert!(all["folders"].as_array().unwrap().is_empty(), "{all}");
    let all = shown(&all);
    for want in ["network:lan", "security-group:shared-sg", "vm:root-vm"] {
        assert!(all.iter().any(|s| s == want), "{want} {all:?}");
    }
    assert!(!all.iter().any(|s| s == "security-group:a-sg"), "{all:?}");
    // 구성원: 공용 네트워크·보안 그룹은 보이고 루트 VM(템플릿 아님)은 아니다.
    let (status, mine) = carol.get("/folders/root-shared/contents").await;
    assert_eq!(status, StatusCode::OK, "{mine}");
    assert_eq!(
        shown(&mine),
        ["network:lan", "security-group:shared-sg"],
        "{mine}"
    );
    let (_, counts) = carol.get("/folders/counts").await;
    assert_eq!(
        counts["items"]["root-shared"]["direct"],
        json!({ "network": 1, "security_group": 1 }),
        "{counts}"
    );
    assert_eq!(
        counts["items"][&a]["direct"]["security_group"],
        json!(1),
        "{counts}"
    );
    let (status, sgs) = carol
        .get(&format!("/folders/{a}/contents?kinds=security-group"))
        .await;
    assert_eq!(status, StatusCode::OK, "{sgs}");
    assert_eq!(shown(&sgs), ["security-group:a-sg"]);
}
