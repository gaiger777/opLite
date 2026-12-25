//! 계획 128: 켜진 VM의 NIC 주소 바꾸기. 전환(`ip_transition`)이 옛 주소를 잡아 두고(다른 NIC 409 `ip_in_use`), 리더의 키퍼가
//! 게스트 에이전트의 새 주소·다시 켜기·시한에서 끝내며 옛 주소를 놓는다. 버전이 섞인 클러스터는 지금처럼 409 `vm_running`.
//! "에이전트로 적용"(`POST /vms/{key}/nics/{index}/guest-apply`)은 Orbivisor 에이전트의 `orbivisor-net-apply`, 아니면 열린
//! `guest-exec`의 정해진 명령만 쓰고, 막히면 409 `guest_apply_refused`다.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_api::{EndReason, IpTransitionTicker};
use orbivisor_driver::{DriverError, GuestAnswer, Hypervisor, MockGuestFs, MockHypervisor};
use orbivisor_peer::GuestAgentError;
use orbivisor_types::file_restore::{GuestFileAnswer, GuestFileOp};
use orbivisor_types::guest::{GuestAddr, GuestInfo, GuestInfoResponse, GuestInfoState, GuestNic};
use orbivisor_types::node::{LIVE_NIC_IP, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::{
    ChassisState, NodeSdn, SDN_NAME, SdnCentral, SdnPhase, SdnSpec, SdnStatus,
};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 가짜 게스트 에이전트: 정보는 시험이 정한 NIC 주소(VM마다), 파일 일은 가짜 하이퍼바이저로
#[derive(Default)]
struct Guest {
    hv: OnceLock<Arc<MockHypervisor>>,
    nics: Mutex<HashMap<Uuid, Vec<GuestNic>>>,
}

#[async_trait]
impl orbivisor_peer::GuestAgentSource for Guest {
    async fn info(&self, vm: Uuid, _refresh: bool) -> GuestInfoResponse {
        match self.nics.lock().unwrap().get(&vm) {
            Some(nics) => GuestInfoResponse {
                state: GuestInfoState::Answered,
                info: Some(GuestInfo {
                    interfaces: nics.clone(),
                    ..Default::default()
                }),
            },
            None => GuestInfoResponse {
                state: GuestInfoState::NoAgent,
                info: None,
            },
        }
    }

    async fn set_password(&self, _vm: Uuid, _u: &str, _p: &str) -> Result<(), GuestAgentError> {
        Err(GuestAgentError::Unsupported)
    }

    async fn file(&self, vm: Uuid, op: GuestFileOp) -> Result<GuestFileAnswer, GuestAgentError> {
        let hv = self.hv.get().ok_or(GuestAgentError::Unsupported)?;
        hv.guest_file(vm, &op).await.map_err(|e| match e {
            DriverError::NotRunning(_) => GuestAgentError::NotRunning,
            DriverError::InvalidSpec(_) => GuestAgentError::NoAgent,
            e => GuestAgentError::Unavailable(e.to_string()),
        })
    }
}

struct T {
    env: Env,
    admin: Client,
    guest: Arc<Guest>,
}

impl T {
    /// SDN 네트워크 `t`(10.30.0.0/24, DHCP)가 있는 클러스터
    async fn start() -> Self {
        let guest = Arc::new(Guest::default());
        let mut env = {
            let guest = guest.clone();
            Box::pin(Env::start_with_state(move |s| s.guest = Some(guest))).await
        };
        let _ = guest.hv.set(env.hv.clone());
        env.stop_runner().await;
        env.start_runner_with(Arc::new(FakeStorage::default()))
            .await;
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
        let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
        me.status.sdn = Some(NodeSdn {
            chassis: ChassisState::Ready,
            ..Default::default()
        });
        env.cluster
            .update_status::<NodeSpec>(env.node, &me.status)
            .await
            .unwrap();
        let admin = env.admin().await;
        let (status, net) = admin
            .post(
                "/networks",
                json!({ "name": "t", "spec": { "sdn": {}, "subnets": [{ "cidr": "10.30.0.0/24",
                    "dns_servers": ["10.30.0.53"] }] } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{net}");
        T { env, admin, guest }
    }

    /// NIC 하나(주소 `ip`)의 VM. `start`면 켠다. 게스트 에이전트 채널이 있다.
    async fn vm(&self, name: &str, ip: &str, start: bool) -> Uuid {
        let mut req = vm_request(name);
        req["spec"]["nics"] = json!([{ "network": "t", "model": "virtio", "ips": [ip] }]);
        req["spec"]["guest_agent"] = json!({});
        let (status, vm) = self.admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{vm}");
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        self.env.hv.set_guest_agent(id, GuestAnswer::Ok);
        if start {
            let t = self.admin.act(name, "start").await;
            assert_eq!(t["status"]["state"], "succeeded", "{t}");
        }
        id
    }

    async fn get(&self, name: &str) -> Value {
        let (status, vm) = self.admin.get(&format!("/vms/{name}")).await;
        assert_eq!(status, StatusCode::OK, "{vm}");
        vm
    }

    /// NIC 0의 주소를 `ips`로 바꾸는 PUT
    async fn set_ips(&self, name: &str, ips: &[&str]) -> (StatusCode, Value) {
        let vm = self.get(name).await;
        let mut spec = vm["spec"].clone();
        spec["nics"][0]["ips"] = json!(ips);
        self.admin
            .put(&format!("/vms/{name}"), json!({ "spec": spec }), None)
            .await
    }

    /// 게스트 에이전트가 이 VM의 NIC 0(MAC)에 `ips`를 알린다.
    async fn guest_reports(&self, name: &str, ips: &[&str]) {
        let vm = self.get(name).await;
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        let nic = GuestNic {
            name: "eth0".into(),
            mac: vm["spec"]["nics"][0]["mac"]
                .as_str()
                .map(|m| m.to_ascii_uppercase()),
            addresses: ips
                .iter()
                .map(|ip| GuestAddr {
                    ip: ip.parse().unwrap(),
                    prefix: 24,
                })
                .collect(),
        };
        self.guest.nics.lock().unwrap().insert(id, vec![nic]);
    }

    async fn tick(&self) -> Vec<(String, usize, EndReason)> {
        IpTransitionTicker::new(self.env.state.clone())
            .tick_once()
            .await
    }
}

/// 켜진 VM의 주소를 바꾸면 옛 주소를 함께 받는 전환이 생기고, 그동안 다른 VM은 옛 주소를 잡지 못한다. 게스트 에이전트가 새
/// 주소를 알리면 키퍼가 끝내고 옛 주소가 풀린다.
#[tokio::test]
async fn a_running_vm_changes_its_address_and_the_guest_ends_the_transition() {
    let t = T::start().await;
    t.vm("a", "10.30.0.5", true).await;
    let (status, body) = t.set_ips("a", &["10.30.0.9"]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let vm = t.get("a").await;
    let tr = &vm["spec"]["nics"][0]["ip_transition"];
    assert_eq!(vm["spec"]["nics"][0]["ips"], json!(["10.30.0.9"]));
    assert_eq!(tr["old_ips"], json!(["10.30.0.5"]), "{vm}");
    assert_eq!(tr["boot"], vm["status"]["started_at"]);
    let left = tr["expires_at"].as_u64().unwrap() - tr["started_at"].as_u64().unwrap();
    assert_eq!(left, 30 * 60 * 1000);
    // 웹처럼 받은 스펙을 그대로 다시 보내도(전환 칸 포함) 그대로다.
    let (status, body) = t
        .admin
        .put("/vms/a", json!({ "spec": vm["spec"] }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["nics"][0]["ip_transition"], *tr);
    // 요청이 전환을 꾸며도(남의 주소를 옛 주소로) 서버가 정한 것만 남는다.
    let mut forged = vm["spec"].clone();
    forged["nics"][0]["ip_transition"]["old_ips"] = json!(["10.30.0.77"]);
    let (status, body) = t.admin.put("/vms/a", json!({ "spec": forged }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["nics"][0]["ip_transition"], *tr);

    // 옛 주소는 잡혀 있다 — API 검사와 Raft 겹침 키 모두.
    let mut req = vm_request("b");
    req["spec"]["nics"] = json!([{ "network": "t", "model": "virtio", "ips": ["10.30.0.5"] }]);
    let (status, body) = t.admin.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ip_in_use");
    assert!(
        body["message"].as_str().unwrap().contains("\"a\""),
        "{body}"
    );
    let mut raw: orbivisor_types::vm::Vm =
        Resource::new("raw", serde_json::from_value(req["spec"].clone()).unwrap());
    raw.spec.nics[0].mac = Some("52:54:00:99:00:01".parse().unwrap());
    assert!(t.env.cluster.create(&raw).await.is_err());

    // 게스트가 아직 옛 주소만 알리면 그대로다.
    t.guest_reports("a", &["10.30.0.5"]).await;
    assert!(t.tick().await.is_empty());
    // 새 주소를 알리면 끝난다(감사에 남음).
    t.guest_reports("a", &["10.30.0.9", "fe80::1"]).await;
    assert_eq!(t.tick().await, vec![("a".to_string(), 0, EndReason::Guest)]);
    let vm = t.get("a").await;
    assert!(vm["spec"]["nics"][0]["ip_transition"].is_null(), "{vm}");
    let (status, body) = t.admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    t.env.audit_written().await;
    let (_, audit) = t.admin.get("/audit?limit=200").await;
    let text = audit.to_string();
    assert!(text.contains("vm.ip-transition.end"), "{audit}");
    assert!(text.contains("nic0 ips 10.30.0.5 -> 10.30.0.9"), "{audit}");
}

/// 끄면(다시 켜면) 끝나고, 시한이 지나도 끝난다. 전환 중 또 바꾸면 옛 주소를 모으고, 체계마다 둘을 넘으면 409.
#[tokio::test]
async fn stopping_or_timing_out_ends_the_transition() {
    let t = T::start().await;
    t.vm("a", "10.30.0.5", true).await;
    assert_eq!(t.set_ips("a", &["10.30.0.9"]).await.0, StatusCode::OK);
    assert_eq!(t.set_ips("a", &["10.30.0.11"]).await.0, StatusCode::OK);
    let vm = t.get("a").await;
    assert_eq!(
        vm["spec"]["nics"][0]["ip_transition"]["old_ips"],
        json!(["10.30.0.5", "10.30.0.9"])
    );
    let (status, body) = t.set_ips("a", &["10.30.0.12"]).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ip_transition_busy");
    // 시한: 저장소에서 시한을 지난 것으로 바꾼다.
    let mut stored = t.env.cluster.get_by_name::<VmSpec>("a").unwrap().unwrap();
    stored.spec.nics[0]
        .ip_transition
        .as_mut()
        .unwrap()
        .expires_at = 1;
    t.env
        .cluster
        .update_spec(stored.id, None, stored.labels.clone(), &stored.spec)
        .await
        .unwrap();
    assert_eq!(
        t.tick().await,
        vec![("a".to_string(), 0, EndReason::Timeout)]
    );

    // 끄기: 살아 있지 않은 전환은 바로 놓는다.
    assert_eq!(t.set_ips("a", &["10.30.0.5"]).await.0, StatusCode::OK);
    let stopped = t.admin.act("a", "stop").await;
    assert_eq!(stopped["status"]["state"], "succeeded", "{stopped}");
    let mut req = vm_request("b");
    req["spec"]["nics"] = json!([{ "network": "t", "model": "virtio", "ips": ["10.30.0.11"] }]);
    let (status, body) = t.admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        t.tick().await,
        vec![("a".to_string(), 0, EndReason::Restarted)]
    );
    // 꺼진 VM의 주소 바꾸기는 전환이 없다.
    assert_eq!(t.set_ips("a", &["10.30.0.20"]).await.0, StatusCode::OK);
    assert!(t.get("a").await["spec"]["nics"][0]["ip_transition"].is_null());
}

/// 모든 노드가 `live-nic-ip`를 알지 않으면 지금처럼 409 `vm_running`이고, 에이전트로 적용은 409 `cluster_upgrading`이다.
#[tokio::test]
async fn a_mixed_version_cluster_keeps_refusing() {
    let t = T::start().await;
    t.vm("a", "10.30.0.5", true).await;
    t.env.without_feature(LIVE_NIC_IP).await;
    let (status, body) = t.set_ips("a", &["10.30.0.9"]).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_running");
    let (status, body) = t.admin.post("/vms/a/nics/0/guest-apply", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    assert!(t.tick().await.is_empty());
}

/// 에이전트로 적용: Orbivisor 에이전트면 `orbivisor-net-apply`(IPAM 주소로 만든 요청), 아니면 열린 `guest-exec`의 정해진 명령,
/// 둘 다 없으면 409 `guest_apply_refused`. 읽기만 하는 사용자는 403.
#[tokio::test]
async fn applying_the_address_through_the_guest_agent() {
    let t = T::start().await;
    let id = t.vm("a", "10.30.0.5", true).await;
    let mut fs = MockGuestFs::linux(&[]);
    fs.net_apply = true;
    t.env.hv.set_guest_fs(id, fs);
    let (status, body) = t.admin.post("/vms/a/nics/0/guest-apply", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (
            body["via"].as_str(),
            body["method"].as_str(),
            body["persistent"].as_bool()
        ),
        (Some("orbivisor-agent"), Some("nmcli"), Some(false))
    );
    let ops = t.env.hv.guest_fs(id).unwrap().ops;
    let mac = t.get("a").await["spec"]["nics"][0]["mac"].clone();
    let sent: Value =
        serde_json::from_str(ops.last().unwrap().trim_start_matches("net-apply ")).unwrap();
    assert_eq!(
        sent,
        json!({ "mac": mac, "dhcp": true, "addresses": [], "gateways": [], "dns": [] })
    );

    // qemu-ga처럼 `orbivisor-net-apply`가 없고 guest-exec가 열림: 게스트가 알린 이름으로 정해진 명령
    t.env.hv.set_guest_fs(id, MockGuestFs::linux(&[]));
    t.guest_reports("a", &["10.30.0.5"]).await;
    let (status, body) = t.admin.post("/vms/a/nics/0/guest-apply", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["via"], "guest-exec");
    assert_eq!(body["method"], "networkctl");
    // DHCP를 다시 받은 것은 게스트 설정 그대로라 다시 켜도 남는다.
    assert_eq!(body["persistent"], true);
    let ops = t.env.hv.guest_fs(id).unwrap().ops;
    assert_eq!(
        ops.last().unwrap(),
        "exec /usr/bin/networkctl reconfigure eth0"
    );
    // 게스트가 이상한 이름을 알리면 돌리지 않는다.
    let mut nics = t.guest.nics.lock().unwrap().get(&id).cloned().unwrap();
    nics[0].name = "-x;reboot".into();
    t.guest.nics.lock().unwrap().insert(id, nics);
    let (status, body) = t.admin.post("/vms/a/nics/0/guest-apply", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "guest_apply_refused");

    // guest-exec도 막힘(RHEL qemu-ga 기본)
    let mut fs = MockGuestFs::linux(&[]);
    fs.exec = false;
    t.env.hv.set_guest_fs(id, fs);
    let (status, body) = t.admin.post("/vms/a/nics/0/guest-apply", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "guest_apply_refused");
    assert!(
        body["message"].as_str().unwrap().contains("console"),
        "{body}"
    );

    let (status, _) = t.admin.post("/vms/a/nics/7/guest-apply", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let viewer = t.env.user("viewer1", "viewer").await;
    let (status, _) = viewer.post("/vms/a/nics/0/guest-apply", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    t.env.audit_written().await;
    let (_, audit) = t.admin.get("/audit?limit=200").await;
    assert!(
        audit
            .to_string()
            .contains("vm nic apply a nic0 via orbivisor-agent nmcli"),
        "{audit}"
    );
}
