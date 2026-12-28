//! 부하 분산 프록시를 만들고 바꾸고 지우는 고리(계획 178-2 설계 §7.4)를 가짜 하이퍼바이저와 넣어 준 시각으로 돌린다. 프록시가 알리는
//! 모습은 노드 데몬 대신 시험이 적는다.

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use common::{Client, Env, sdn, vm_request};
use orbivisor_api::ProxyTicker;
use orbivisor_peer::{HistoryError, MetricsReply, MetricsSource};
use orbivisor_types::backup_job::VmSelector;
use orbivisor_types::container::{NodeContainers, NodeIsolation};
use orbivisor_types::lb_proxy::{LbProxyReport, LbProxyState, ProxyPhase};
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::metrics::{
    HistoryQuery, HistoryReply, HistoryScope, LbMemberRate, LbProxyTraffic, MetricsQuery,
};
use orbivisor_types::node::{CONTAINERS, LB_PROXY, Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{Vm, VmPhase, VmSpec, VmStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 첫 고리의 시각(유닉스 초)
const T0: u64 = 1_800_000_000;

struct Rig {
    env: Env,
    admin: Client,
    ticker: ProxyTicker,
    now: u64,
}

impl Rig {
    /// SDN 네트워크 `t1`과 프록시 둘을 쓰는 부하 분산기 `front`. 사용자가 만든 보통 VM `mine`도 하나 있다.
    async fn start() -> Self {
        Self::with(Env::start().await).await
    }

    async fn with(env: Env) -> Self {
        let admin = env.admin().await;
        sdn(&env).await;
        for feature in [CONTAINERS, LB_PROXY] {
            env.with_feature(feature).await;
        }
        let rig = Self {
            ticker: ProxyTicker::new(env.state.clone()),
            env,
            admin,
            now: T0,
        };
        rig.image(Some("v1")).await;
        let net =
            json!({ "name": "t1", "spec": { "sdn": {}, "subnets": [{ "cidr": "10.10.0.0/24" }] } });
        ok(rig.admin.post("/networks", net).await);
        let router = json!({ "name": "r1", "spec": { "interfaces": [{ "network": "t1" }] } });
        ok(rig.admin.post("/routers", router).await);
        ok(rig.admin.post("/vms", vm_request("mine")).await);
        let front = json!({ "name": "front", "spec": { "network": "t1", "proxy": {}, "listeners": [
            { "protocol": "tcp", "port": 80, "members": [{ "ip": "10.10.0.200", "port": 8080 }] }] } });
        ok(rig.admin.post("/load-balancers", front).await);
        rig
    }

    /// 노드가 강한 격리를 할 수 있고(이미지 버전) 없음을 알린다.
    async fn image(&self, version: Option<&str>) {
        let node = self.env.cluster.get::<NodeSpec>(self.env.node);
        let mut status = node.unwrap().unwrap().status;
        status.containers = Some(NodeContainers {
            ready: true,
            reason: None,
            lxcfs: false,
            no_selinux: false,
            isolation: Some(NodeIsolation {
                ready: version.is_some(),
                reason: version.is_none().then(|| "no KVM".into()),
                image: version.map(Into::into),
                emulated: false,
            }),
        });
        let write = (self.env.cluster).update_status::<NodeSpec>(self.env.node, &status);
        write.await.unwrap();
    }

    async fn online(&self, online: bool) {
        let node = self.env.cluster.get::<NodeSpec>(self.env.node);
        let mut status = node.unwrap().unwrap().status;
        status.online = online;
        let write = (self.env.cluster).update_status::<NodeSpec>(self.env.node, &status);
        write.await.unwrap();
    }

    async fn patch(&self, proxy: Value) {
        let (status, body) = self.try_patch(&self.admin, proxy).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn try_patch(&self, who: &Client, proxy: Value) -> (StatusCode, Value) {
        let body = json!({ "proxy": proxy });
        who.patch("/load-balancers/front", body, None).await
    }

    /// 뿌리에서 이 권한만 있는 토큰
    async fn token(&self, privileges: &[&str], targets: Value) -> Client {
        let scope = json!({ "privileges": privileges, "targets": targets });
        let name = format!("t{}", Uuid::now_v7().simple());
        let made = self
            .admin
            .post("/tokens", json!({ "name": name, "scope": scope }));
        Client {
            base: self.env.base.clone(),
            http: reqwest::Client::new(),
            token: Some(ok(made.await)["secret"].as_str().unwrap().into()),
        }
    }

    fn lb(&self) -> orbivisor_types::load_balancer::LoadBalancer {
        let lb = self.env.cluster.get_by_name::<LoadBalancerSpec>("front");
        lb.unwrap().unwrap()
    }

    fn state(&self) -> LbProxyState {
        self.lb().status.proxy.unwrap_or_default()
    }

    fn in_phase(&self, phase: ProxyPhase) -> Vec<Uuid> {
        let vms = self.state().vms;
        let vms = vms.iter().filter(|p| p.phase == phase);
        vms.map(|p| p.vm).collect()
    }

    fn proxies(&self) -> Vec<Vm> {
        let mut vms = self.env.cluster.list::<VmSpec>().unwrap().1;
        vms.retain(|v| v.spec.appliance.is_some());
        vms
    }

    async fn report(&self, vm: Uuid, ready: bool, image: &str) {
        for _ in 0..200 {
            let v = self.env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
            if v.status.phase == VmPhase::Running {
                let status = VmStatus {
                    proxy: Some(LbProxyReport {
                        ready,
                        image: image.into(),
                        error: None,
                    }),
                    ..v.status
                };
                let cluster = &self.env.cluster;
                let write = cluster.update_status_checked::<VmSpec>(vm, v.revision, &status);
                if write.await.is_ok() {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{vm} did not start");
    }

    /// `secs`초 뒤의 고리
    async fn after(&mut self, secs: u64) {
        self.now += secs;
        self.ticker.tick_once(self.now).await;
    }

    /// 새로 뜬 프록시를 모두 준비시키며 `done`이 참이 될 때까지 10초씩 돌린다. 고리마다 리더가 바뀐 것처럼 새로 시작한다.
    async fn until(&mut self, image: &str, done: impl Fn(&Self) -> bool) {
        for _ in 0..100 {
            if done(self) {
                return;
            }
            self.ticker = ProxyTicker::new(self.env.state.clone());
            self.after(10).await;
            assert!(self.lb().status.proxy.is_none_or(|s| s.vms.len() <= 4));
            let made: BTreeSet<Uuid> = self.proxies().iter().map(|v| v.id).collect();
            for vm in self.in_phase(ProxyPhase::Starting) {
                if made.contains(&vm) {
                    self.report(vm, true, image).await;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{:?}", self.state());
    }

    /// 프록시 둘이 VIP를 맡을 때까지
    async fn serve(&mut self) {
        self.until("v1", |r| r.state().serving).await;
        assert_eq!(self.in_phase(ProxyPhase::InService).len(), 2);
    }
}

fn ok((status, body): (StatusCode, Value)) -> Value {
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

fn refused((status, body): (StatusCode, Value), want: StatusCode, code: &str) {
    assert_eq!(status, want, "{body}");
    assert_eq!(body["code"], code, "{body}");
}

/// 만들기: 둘 다 준비되어야 VIP가 프록시로 간다. 리더가 바뀌어도 둘뿐이다. 끄면 VIP는 바로 멤버로 가고 프록시만 지운다.
#[tokio::test]
async fn makes_the_proxies_then_takes_the_vip_and_gives_it_back() {
    let mut rig = Rig::start().await;
    rig.after(0).await;
    assert_eq!(rig.in_phase(ProxyPhase::Starting).len(), 2);
    assert!(rig.proxies().is_empty(), "written down first");
    rig.after(10).await;
    let made = rig.proxies();
    assert_eq!(made.len(), 2);
    for vm in &made {
        assert!(vm.name.starts_with("front-px-"), "{}", vm.name);
        assert_eq!((vm.spec.memory_mib, vm.spec.disks.len()), (256, 0));
        assert_eq!(vm.spec.nics[0].ips.len(), 1, "{:?}", vm.spec.nics);
    }
    rig.report(made[0].id, true, "v1").await;
    rig.report(made[1].id, false, "v1").await;
    rig.after(10).await;
    assert_eq!(rig.in_phase(ProxyPhase::InService), [made[0].id]);
    assert!(!rig.state().serving, "one of two");
    assert_eq!(rig.lb().front_spec().listeners[0].members[0].port, 8080);
    rig.serve().await;
    let front = rig.lb().front_spec().into_owned();
    let members = front.listeners[0].members.iter().filter_map(|m| m.vm);
    let made: BTreeSet<Uuid> = made.iter().map(|v| v.id).collect();
    assert_eq!(members.collect::<BTreeSet<_>>(), made);
    rig.after(10).await;
    assert_eq!(rig.state().vms.len(), 2);

    rig.patch(Value::Null).await;
    assert_eq!(rig.lb().front_spec().listeners[0].members[0].port, 8080);
    rig.until("v1", |r| r.lb().status.proxy.is_none()).await;
    let vms = rig.env.cluster.list::<VmSpec>().unwrap().1;
    let names: Vec<_> = vms.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["mine"]);
}

/// 이미지나 크기가 바뀌면 하나씩 바꾼다: 준비된 프록시가 둘보다 적어지지 않는다.
#[tokio::test]
async fn replaces_outdated_proxies_one_by_one() {
    let mut rig = Rig::start().await;
    rig.serve().await;
    for (image, memory) in [("v2", 256), ("v2", 512)] {
        rig.image(Some(image)).await;
        rig.patch(json!({ "memory_mib": memory })).await;
        let old: BTreeSet<Uuid> = rig.state().vms.iter().map(|p| p.vm).collect();
        let fresh = move |r: &Rig| {
            let now = r.in_phase(ProxyPhase::InService);
            assert!(now.len() >= 2, "{:?}", r.state());
            assert!(r.in_phase(ProxyPhase::Starting).len() <= 1);
            r.state().vms.len() == 2 && now.iter().all(|v| !old.contains(v))
        };
        rig.until(image, fresh).await;
        assert!(rig.proxies().iter().all(|v| v.spec.memory_mib == memory));
        assert_eq!(rig.proxies().len(), 2);
    }
}

/// 답이 없는 프록시는 60초 뒤 새것으로 바꾼다. 그사이 돌아오면 그대로 둔다.
#[tokio::test]
async fn replaces_a_proxy_that_stays_silent() {
    let mut rig = Rig::start().await;
    rig.serve().await;
    let [silent, other] = rig.in_phase(ProxyPhase::InService)[..] else {
        panic!("{:?}", rig.state());
    };
    rig.report(silent, false, "v1").await;
    rig.after(10).await;
    rig.after(50).await;
    rig.report(silent, true, "v1").await;
    rig.after(10).await;
    rig.report(silent, false, "v1").await;
    rig.after(10).await;
    rig.after(50).await;
    assert_eq!(rig.state().vms.len(), 2, "not 60 seconds in a row");
    rig.after(10).await;
    let [new] = rig.in_phase(ProxyPhase::Starting)[..] else {
        panic!("{:?}", rig.state());
    };
    assert_eq!(rig.in_phase(ProxyPhase::InService), [silent, other]);
    rig.after(10).await;
    rig.report(new, true, "v1").await;
    rig.after(10).await;
    assert_eq!(rig.in_phase(ProxyPhase::Draining), [silent]);
    rig.until("v1", |r| r.state().vms.len() == 2).await;
    assert!(rig.proxies().iter().all(|v| v.id != silent));
}

/// 노드가 꺼져 있는 동안에는 옛 프록시를 지우지 못한다. 돌아오면 지운다.
#[tokio::test]
async fn keeps_a_proxy_on_a_dead_node_until_the_node_is_back() {
    let mut rig = Rig::start().await;
    rig.serve().await;
    rig.online(false).await;
    rig.after(10).await;
    rig.after(60).await;
    rig.after(10).await;
    let state = rig.state();
    assert_eq!(state.failures, 1, "no other node: {state:?}");
    assert!(state.last_error.unwrap().contains("offline"));
    assert_eq!(rig.in_phase(ProxyPhase::InService).len(), 2);
    // 물러나 있는 동안에는 다시 하지 않는다.
    rig.after(10).await;
    assert_eq!(rig.state().failures, 1);
    rig.online(true).await;
    rig.until("v1", |r| r.state().vms.len() == 2).await;
    assert!(rig.state().last_error.is_none(), "{:?}", rig.state());
}

/// 켤 수 있는 노드가 없으면 까닭을 적고 기다린다. 부하 분산기를 지우면 남은 프록시만 지운다.
#[tokio::test]
async fn says_why_and_cleans_up_after_the_balancer() {
    let mut rig = Rig::start().await;
    rig.image(None).await;
    rig.after(0).await;
    rig.after(10).await;
    let why = rig.state().last_error.unwrap();
    assert!(why.contains("no KVM"), "{why}");
    assert!(rig.proxies().is_empty());
    rig.image(Some("v1")).await;
    rig.after(60).await;
    rig.serve().await;
    let (status, body) = rig.admin.delete("/load-balancers/front").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for _ in 0..100 {
        if rig.proxies().is_empty() {
            break;
        }
        rig.after(10).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let vms = rig.env.cluster.list::<VmSpec>().unwrap().1;
    assert_eq!(vms.len(), 1, "{:?}", rig.proxies());
}

/// 노드가 하나라 겹쳐 놓은 프록시는 다른 노드가 생기면 하나를 그리로 옮겨 만든다.
#[tokio::test]
async fn spreads_the_proxies_when_another_node_appears() {
    let mut rig = Rig::start().await;
    rig.serve().await;
    rig.after(400).await;
    assert_eq!(rig.state().vms.len(), 2, "nowhere else to go");
    let first = rig.env.cluster.get::<NodeSpec>(rig.env.node).unwrap();
    let first = first.unwrap();
    let mut second: Node = Resource::new("node2", first.spec.clone());
    second.status = first.status.clone();
    rig.env.cluster.create(&second).await.unwrap();
    rig.after(10).await;
    let [new] = rig.in_phase(ProxyPhase::Starting)[..] else {
        panic!("{:?}", rig.state());
    };
    rig.after(10).await;
    let vm = rig.proxies().into_iter().find(|v| v.id == new).unwrap();
    assert_eq!(vm.spec.node, Some(second.id));
    assert_eq!(rig.in_phase(ProxyPhase::InService).len(), 2);
}

/// 프록시 VM은 부하 분산기의 것이다: 사용자는 고치기·끄기·지우기·콘솔·스냅샷·백업·복제·폴더 옮기기를 할 수 없고, 옮기기와 읽기만 된다.
/// 보통 VM을 프록시로 만들 수도 없다.
#[tokio::test]
async fn users_cannot_touch_the_proxies() {
    let mut rig = Rig::start().await;
    rig.serve().await;
    let vm = rig.proxies().remove(0);
    let at = |rest: &str| format!("/vms/{}{rest}", vm.name);
    let no = |r| refused(r, StatusCode::CONFLICT, "managed_vm");
    let admin = &rig.admin;
    let shown = admin.get(&at("")).await.1;
    assert_eq!(shown["spec"]["memory_mib"], 256, "{shown}");
    let mut body = json!({ "labels": {}, "spec": shown["spec"] });
    body["spec"]["memory_mib"] = json!(512);
    no(admin.put(&at(""), body.clone(), None).await);
    // 프록시 표시를 떼고 보통 VM으로 만드는 것도
    body["spec"].as_object_mut().unwrap().remove("appliance");
    no(admin.put(&at(""), body, None).await);
    no(admin.delete(&at("")).await);
    no(admin.get(&at("/console")).await);
    for (path, body) in [
        ("/actions/stop", json!({})),
        ("/actions/reboot", json!({})),
        ("/clone", json!({ "name": "copy" })),
        ("/snapshots", json!({ "name": "s1" })),
        ("/backups", json!({ "pool": "local" })),
        ("/export", json!({})),
        ("/move", json!({})),
        ("/disks", json!({ "volume": "x" })),
        ("/template", json!({})),
        ("/ha", json!({ "enabled": true })),
    ] {
        no(admin.post(&at(path), body).await);
    }
    // VM 경로 밖의 길: 권한 주기
    let group = ok(admin
        .post("/groups", json!({ "name": "ops", "spec": {} }))
        .await);
    let grant = json!({
        "principal": { "type": "group", "id": group["id"] },
        "role": { "type": "builtin", "role": "operator" },
        "target": { "type": "object", "kind": "vm", "id": vm.id },
    });
    no(admin.post("/grants", grant).await);
    // 옮기기는 이 검사를 지난다(다른 노드가 없어 거절된다).
    let (_, body) = admin.post(&at("/migrate"), json!({})).await;
    assert_ne!(body["code"], "managed_vm", "{body}");
    // 권한이 없는 사용자에게는 프록시인지도 말하지 않는다.
    let nobody = rig
        .token(&["system.read"], json!([{ "type": "root" }]))
        .await;
    let (status, body) = nobody.delete(&at("")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let folder = ok(admin
        .post("/folders", json!({ "name": "f", "kind": "vm" }))
        .await);
    let into = format!("/folders/{}/members", folder["id"].as_str().unwrap());
    let items = json!({ "items": [{ "kind": "vm", "key": vm.name }] });
    let (_, moved) = admin.post(&into, items).await;
    assert!(moved.to_string().contains("managed_vm"), "{moved}");

    let mut fake = vm_request("fake");
    fake["spec"]["appliance"] = json!({ "load_balancer": rig.lb().id });
    let (status, body) = admin.post("/vms", fake).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 백업 작업·선언은 프록시를 보지 않는다.
    assert!(!VmSelector::All.matches(&vm));
    let (_, all) = admin.get("/manifests").await;
    assert!(all.to_string().contains("mine"), "{all}");
    assert!(!all.to_string().contains(&vm.name), "{all}");
    assert_eq!(rig.proxies().len(), 2);
}

/// 켜려면 프록시 폴더의 `vm.create`와 켤 수 있는 노드가 있어야 한다. 끄기에는 필요 없다. 읽을 수 없는 프록시와 노드 이름이 든 까닭은
/// 보이지 않는다.
#[tokio::test]
async fn proxy_settings_are_checked() {
    let mut rig = Rig::start().await;
    let network = ["system.read", "network.config", "network.assign"];
    let root = json!([{ "type": "root" }]);
    let user = rig.token(&network, root.clone()).await;
    let big = json!({ "memory_mib": 512 });
    let (status, body) = rig.try_patch(&user, big.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let more = [&network[..], &["vm.create"]].concat();
    let maker = rig.token(&more, root).await;
    let (status, body) = rig.try_patch(&maker, big).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    refused(
        rig.try_patch(&rig.admin, json!({ "folder": Uuid::now_v7() }))
            .await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    refused(
        rig.try_patch(&rig.admin, json!({ "count": 9 })).await,
        StatusCode::BAD_REQUEST,
        "invalid_load_balancer",
    );

    rig.serve().await;
    let id = rig.lb().id;
    let only = json!([{ "type": "object", "kind": "load-balancer", "id": id }]);
    let blind = rig.token(&["system.read"], only).await;
    let lb = rig.lb();
    let mut status = lb.status.clone();
    status.proxy.as_mut().unwrap().last_error = Some("node-7 is full".into());
    let write = rig
        .env
        .cluster
        .update_status::<LoadBalancerSpec>(lb.id, &status);
    write.await.unwrap();
    let vm = rig.proxies()[0].id.to_string();
    for path in ["/load-balancers/front", "/load-balancers"] {
        let seen = rig.admin.get(path).await.1.to_string();
        assert!(seen.contains(&vm) && seen.contains("node-7"), "{seen}");
        let seen = blind.get(path).await.1.to_string();
        assert!(seen.contains("serving"), "{seen}");
        assert!(!seen.contains(&vm) && !seen.contains("node-7"), "{seen}");
    }

    let (status, body) = rig.try_patch(&user, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rig.image(None).await;
    refused(
        rig.try_patch(&rig.admin, json!({})).await,
        StatusCode::CONFLICT,
        "proxy_unavailable",
    );
    rig.image(Some("v1")).await;
    rig.env.without_feature(LB_PROXY).await;
    refused(
        rig.try_patch(&rig.admin, json!({})).await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
}

/// 매니페스트의 프록시 폴더는 경로다. 적지 않으면 지금 설정이 남고 `null`이면 끈다. 없는 폴더는 계획에서 알리고, 같은 계획이 만들
/// 폴더는 쓸 수 있다.
#[tokio::test]
async fn manifests_name_the_proxy_folder() {
    let rig = Rig::start().await;
    let folder = json!({ "name": "edge", "kind": "vm" });
    let folder = ok(rig.admin.post("/folders", folder).await);
    rig.patch(json!({ "folder": folder["id"] })).await;
    let one = rig.admin.get("/manifests/LoadBalancer/front").await.1;
    assert_eq!(one["spec"]["proxy"]["folder"], "/edge", "{one}");
    let plan = async |docs: Vec<Value>| {
        let body = json!({ "documents": docs });
        rig.admin.post("/apply?dry_run=true", body).await.1
    };
    let same = plan(vec![one.clone()]).await;
    assert_eq!(same["summary"]["unchanged"], 1, "{same}");
    let mut other = one.clone();
    other["spec"].as_object_mut().unwrap().remove("proxy");
    let same = plan(vec![other.clone()]).await;
    assert_eq!(same["summary"]["unchanged"], 1, "{same}");
    other["spec"]["proxy"] = Value::Null;
    let off = plan(vec![other.clone()]).await;
    assert_eq!(off["summary"]["update"], 1, "{off}");
    other["spec"]["proxy"] = json!({ "folder": "/new" });
    let missing = plan(vec![other.clone()]).await;
    assert!(
        missing.to_string().contains("missing_reference"),
        "{missing}"
    );
    let mut made = rig.admin.get("/manifests/Folder/vm:%2Fedge").await.1;
    made["metadata"]["name"] = json!("new");
    let both = plan(vec![other, made]).await;
    assert!(!both.to_string().contains("missing_reference"), "{both}");
}

/// 프록시들이 본 것을 내는 가짜 지표
#[derive(Default)]
struct Seen(std::sync::Mutex<Vec<LbProxyTraffic>>);

impl MetricsSource for Seen {
    fn read(&self, _: &MetricsQuery) -> MetricsReply {
        MetricsReply {
            node: None,
            vms: vec![],
        }
    }

    fn history(&self, q: &HistoryQuery) -> Result<HistoryReply, HistoryError> {
        let seen = self.0.lock().unwrap().clone();
        let mut reply = json!({ "tier": "raw5s", "step_ms": 5000, "start": 0, "columns": {} });
        match q.scope {
            HistoryScope::LbProxies => reply["lb_proxies"] = json!(seen),
            HistoryScope::Lb { .. } => {
                let one = |v: f64| json!({ "avg": [v] });
                reply["columns"] = json!({ "lb_new": one(2.0), "lb_requests": one(8.0),
                    "lb_answered": one(4.0), "lb_wait_ms": one(100.0) });
                let members = seen.into_iter().flat_map(|s| s.members);
                reply["lb_members"] = json!(members.collect::<Vec<_>>());
            }
            _ => {}
        }
        Ok(serde_json::from_value(reply).unwrap())
    }
}

/// 프록시가 VIP를 맡으면 멤버의 건강과 몫은 프록시가 본 것이다(계획 178-4).
#[tokio::test(flavor = "multi_thread")]
async fn members_show_what_the_proxies_see() {
    let seen = std::sync::Arc::new(Seen::default());
    let metrics = seen.clone();
    let mut rig = Rig::with(Env::start_with_state(move |s| s.metrics = Some(metrics)).await).await;
    let member = |ip: &str| json!({ "ip": ip, "port": 8080 });
    let listeners = json!([{ "protocol": "tcp", "port": 80, "health": {},
        "members": [member("10.10.0.200")],
        "http": { "rules": [{ "hosts": ["a.test"], "members": [member("10.10.0.200"), member("10.10.0.201")] }] } }]);
    let body = json!({ "listeners": listeners });
    let (status, body) = rig.admin.patch("/load-balancers/front", body, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rate = |rule: Option<u32>, last: u8, up: bool, new: f64| LbMemberRate {
        protocol: orbivisor_types::load_balancer::LbProtocol::Tcp,
        port: 80,
        rule,
        ip: [10, 10, 0, last].into(),
        member_port: 8080,
        up: Some(up),
        new,
        open: 1.0,
        bytes_in: 0.0,
        bytes_out: 0.0,
    };
    let traffic = |members| LbProxyTraffic {
        lb: rig.lb().id,
        vm: Uuid::nil(),
        whole: true,
        answers: 0,
        errors: 0,
        members,
    };
    // 프록시 둘: 규칙의 200은 한쪽만 살았다고 한다.
    *seen.0.lock().unwrap() = vec![
        traffic(vec![
            rate(None, 200, true, 1.0),
            rate(Some(1), 200, false, 0.0),
            rate(Some(1), 201, false, 0.0),
        ]),
        traffic(vec![
            rate(None, 200, true, 2.0),
            rate(Some(1), 200, true, 5.0),
            rate(Some(1), 201, false, 0.0),
        ]),
    ];
    let health = async |rig: &Rig, path: &str| {
        let view = rig.admin.get(path).await.1;
        let members = view["members"].as_array().unwrap().clone();
        members
            .iter()
            .map(|m| m["health"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    // 아직 VIP가 프록시로 가지 않는다.
    assert_eq!(
        health(&rig, "/load-balancers/front").await,
        ["unchecked"; 3]
    );
    rig.serve().await;
    assert_eq!(
        health(&rig, "/load-balancers/front").await,
        ["online", "online", "offline"]
    );
    let stale = "/load-balancers/front?live=false";
    assert_eq!(health(&rig, stale).await, ["unchecked"; 3]);

    let m = rig
        .admin
        .get("/load-balancers/front/metrics?range=hour")
        .await
        .1;
    let new: Vec<_> = (m["members"].as_array().unwrap().iter())
        .map(|m| (m["rule"].as_u64(), m["new"].as_f64().unwrap()))
        .collect();
    assert_eq!(new, [(None, 3.0), (Some(1), 5.0), (Some(1), 0.0)], "{m}");
    assert_eq!(m["columns"]["lb_requests"]["avg"], json!([8.0]), "{m}");
    assert_eq!(m["columns"]["lb_response_ms"]["avg"], json!([25.0]), "{m}");
    assert_eq!(m["columns"].get("lb_wait_ms"), None, "{m}");
}

/// 멤버로 오는 것은 프록시에서 오므로 경고도 VIP 네트워크를 본다. 규칙의 멤버는 몇째 규칙인지 보인다(2f).
#[tokio::test(flavor = "multi_thread")]
async fn members_say_their_rule_and_whether_proxies_reach_them() {
    let rig = Rig::start().await;
    let done = |(status, body): (StatusCode, Value)| {
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    let allow = |from: &str| {
        json!([{ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "8080",
                 "remote": from }])
    };
    // 클라이언트만 받는다: SDN으로 바로 나누면 되지만 프록시는 막힌다.
    let group = json!({ "name": "web", "spec": { "rules": allow("192.0.2.0/24") } });
    ok(rig.admin.post("/security-groups", group).await);
    let mut vm = vm_request("web1");
    vm["spec"]["nics"] =
        json!([{ "network": "t1", "model": "virtio", "security_groups": ["web"] }]);
    let vm = ok(rig.admin.post("/vms", vm).await);
    let member = json!({ "vm": vm["id"], "mac": vm["spec"]["nics"][0]["mac"], "port": 8080 });
    let rules = json!([{ "hosts": ["a.test"] }, { "path_prefix": "/api", "members": [member] }]);
    let listeners = json!([{ "protocol": "tcp", "port": 80, "http": { "rules": rules },
        "members": [{ "ip": "10.10.0.200", "port": 8080 }] }]);
    let body = json!({ "listeners": listeners });
    done(rig.admin.patch("/load-balancers/front", body, None).await);
    let view = done(rig.admin.get("/load-balancers/front").await);
    assert_eq!(view["members"][0].get("rule"), None, "{view}");
    assert_eq!(view["members"][1]["rule"], 2, "{view}");
    let warning = view["members"][1]["warning"].as_str().unwrap();
    assert!(
        warning.ends_with("do not admit tcp/8080 from the proxies on network \"t1\""),
        "{warning}"
    );

    let body = json!({ "rules": allow("10.10.0.0/24") });
    done(rig.admin.patch("/security-groups/web", body, None).await);
    let view = done(rig.admin.get("/load-balancers/front").await);
    assert_eq!(view["members"][1].get("warning"), None, "{view}");
}
