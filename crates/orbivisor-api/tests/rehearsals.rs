//! 계획 180: 변경 예행(`POST /rehearsals`) — 라우터·유동 IP·LB·노드 끄기·보안 그룹의 바뀜을 사본에 쌓아 기록된 흐름과 견줌,
//! 저장이 거절될 까닭, 모르는 것, 권한과 가리기, 상한, 아무것도 쓰지 않음.

mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::{Client, Env, vm_request};
use orbivisor_api::SuggestSource;
use orbivisor_types::flow::{FlowDir, FlowKey, FlowRecord, RuleRef, Verdict};
use orbivisor_types::flow_suggest::{SuggestQuery, SuggestRow, SuggestRows};
use orbivisor_types::flow_watch::FlowWatchSpec;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::{SDN_NAME, SdnCentral, SdnPhase, SdnSpec, SdnStatus};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const OUTSIDE: &str = "198.51.100.1";

#[derive(Default)]
struct FakeFlows(Mutex<Vec<SuggestRow>>);

#[async_trait]
impl SuggestSource for FakeFlows {
    async fn read(
        &self,
        _state: &orbivisor_api::AppState,
        query: SuggestQuery,
    ) -> Result<SuggestRows, String> {
        let rows = self.0.lock().unwrap();
        Ok(SuggestRows {
            rows: rows
                .iter()
                .filter(|r| query.vms.contains(&r.record.key.vm))
                .cloned()
                .collect(),
            ..SuggestRows::default()
        })
    }
}

struct Lab {
    env: Env,
    admin: Client,
    flows: Arc<FakeFlows>,
    /// 폴더 `shop`(web·db)
    shop: String,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

async fn made(c: &Client, path: &str, body: Value) -> Value {
    let (status, out) = c.post(path, body).await;
    assert_eq!(status, StatusCode::CREATED, "{path}: {out}");
    out
}

impl Lab {
    /// 네트워크 `t1`·`t2`를 라우터 `r1`이 잇고 외부 `ext`. VM `web`(t1, 유동 IP `f1`)·`db`(t2)는 폴더 `shop`, `other`(t2)는
    /// 루트. 이 노드가 게이트웨이다.
    async fn start() -> Lab {
        let flows = Arc::new(FakeFlows::default());
        let source: Arc<dyn SuggestSource> = flows.clone();
        let env = Env::start_with_state(move |s| s.flow_source = Some(source)).await;
        let admin = env.admin().await;
        let mut sdn = Resource::new(SDN_NAME, SdnSpec::default());
        sdn.status = SdnStatus {
            phase: SdnPhase::Ready,
            centrals: vec![SdnCentral {
                node: env.node,
                address: "127.0.0.1".parse().unwrap(),
            }],
            init_node: Some(env.node),
            ..SdnStatus::default()
        };
        env.cluster.create(&sdn).await.unwrap();
        let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
        node.spec.sdn =
            serde_json::from_value(json!({ "physnets": { "ext": "vmbr1" }, "gateway": 100 }))
                .unwrap();
        env.cluster
            .update_spec(node.id, None, node.labels.clone(), &node.spec)
            .await
            .unwrap();
        node.status.sdn = serde_json::from_value(json!({
            "chassis": "ready",
            "physnets": [{ "name": "ext", "bridge": "vmbr1", "ready": true }],
            "gateway": true
        }))
        .unwrap();
        env.cluster
            .update_status::<NodeSpec>(env.node, &node.status)
            .await
            .unwrap();
        made(
            &admin,
            "/networks",
            json!({ "name": "ext", "spec": { "sdn": { "provider": { "physnet": "ext" } }, "subnets": [{
                "cidr": "203.0.113.0/24", "gateway": "203.0.113.1",
                "floating_pools": [{ "start": "203.0.113.100", "end": "203.0.113.120" }] }] } }),
        )
        .await;
        for (name, cidr) in [("t1", "10.10.0.0/24"), ("t2", "10.20.0.0/24")] {
            let spec = json!({ "sdn": {}, "subnets": [{ "cidr": cidr }] });
            made(&admin, "/networks", json!({ "name": name, "spec": spec })).await;
        }
        let shop = made(
            &admin,
            "/folders",
            json!({ "name": "shop", "kind": "vm", "parent": null }),
        )
        .await["id"]
            .as_str()
            .unwrap()
            .to_string();
        made(
            &admin,
            "/routers",
            json!({ "name": "r1", "spec": {
                "interfaces": [{ "network": "t1" }, { "network": "t2" }],
                "external": { "network": "ext" } } }),
        )
        .await;
        for (name, network, folder) in [
            ("web", "t1", Some(&shop)),
            ("db", "t2", Some(&shop)),
            ("other", "t2", None),
        ] {
            let mut req = vm_request(name);
            req["spec"]["nics"] = json!([{ "network": network, "model": "virtio" }]);
            if let Some(f) = folder {
                req["spec"]["folder"] = json!(f);
            }
            made(&admin, "/vms", req).await;
        }
        let lab = Lab {
            env,
            admin,
            flows,
            shop,
        };
        let web = lab.vm("web");
        made(
            &lab.admin,
            "/floating-ips",
            json!({ "name": "f1", "spec": { "network": "ext",
                "target": { "vm": web.id, "mac": web.spec.nics[0].mac } } }),
        )
        .await;
        lab
    }

    fn vm(&self, name: &str) -> orbivisor_types::vm::Vm {
        self.env
            .cluster
            .get_by_name::<VmSpec>(name)
            .unwrap()
            .unwrap()
    }

    fn ip(&self, name: &str) -> String {
        self.vm(name).spec.nics[0].ips[0].to_string()
    }

    /// 모든 VM을 하루 전부터 관측
    async fn watch(&self) {
        let ids: Vec<Uuid> = ["web", "db", "other"].map(|n| self.vm(n).id).to_vec();
        for id in ids {
            let spec: FlowWatchSpec = serde_json::from_value(
                json!({ "scope": { "vms": [id] }, "until": now() + 86_400 }),
            )
            .unwrap();
            let mut w = Resource::new(format!("w-{}", id.simple()), spec);
            w.id = Uuid::new_v7(uuid::Timestamp::from_unix(
                uuid::NoContext,
                now() - 86_400,
                0,
            ));
            self.env.cluster.create(&w).await.unwrap();
        }
    }

    fn flow(&self, vm: &str, dir: FlowDir, peer: &str, port: u16, count: u64) {
        self.flows.0.lock().unwrap().push(SuggestRow {
            record: FlowRecord {
                key: FlowKey {
                    vm: self.vm(vm).id,
                    nic: 0,
                    dir,
                    peer: Some(format!("{peer}/32").parse().unwrap()),
                    proto: 6,
                    port,
                    verdict: Verdict::Observe,
                    rule: RuleRef::DefaultIn,
                },
                count,
                first_ms: 1,
                last_ms: 2,
                peer_ref: None,
                sampled: false,
                folded: false,
            },
            days: 1,
        });
    }

    async fn spec(&self, path: &str) -> Value {
        self.admin.get(path).await.1["spec"].clone()
    }

    async fn ask(&self, c: &Client, changes: Value) -> (StatusCode, Value) {
        c.post("/rehearsals", json!({ "changes": changes })).await
    }

    async fn ok(&self, changes: Value) -> Value {
        let (status, out) = self.ask(&self.admin, changes).await;
        assert_eq!(status, StatusCode::OK, "{out}");
        out
    }

    /// 폴더 `shop`의 VM과 라우터만 다루는 사람(`other`의 흐름은 볼 수 없다)
    async fn alice(&self) -> Client {
        let user = made(
            &self.admin,
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
        let nets = made(
            &self.admin,
            "/folders",
            json!({ "name": "nets", "kind": "network", "parent": null }),
        )
        .await["id"]
            .clone();
        for (kind, name) in [("networks", "t1"), ("networks", "t2"), ("networks", "ext")] {
            self.place(kind, name, &nets).await;
        }
        for folder in [json!(self.shop), nets] {
            made(
                &self.admin,
                "/grants",
                json!({ "principal": { "type": "user", "id": user["id"] },
                    "role": { "type": "builtin", "role": "admin" },
                    "target": { "type": "folder", "id": folder } }),
            )
            .await;
        }
        self.env.login("alice", "password-1").await
    }

    /// 네트워크와 라우터 `r1`·유동 IP `f1`을 폴더로 옮긴다(저장소에 바로).
    async fn place(&self, _kind: &str, name: &str, folder: &Value) {
        use orbivisor_types::floating_ip::FloatingIpSpec;
        use orbivisor_types::network::NetworkSpec;
        use orbivisor_types::router::RouterSpec;
        let folder: Option<Uuid> = serde_json::from_value(folder.clone()).unwrap();
        let c = &self.env.cluster;
        let mut n = c.get_by_name::<NetworkSpec>(name).unwrap().unwrap();
        n.spec.folder = folder;
        c.update_spec(n.id, None, n.labels, &n.spec).await.unwrap();
        let mut r = c.get_by_name::<RouterSpec>("r1").unwrap().unwrap();
        r.spec.folder = folder;
        c.update_spec(r.id, None, r.labels, &r.spec).await.unwrap();
        let mut f = c.get_by_name::<FloatingIpSpec>("f1").unwrap().unwrap();
        f.spec.folder = folder;
        c.update_spec(f.id, None, f.labels, &f.spec).await.unwrap();
    }
}

#[tokio::test]
async fn router_interface_removed_lists_the_flow_and_the_refusal() {
    let lab = Lab::start().await;
    lab.watch().await;
    let (web, db) = (lab.ip("web"), lab.ip("db"));
    lab.flow("web", FlowDir::Out, &db, 5432, 7);
    lab.flow("db", FlowDir::In, &web, 5432, 5);
    lab.flow("web", FlowDir::In, OUTSIDE, 443, 3);
    let before = lab.env.cluster.revision();
    let mut spec = lab.spec("/routers/r1").await;
    spec["interfaces"] = json!([{ "network": "t1" }]);
    let out = lab
        .ok(json!([{ "router": { "name": "r1", "spec": spec } }]))
        .await;
    assert_eq!(out["verdict"], "impact", "{out}");
    assert_eq!(out["refused"], json!([]), "{out}");
    let cut = out["cut"].as_array().unwrap();
    assert_eq!(cut.len(), 1, "{out}");
    assert_eq!(cut[0]["reason"], "no_route");
    assert_eq!(
        (&cut[0]["count"], &cut[0]["port"]),
        (&json!(7), &json!(5432))
    );
    assert_eq!(cut[0]["from"]["name"], "web");
    assert_eq!(cut[0]["to"]["name"], "db");
    // t1을 빼면 유동 IP가 길을 잃어 저장은 거절된다. 그래도 끊길 통신은 보인다.
    spec["interfaces"] = json!([{ "network": "t2" }]);
    let out = lab
        .ok(json!([{ "router": { "name": "r1", "spec": spec } }]))
        .await;
    assert_eq!(out["refused"][0]["code"], "fip_in_use", "{out}");
    assert_eq!(out["cut"].as_array().unwrap().len(), 2, "{out}");
    // 아무것도 쓰지 않았다.
    assert_eq!(lab.env.cluster.revision(), before);
}

#[tokio::test]
async fn changes_stack_in_order() {
    let lab = Lab::start().await;
    lab.watch().await;
    lab.flow("web", FlowDir::In, OUTSIDE, 443, 3);
    lab.flow("web", FlowDir::Out, OUTSIDE, 443, 4);
    let fip = lab.spec("/floating-ips/f1").await;
    let mut loose = fip.clone();
    loose.as_object_mut().unwrap().remove("target");
    let mut router = lab.spec("/routers/r1").await;
    // 유동 IP만 떼면 들어오던 것은 끊기고 나가던 것은 SNAT로 다시 맺는다.
    let detach = json!({ "floating_ip": { "name": "f1", "spec": loose } });
    let out = lab.ok(json!([detach])).await;
    assert_eq!(out["cut"][0]["reason"], "no_address", "{out}");
    assert_eq!(out["changed"].as_array().unwrap().len(), 1, "{out}");
    router.as_object_mut().unwrap().remove("external");
    let close = json!({ "router": { "name": "r1", "spec": router } });
    let out = lab.ok(json!([close])).await;
    assert_eq!(out["refused"][0]["code"], "fip_in_use", "{out}");
    let out = lab.ok(json!([detach, close])).await;
    assert_eq!(out["refused"], json!([]), "{out}");
    assert_eq!(out["cut"].as_array().unwrap().len(), 2, "{out}");
    // 인터페이스가 남은 라우터는 지울 수 없다.
    let out = lab
        .ok(json!([detach, { "router": { "name": "r1" } }]))
        .await;
    assert_eq!(out["refused"][0]["code"], "router_in_use", "{out}");
    assert_eq!(out["refused"][0]["change"], 1, "{out}");
}

#[tokio::test]
async fn load_balancer_without_members_cuts() {
    let lab = Lab::start().await;
    lab.watch().await;
    let db = lab.vm("db");
    let lb = made(
        &lab.admin,
        "/load-balancers",
        json!({ "name": "lb1", "spec": { "network": "t2", "listeners": [{
            "protocol": "tcp", "port": 80,
            "members": [{ "vm": db.id, "mac": db.spec.nics[0].mac, "port": 8080 }] }] } }),
    )
    .await;
    let vip = lb["spec"]["vip"].as_str().unwrap().to_string();
    lab.flow("web", FlowDir::Out, &vip, 80, 9);
    let mut spec = lb["spec"].clone();
    spec["listeners"][0]["members"] = json!([]);
    let out = lab
        .ok(json!([{ "load_balancer": { "name": "lb1", "spec": spec } }]))
        .await;
    assert_eq!(out["cut"][0]["reason"], "no_member", "{out}");
    let out = lab
        .ok(json!([{ "load_balancer": { "name": "lb1" } }]))
        .await;
    assert_eq!(out["cut"][0]["reason"], "no_address", "{out}");
}

#[tokio::test]
async fn node_off_stops_vms_and_closes_the_gateway() {
    let lab = Lab::start().await;
    lab.watch().await;
    lab.flow("db", FlowDir::Out, OUTSIDE, 443, 2);
    lab.flow("web", FlowDir::Out, &lab.ip("db"), 5432, 1);
    let mut web = lab.vm("web");
    web.spec.node = Some(lab.env.node);
    web.spec.power = orbivisor_types::vm::PowerState::Running;
    lab.env
        .cluster
        .update_spec(web.id, None, web.labels.clone(), &web.spec)
        .await
        .unwrap();
    let node = lab.env.node.to_string();
    let out = lab.ok(json!([{ "node_off": { "node": node } }])).await;
    // 노드가 하나라 옮길 곳이 없다.
    let vms = out["vms"].as_array().unwrap();
    assert_eq!(vms.len(), 1, "{out}");
    assert_eq!(
        (&vms[0]["vm_name"], &vms[0]["effect"]),
        (&json!("web"), &json!("stops"))
    );
    assert!(vms[0]["reason"]["reason"].is_string(), "{out}");
    let reasons: Vec<&str> = out["cut"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["reason"].as_str().unwrap())
        .collect();
    assert!(reasons.contains(&"endpoint_stops"), "{out}");
    assert!(reasons.contains(&"no_gateway"), "{out}");
    assert!(out["readiness"].is_object(), "{out}");
}

#[tokio::test]
async fn security_groups_are_rehearsed_too() {
    let lab = Lab::start().await;
    lab.watch().await;
    let web = lab.ip("web");
    lab.flow("db", FlowDir::In, &web, 5432, 5);
    let db = lab.vm("db").id;
    let out = lab
        .ok(json!([{ "security_groups": {
            "groups": [{ "name": "closed", "spec": { "rules": [] } }],
            "nics": [{ "vm": db, "nic": 0, "security_groups": ["closed"] }] } }]))
        .await;
    assert_eq!(out["cut"][0]["reason"], "rule", "{out}");
    assert_eq!(out["cut"][0]["to"]["name"], "db", "{out}");
}

#[tokio::test]
async fn nothing_observed_is_partial() {
    let lab = Lab::start().await;
    let mut spec = lab.spec("/routers/r1").await;
    spec["interfaces"] = json!([{ "network": "t1" }]);
    let out = lab
        .ok(json!([{ "router": { "name": "r1", "spec": spec } }]))
        .await;
    assert_eq!(
        (&out["verdict"], &out["cut"]),
        (&json!("partial"), &json!([])),
        "{out}"
    );
    assert_eq!(out["unknown"]["unobserved_nics"], 3, "{out}");
    // 바뀜이 닿는 것이 없으면 모르는 것도 없다.
    let same = lab.spec("/routers/r1").await;
    let out = lab
        .ok(json!([{ "router": { "name": "r1", "spec": same } }]))
        .await;
    assert_eq!(out["verdict"], "clear", "{out}");
}

/// 볼 수 없는 VM의 흐름은 셈하지 않는다: 이름·id·주소가 없고, 정책의 포트를 바꿔 가며 떠볼 수 없다.
#[tokio::test]
async fn someone_elses_flows_are_only_counted() {
    let lab = Lab::start().await;
    lab.watch().await;
    let other = lab.vm("other");
    lab.flow("other", FlowDir::In, OUTSIDE, 2222, 9);
    lab.flow("other", FlowDir::Out, OUTSIDE, 8443, 9);
    lab.flow("web", FlowDir::Out, &lab.ip("other"), 9000, 1);
    let alice = lab.alice().await;
    let base = lab.spec("/routers/r1").await;
    let mut answers = Vec::new();
    for port in ["8443", "8444"] {
        let mut spec = base.clone();
        spec["policies"] = json!([{ "priority": 10, "protocol": "tcp", "ports": port,
            "from_network": "t2", "action": { "type": "drop" } }]);
        let (status, mut out) = lab
            .ask(
                &alice,
                json!([{ "router": { "name": "r1", "spec": spec } }]),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{out}");
        assert_eq!(out["unknown"]["hidden_nics"], 1, "{out}");
        assert_eq!(out["verdict"], "partial", "{out}");
        let text = out.to_string();
        assert!(
            !text.contains(&other.id.to_string()) && !text.contains("other"),
            "{text}"
        );
        out.as_object_mut().unwrap().remove("window");
        answers.push(out);
    }
    assert_eq!(answers[0], answers[1]);
    // 내 VM의 흐름은 보이지만 상대 VM은 주소만이다.
    let mut spec = base.clone();
    spec["policies"] = json!([{ "priority": 10, "protocol": "tcp", "ports": "9000",
        "action": { "type": "drop" } }]);
    let (_, out) = lab
        .ask(
            &alice,
            json!([{ "router": { "name": "r1", "spec": spec } }]),
        )
        .await;
    assert_eq!(out["cut"][0]["from"]["name"], "web", "{out}");
    assert_eq!(out["cut"][0]["to"]["name"], Value::Null, "{out}");
    assert!(!out.to_string().contains(&other.id.to_string()), "{out}");
}

#[tokio::test]
async fn needs_the_right_to_save() {
    let lab = Lab::start().await;
    let viewer = lab.env.user("viewer", "viewer").await;
    let spec = lab.spec("/routers/r1").await;
    let router = json!([{ "router": { "name": "r1", "spec": spec } }]);
    let (status, body) = lab.ask(&viewer, router.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let node = lab.env.node.to_string();
    for change in [
        json!([{ "node_off": { "node": node } }]),
        json!([{ "floating_ip": { "name": "f1" } }]),
        json!([{ "security_groups": { "groups": [{ "name": "g", "spec": { "rules": [] } }] } }]),
    ] {
        let (status, body) = lab.ask(&viewer, change).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    // 볼 수 없는 것은 없는 것과 같다.
    let nobody = lab.env.user("nobody", "none").await;
    let (status, hidden) = lab
        .ask(&nobody, json!([{ "router": { "name": "r1" } }]))
        .await;
    let (status2, missing) = lab
        .ask(&nobody, json!([{ "router": { "name": "r9" } }]))
        .await;
    assert_eq!(
        (status, status2),
        (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND)
    );
    assert_eq!(
        hidden["message"].as_str().unwrap().replace("r1", "r9"),
        missing["message"].as_str().unwrap()
    );
    // 빼기는 관리자만
    let operator = lab.env.user("operator", "operator").await;
    let (status, body) = lab
        .ask(
            &operator,
            json!([{ "node_off": { "node": node, "remove": true } }]),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn limits() {
    let lab = Lab::start().await;
    let one = json!({ "floating_ip": { "name": "f1" } });
    for n in [0, 17] {
        let (status, body) = lab.ask(&lab.admin, json!(vec![one.clone(); n])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (status, body) = lab
        .admin
        .post(
            "/rehearsals",
            json!({ "changes": [one], "window": { "from": 0, "to": now() } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // 스펙 검사는 저장과 같다.
    let (status, body) = lab
        .ask(
            &lab.admin,
            json!([{ "router": { "name": "r1", "spec": { "interfaces": [{ "network": "nope" }] } } }]),
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_router")),
        "{body}"
    );
}
