//! 부하 분산 프록시를 만들고 바꾸고 지우는 고리(계획 178-2 설계 §7.4)를 가짜 하이퍼바이저와 넣어 준 시각으로 돌린다. 프록시가 알리는
//! 모습은 노드 데몬 대신 시험이 적는다.

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use common::{Client, Env, sdn, vm_request};
use orbivisor_api::ProxyTicker;
use orbivisor_types::container::{NodeContainers, NodeIsolation};
use orbivisor_types::lb_proxy::{LbProxyReport, LbProxyState, ProxyPhase};
use orbivisor_types::load_balancer::LoadBalancerSpec;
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
        let env = Env::start().await;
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
        let body = json!({ "proxy": proxy });
        // PATCH의 `proxy`는 178-2e에서 생긴다. 그때까지 저장소를 바로 고친다.
        let lb = self.lb();
        let mut spec = lb.spec.clone();
        spec.proxy = serde_json::from_value(body["proxy"].clone()).unwrap();
        let write = (self.env.cluster).update_spec(lb.id, Some(lb.revision), lb.labels, &spec);
        write.await.unwrap();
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
