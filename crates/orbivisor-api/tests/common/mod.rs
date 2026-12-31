//! 노드 하나짜리 클러스터, Mock 하이퍼바이저, reconciler, Task 실행기 위에 API 서버를 띄우는 하네스.
#![allow(dead_code)]

pub mod acme;
pub mod anthropic;
pub mod authenticator;
pub mod bundle;
pub mod collector;
pub mod esxi;
pub mod fake_apt;
pub mod fake_bmc;
pub mod fake_pdu;
pub mod file_restore;
pub mod fleet_sim;
pub mod flows;
pub mod idp;
pub mod ldap;
pub mod mcp;
pub mod openai;
pub mod promtext;
pub mod saml;
pub mod tunnel;
pub mod usb;
pub mod ustar;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::serve::ListenerExt;
use openraft::ServerState;
use orbivisor_api::vm_imports::ImportCredentials;
use orbivisor_api::{AppState, AuditConfig, AuditLog, TaskRunner, TaskRunnerConfig, hash_password};
use orbivisor_cluster::memnet::MemRouter;
use orbivisor_cluster::types::{NodeId, OrbNode};
use orbivisor_cluster::{Cluster, ClusterConfig};
use orbivisor_driver::{
    Capacity, DirStorage, DiskLocation, DriverError, Hypervisor, MockHypervisor, Storage,
    VolumeInfo, VolumeSource,
};
use orbivisor_reconciler::{
    GUEST_PING_INTERVAL, Reconciler, ReconcilerConfig, ReconcilerHandle, RestartBackoff,
};
use orbivisor_types::audit::{AuditEntry, AuditQuery, AuditTarget};
use orbivisor_types::auth::{Role, UserSpec};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::node::{FEATURES, NodeSpec, NodeStatus, PoolState};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{DiskKind, ImageFormat};
use orbivisor_types::storage::{
    PoolBackend, SourceFormat, StoragePool, StoragePoolSpec, pool_kind_supports_snapshots,
};
use orbivisor_types::version::BUILD;
use orbivisor_types::vm::Arch;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

pub const WAIT: Duration = Duration::from_secs(10);
pub const ADMIN_PASSWORD: &str = "admin-password";

pub struct Env {
    pub cluster: Arc<Cluster>,
    pub hv: Arc<MockHypervisor>,
    pub node: Uuid,
    pub base: String,
    pub dir: TempDir,
    /// API 서버의 상태. 예약 작업처럼 상태를 받는 반복 작업을 띄울 때 쓴다.
    pub state: Arc<AppState>,
    /// 클러스터의 시험망. 노드(관찰 노드 등)를 더할 때 쓴다.
    pub router: MemRouter,
    reconciler: Option<Reconciler>,
    runner: Option<TaskRunner>,
    server: tokio::task::JoinHandle<()>,
}

/// NFS 풀을 마운트하는 디렉터리. 테스트는 dir 풀만 쓰므로 쓰이지 않는다.
pub const MOUNT_ROOT: &str = "/nonexistent/opl-pools";

pub fn reconciler_config(node: Uuid) -> ReconcilerConfig {
    ReconcilerConfig {
        node,
        mount_root: MOUNT_ROOT.into(),
        storage: Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT)),
        resync_interval: Duration::from_secs(3600),
        acpi_timeout: Duration::from_millis(300),
        retry_interval: Duration::from_millis(100),
        restart: RestartBackoff {
            initial: Duration::from_millis(50),
            max: Duration::from_millis(200),
            max_failures: 3,
            window: Duration::from_secs(60),
        },
        guest_ping_interval: GUEST_PING_INTERVAL,
        guest_health_interval: Duration::from_secs(30),
        firmware: None,
        state_dir: None,
        firmware_sync_interval: orbivisor_reconciler::FIRMWARE_SYNC_INTERVAL,
        guest_info: None,
        guest_info_interval: orbivisor_reconciler::GUEST_INFO_INTERVAL,
        ha: None,
        firewall: None,
        ft: None,
        boot_id: Some("boot-1".into()),
        replica_dir: "/nonexistent/opl-replicas".into(),
        host_alloc: Arc::new(orbivisor_reconciler::HostAllocator::new(node, None)),
        gpu_alloc: Arc::new(orbivisor_reconciler::GpuAllocator::new(node, "/")),
        final_read: None,
        guest_tools: None,
        free_page_reporting: false,
        keys: None,
        dhcp_wake: None,
    }
}

/// API 서버와 같은 업로드 디렉터리를 쓰는 Task 실행기 설정. VM 상태 디렉터리는 `{dir}/state`다.
pub fn runner_config(node: Uuid, dir: &Path) -> TaskRunnerConfig {
    let mut config = TaskRunnerConfig::new(node);
    config.poll_interval = Duration::from_millis(20);
    config.upload_dir = Some(dir.join("uploads"));
    config.state_dir = Some(dir.join("state"));
    config.migration_disks = Some(dir.join("migration-disks"));
    // 핫플러그 떼기·줄이기의 시간 제한 길을 짧게 본다.
    config.hotplug_timeout = Duration::from_millis(200);
    // 받기 시험은 127.0.0.1의 시험 서버에서 받는다.
    config.download_allow_private = true;
    // 저장소 백업(계획 68): 짧은 소켓 경로, 빠른 잠금 기다림
    config.backup_run_dir = "/tmp".into();
    config.store_poll = Duration::from_millis(20);
    config
}

impl Env {
    pub async fn start() -> Self {
        Self::start_with(|_| {}, |_| async {}).await
    }

    /// `tweak`로 reconciler 설정을 바꾸고, `before_runner`로 Task 실행기가 뜨기 전에 저장소를 채운다.
    pub async fn start_with<F, Fut>(
        tweak: impl FnOnce(&mut ReconcilerConfig),
        before_runner: F,
    ) -> Self
    where
        F: FnOnce(Arc<Cluster>) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        // 큰 future를 힙에 둔다: 여러 Env를 차례로 띄우는 시험이 디버그 빌드의 시험 스레드 스택(2 MiB)을 넘지 않게
        // (모든 길 — 리뷰 1 M5).
        Box::pin(Self::start_full(tweak, before_runner, |_| {})).await
    }

    /// `tweak_state`로 API 상태를 바꾼다(예: 게스트 에이전트 소스).
    pub async fn start_with_state(tweak_state: impl FnOnce(&mut AppState)) -> Self {
        Box::pin(Self::start_full(|_| {}, |_| async {}, tweak_state)).await
    }

    pub async fn start_full<F, Fut>(
        tweak: impl FnOnce(&mut ReconcilerConfig),
        before_runner: F,
        tweak_state: impl FnOnce(&mut AppState),
    ) -> Self
    where
        F: FnOnce(Arc<Cluster>) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let dir = TempDir::new().unwrap();
        let router = MemRouter::default();
        let id = NodeId(Uuid::now_v7());
        let mut config = ClusterConfig::new(id, dir.path().join("cluster"));
        config.raft = openraft::Config {
            heartbeat_interval: 50,
            election_timeout_min: 300,
            election_timeout_max: 600,
            ..Default::default()
        };
        // opld처럼 저장된 비밀을 API의 키 고리로 푼다(계획 172).
        let keys = Arc::new(orbivisor_api::KeyRing::open(dir.path().join("keys")));
        let cluster = Cluster::open(config, router.network(id)).await.unwrap();
        let cluster = Arc::new(cluster.with_secret_keys(keys.clone()));
        router.register(id, &cluster);
        cluster
            .initialize(BTreeMap::from([(id, OrbNode::single(id.to_string()))]))
            .await
            .unwrap();
        cluster
            .raft()
            .unwrap()
            .wait(Some(WAIT))
            .metrics(|m| m.state == ServerState::Leader, "leader")
            .await
            .unwrap();
        let node = id.0;

        let mut me = Resource::new(
            "node1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "127.0.0.1:0".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        me.id = node;
        me.status = NodeStatus {
            ovn_pins: Vec::new(),
            os_patches: None,
            san: None,
            ha_profile: None,
            lease_losses: Vec::new(),
            unstable: None,
            crypto: None,
            lockdown: None,
            security: None,
            attestation: None,
            exec_watch: None,
            ca: None,
            confidential: None,
            containers: None,
            shares: None,
            ft: None,
            dhcp: None,
            sdn: None,
            qos: false,
            vhost_net: false,
            topology: None,
            cpu: None,
            online: true,
            cpus: 4,
            memory_mib: 8192,
            memory_installed_mib: None,
            memory_kdump_mib: None,
            ceph_key_gen: None,
            hypervisor: "mock".into(),
            bridges: vec![],
            // 테스트 VM은 virt(aarch64) 머신이다.
            arch: Some(Arch::Aarch64),
            pools: Default::default(),
            ha: None,
            underlay: None,
            firewall: false,
            version: None,
            updates: None,
            features: vec![],
            cluster_addresses: vec![],
            shutdown: None,
            fence_check: None,
            interfaces: vec![],
            checks: vec![],
            hotplug: None,
            // Mock 하이퍼바이저의 기본 능력(swtpm·Secure Boot 펌웨어 있음)
            firmware_caps: Some(orbivisor_types::node::FirmwareCaps {
                tpm: true,
                secure_boot: true,
            }),
            backup_stores: Vec::new(),
            file_restore: None,
            hardware: None,
            flows: None,
            known_ports: Default::default(),
            power: None,
            gpus: None,
            guest_tools: None,
            qemu_isolation: None,
            started_at: None,
            data_format: None,
            audit: None,
            components: Default::default(),
            wire: None,
            mirrors: Vec::new(),
            bgp: Vec::new(),
            evpn: None,
            usb: Vec::new(),
            boot_id: None,
        };
        // 이 노드는 지금 빌드를 돌린다.
        me.status.version = Some(BUILD.into());
        me.status.features = FEATURES.iter().map(|f| f.to_string()).collect();
        cluster.create(&me).await.unwrap();
        let admin = Resource::new(
            "admin",
            UserSpec {
                password_hash: hash_password(ADMIN_PASSWORD.into()).await.unwrap(),
                role: Role::Admin,
                session_epoch: 0,
                realm: None,
                subject: None,
                external_groups: vec![],
                password: Default::default(),
                scim: None,
            },
        );
        cluster.create(&admin).await.unwrap();
        seed_cluster_info(&cluster).await;
        before_runner(cluster.clone()).await;

        let hv = Arc::new(MockHypervisor::default());
        let hv_dyn: Arc<dyn Hypervisor> = hv.clone();
        let storage: Arc<dyn Storage> = Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT));
        // opld처럼 API와 Task 실행기가 ESXi 자격 증명을 함께 쓴다.
        let credentials: Arc<ImportCredentials> = Arc::default();
        let mut state = AppState::new(
            cluster.clone(),
            node,
            hv_dyn.clone(),
            dir.path().join("uploads"),
        );
        state.import_credentials = credentials;
        state.keys = keys;
        // 감사 로그는 `{dir}/audit`에 적는다.
        state.audit = Arc::new(
            AuditLog::open(AuditConfig {
                dir: dir.path().join("audit"),
                node: "node1".into(),
                max_file_size: 1 << 20,
                max_files: 2,
            })
            .unwrap(),
        );
        tweak_state(&mut state);
        let state = Arc::new(state);
        // opld처럼 VM 맞추기가 API의 KEK 고리로 암호화 디스크의 문구를 푼다(계획 103 — 암호화 VM 켜기).
        let mut rc = reconciler_config(node);
        rc.keys = Some(state.keys.clone());
        tweak(&mut rc);
        let reconciler = Reconciler::spawn(cluster.clone(), hv_dyn.clone(), rc);
        // 진짜 저장소(qemu-img)가 암호화 볼륨을 열 때 이 클러스터의 볼륨 기록·KEK로 푼다(계획 103-3 — opld와 같다).
        orbivisor_driver::add_volume_keys(Arc::new(
            orbivisor_reconciler::resolve::ClusterVolumeKeys {
                cluster: Arc::downgrade(&cluster),
                keys: state.keys.clone(),
            },
        ));
        let mut config = runner_config(node, dir.path());
        config.import_credentials = state.import_credentials.clone();
        // opld처럼 노드 비우기 Task가 API 상태를 쓴다.
        config.api = Some(state.clone());
        let runner = TaskRunner::spawn(
            cluster.clone(),
            storage,
            hv_dyn,
            reconciler.handle(),
            config,
        )
        .await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = orbivisor_api::router(state.clone());
        let server = tokio::spawn(async move {
            // opld처럼 연결 주소를 넘겨 시도 제한이 클라이언트 IP로 센다.
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            .unwrap();
        });
        Env {
            cluster,
            hv,
            node,
            base,
            dir,
            state,
            router,
            reconciler: Some(reconciler),
            runner: Some(runner),
            server,
        }
    }

    /// 인증 없는 클라이언트
    pub fn anonymous(&self) -> Client {
        Client {
            base: self.base.clone(),
            http: reqwest::Client::new(),
            token: None,
        }
    }

    /// 로그인해 API 토큰을 만들고, 그 토큰을 쓰는 클라이언트를 돌려준다.
    pub async fn login(&self, user: &str, password: &str) -> Client {
        login_at(&self.base, user, password).await
    }

    /// 이 노드가 기능 `feature`를 모르는 것처럼(섞인 판 흉내 — 옛 노드가 남은 클러스터의 동작을 볼 때)
    pub async fn without_feature(&self, feature: &str) {
        let mut node = self
            .cluster
            .get::<orbivisor_types::node::NodeSpec>(self.node)
            .unwrap()
            .unwrap();
        node.status.features.retain(|f| f != feature);
        self.cluster
            .update_status::<orbivisor_types::node::NodeSpec>(self.node, &node.status)
            .await
            .unwrap();
    }

    pub async fn with_feature(&self, feature: &str) {
        let mut node = self
            .cluster
            .get::<orbivisor_types::node::NodeSpec>(self.node)
            .unwrap()
            .unwrap();
        node.status.features.push(feature.into());
        self.cluster
            .update_status::<orbivisor_types::node::NodeSpec>(self.node, &node.status)
            .await
            .unwrap();
    }

    /// 지금까지 넣은 감사 항목이 파일에 적히기를 기다린다. 응답은 쓰기 스레드를 기다리지 않으므로 `GET /audit`를 한 번만 읽는
    /// 시험은 먼저 부른다. 큐는 순서대로 쓰이므로 표식 항목이 보이면 앞의 것도 다 적힌 것이다.
    pub async fn audit_written(&self) {
        let target = AuditTarget {
            kind: "test".into(),
            key: "written".into(),
        };
        let marker = AuditEntry {
            // 사용자 없는 항목은 IP별 제한에 걸린다.
            user: Some("test".into()),
            ..orbivisor_api::audit::system_entry("test.written", target, "")
        };
        let id = marker.id;
        self.state.audit.record(marker);
        let start = Instant::now();
        loop {
            let entries = self
                .state
                .audit
                .read(AuditQuery {
                    since: 0,
                    until: u64::MAX,
                    user: None,
                    action: Some("test.written".into()),
                    limit: 1000,
                    folders: None,
                    folder_paths: Vec::new(),
                })
                .await
                .unwrap();
            if entries.iter().any(|e| e.id == id) {
                return;
            }
            assert!(start.elapsed() < WAIT, "the audit log is not written");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub async fn admin(&self) -> Client {
        self.login("admin", ADMIN_PASSWORD).await
    }

    /// 관리자로 사용자를 만들고 그 사용자로 로그인한다.
    pub async fn user(&self, name: &str, role: &str) -> Client {
        let admin = self.admin().await;
        let (status, body) = admin
            .post(
                "/users",
                json!({ "name": name, "password": "password-1", "role": role }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        self.login(name, "password-1").await
    }

    /// reconciler의 핸들(마이그레이션 보류 등)
    pub fn reconciler(&self) -> ReconcilerHandle {
        self.reconciler.as_ref().unwrap().handle()
    }

    pub async fn stop_runner(&mut self) {
        self.runner.take().unwrap().shutdown().await;
    }

    pub async fn start_runner(&mut self) {
        self.start_runner_with(Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT)))
            .await;
    }

    /// `storage`를 쓰는 Task 실행기를 띄운다.
    pub async fn start_runner_with(&mut self, storage: Arc<dyn Storage>) {
        self.start_runner_config(storage, |_| {}).await;
    }

    /// `storage`를 쓰고 `tweak`으로 설정을 바꾼 Task 실행기를 띄운다.
    pub async fn start_runner_config(
        &mut self,
        storage: Arc<dyn Storage>,
        tweak: impl FnOnce(&mut TaskRunnerConfig),
    ) {
        let mut config = runner_config(self.node, self.dir.path());
        config.import_credentials = self.state.import_credentials.clone();
        config.api = Some(self.state.clone());
        tweak(&mut config);
        // 실행기 future를 힙에 둔다: 그 타입이 깊어 새 rustc(1.99)가 이 async 본문의 레이아웃을 셈할 때 쿼리
        // 깊이 한도를 넘는다("queries overflow the depth limit").
        self.runner = Some(
            Box::pin(TaskRunner::spawn(
                self.cluster.clone(),
                storage,
                self.hv.clone(),
                self.reconciler.as_ref().unwrap().handle(),
                config,
            ))
            .await,
        );
    }

    /// 이 노드가 풀을 준비됐다고 알린 것처럼 기록한다([`mark_pool_ready`]).
    pub async fn pool_ready(&self, pool: &str) {
        mark_pool_ready(&self.cluster, self.node, pool).await;
    }

    pub async fn pid(&self, id: Uuid) -> Option<u32> {
        self.hv.inspect(id).await.unwrap().map(|s| s.pid)
    }

    /// 이 클러스터 CA 인증서(PEM)
    pub fn ca_pem(&self) -> String {
        let info = self.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
        info.spec.ca_cert_pem
    }

    /// 이 클러스터 CA 인증서의 지문(`sha256:…`)
    pub fn ca_fingerprint(&self) -> String {
        orbivisor_peer::pki::fingerprint(&self.ca_pem()).unwrap()
    }

    /// 같은 라우터를 이 클러스터 CA가 `node-x`(127.0.0.1이 아님)로 서명한 인증서로 HTTPS 서비스한다.
    /// 다른 클러스터가 원격으로 등록할 때 쓴다. `GET /cluster/ca`를 받은 수를 센다. 돌려준 서버를 버리면
    /// 멈춘다.
    pub async fn serve_tls(&self) -> TlsServer {
        self.serve_tls_with(|app| app).await
    }

    /// [`Env::serve_tls`]와 같되 `tweak`으로 라우터를 바꾼다(가짜 원격 응답 등).
    pub async fn serve_tls_with(
        &self,
        tweak: impl FnOnce(axum::Router) -> axum::Router,
    ) -> TlsServer {
        let info = self.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
        let ca = orbivisor_peer::pki::ClusterCa {
            cert_pem: info.spec.ca_cert_pem,
            key_pem: info.spec.ca_key_pem,
        };
        let (key_pem, csr) = orbivisor_peer::pki::node_key_and_csr().unwrap();
        let tls = orbivisor_peer::pki::NodeTls {
            cert_pem: ca.sign_node(&csr, self.node, &["node-x".into()]).unwrap(),
            ca_pem: ca.cert_pem,
            key_pem,
        };
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", tcp.local_addr().unwrap());
        let config = orbivisor_peer::tls::api_server_config(&tls).unwrap();
        // opld처럼 연결 주소를 넘긴다.
        let listener = orbivisor_peer::tls::TlsListener::new(tcp, config)
            .unwrap()
            .tap_io(|_| {});
        let ca_hits = Arc::new(AtomicUsize::new(0));
        let hits = ca_hits.clone();
        let app =
            tweak(orbivisor_api::router(self.state.clone())).layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    if req.uri().path() == "/api/v1/cluster/ca" {
                        hits.fetch_add(1, Ordering::SeqCst);
                    }
                    next.run(req)
                },
            ));
        let task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        TlsServer { url, ca_hits, task }
    }
}

/// [`Env::serve_tls`]의 HTTPS 서버. 버리면 새 연결을 받지 않는다.
pub struct TlsServer {
    /// `https://127.0.0.1:<포트>`
    pub url: String,
    /// `GET /api/v1/cluster/ca`를 받은 수
    pub ca_hits: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[derive(Clone)]
pub struct Client {
    pub base: String,
    pub http: reqwest::Client,
    pub token: Option<String>,
}

impl Client {
    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let r = self
            .http
            .request(method, format!("{}/api/v1{path}", self.base));
        match &self.token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    }

    pub async fn send(&self, r: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let resp = r.send().await.unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        let body = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        (status, body)
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(self.req(reqwest::Method::GET, path)).await
    }

    pub async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(self.req(reqwest::Method::POST, path).json(&body))
            .await
    }

    pub async fn put(&self, path: &str, body: Value, if_match: Option<u64>) -> (StatusCode, Value) {
        let mut r = self.req(reqwest::Method::PUT, path).json(&body);
        if let Some(rev) = if_match {
            r = r.header("if-match", rev.to_string());
        }
        self.send(r).await
    }

    /// [`Client::put`]와 같되 응답 헤더 `orbivisor-task`(있으면)도 돌려준다.
    pub async fn put_task(&self, path: &str, body: Value) -> (StatusCode, Option<String>, Value) {
        let resp = self
            .req(reqwest::Method::PUT, path)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let task = resp
            .headers()
            .get("orbivisor-task")
            .map(|v| v.to_str().unwrap().to_string());
        let text = resp.text().await.unwrap();
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, task, body)
    }

    /// `method` 요청을 보내고 응답 헤더(`orbivisor-task`·`orbivisor-warning` 등)도 돌려준다.
    pub async fn send_headers(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Value,
    ) -> (StatusCode, reqwest::header::HeaderMap, Value) {
        let resp = self.req(method, path).json(&body).send().await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp.text().await.unwrap();
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, headers, body)
    }

    pub async fn patch(
        &self,
        path: &str,
        body: Value,
        if_match: Option<u64>,
    ) -> (StatusCode, Value) {
        let mut r = self.req(reqwest::Method::PATCH, path).json(&body);
        if let Some(rev) = if_match {
            r = r.header("if-match", rev.to_string());
        }
        self.send(r).await
    }

    pub async fn delete(&self, path: &str) -> (StatusCode, Value) {
        self.send(self.req(reqwest::Method::DELETE, path)).await
    }

    /// `If-Match`를 단 DELETE
    pub async fn delete_if(&self, path: &str, revision: u64) -> (StatusCode, Value) {
        self.send(
            self.req(reqwest::Method::DELETE, path)
                .header("if-match", revision.to_string()),
        )
        .await
    }

    pub async fn upload(&self, path: &str, body: Vec<u8>) -> (StatusCode, Value) {
        self.send(self.req(reqwest::Method::POST, path).body(body))
            .await
    }

    /// Task가 끝날 때까지 기다려 마지막 모습을 돌려준다.
    pub async fn wait_task(&self, task: &Value) -> Value {
        let id = task["id"].as_str().expect("task id");
        let deadline = Instant::now() + WAIT;
        loop {
            let (status, task) = self.get(&format!("/tasks/{id}")).await;
            assert_eq!(status, StatusCode::OK, "{task}");
            let state = task["status"]["state"].as_str().unwrap_or("pending");
            if state == "succeeded" || state == "failed" {
                return task;
            }
            assert!(Instant::now() < deadline, "task did not finish: {task}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// 동작을 요청하고 Task가 끝날 때까지 기다린다.
    pub async fn act(&self, vm: &str, action: &str) -> Value {
        let (status, task) = self
            .post(&format!("/vms/{vm}/actions/{action}"), Value::Null)
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        self.wait_task(&task).await
    }
}

/// `base`의 API에 로그인해 API 토큰을 만들고, 그 토큰을 쓰는 클라이언트를 돌려준다.
pub async fn login_at(base: &str, user: &str, password: &str) -> Client {
    let http = reqwest::Client::new();
    let resp = http
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": user, "password": password }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "login as {user}");
    let cookie = resp
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let resp = http
        .post(format!("{base}/api/v1/tokens"))
        .header("cookie", cookie)
        .json(&json!({ "name": format!("{user}-{}", Uuid::new_v4().simple()) }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body: Value = resp.json().await.unwrap();
    let client = Client {
        base: base.to_string(),
        http,
        token: Some(body["secret"].as_str().unwrap().to_string()),
    };
    // 토큰의 첫 사용은 마지막 사용 시각을 적는다(계획 88 — Raft 쓰기 하나). "아무것도 쓰지 않음"을 보는 시험이 그 쓰기를 세지 않게
    // 로그인에서 한 번 쓴다.
    let (status, _) = client.get("/tokens").await;
    assert_eq!(status, StatusCode::OK);
    client
}

/// opld의 풀 새로 고침 대신 `node`가 풀 `pool`을 준비됐다고 알린 것처럼 기록한다. 배치와 볼륨
/// Task 노드는 준비된 노드만 고른다.
pub async fn mark_pool_ready(cluster: &Cluster, node: Uuid, pool: &str) {
    let state = PoolState {
        ready: true,
        ..Default::default()
    };
    set_pool_state(cluster, node, pool, state).await;
}

/// `node`가 풀 `pool`의 상태를 `state`로 알린 것처럼 기록한다. 상태의 `pool_id`는 그 풀의 id로 채운다.
pub async fn set_pool_state(cluster: &Cluster, node: Uuid, pool: &str, mut state: PoolState) {
    state.pool_id = cluster
        .get_by_name::<StoragePoolSpec>(pool)
        .unwrap()
        .expect("create the pool first")
        .id;
    let mut n = cluster.get::<NodeSpec>(node).unwrap().unwrap();
    n.status.pools.insert(pool.into(), state);
    cluster
        .update_status::<NodeSpec>(node, &n.status)
        .await
        .unwrap();
}

/// 클러스터 정보(이름 `test`, 새 CA)를 저장소에 만든다. 클러스터를 만들 때 opld가 하는 일이다.
pub async fn seed_cluster_info(cluster: &Cluster) {
    let ca = orbivisor_peer::pki::ClusterCa::generate("test").unwrap();
    let info = Resource::new(
        "test",
        orbivisor_types::cluster::ClusterSpec {
            ca_cert_pem: ca.cert_pem,
            ca_key_pem: ca.key_pem,
            ..Default::default()
        },
    );
    cluster.create(&info).await.unwrap();
}

/// CA를 교체해 CA 키를 잠근 클러스터처럼 평문 CA 키를 지운다(계획 171).
#[allow(dead_code)]
pub async fn lock_ca(cluster: &Cluster) {
    use orbivisor_types::ca::SharedKey;
    use orbivisor_types::cluster::ClusterSpec;
    let info = cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let mut spec = info.spec;
    spec.shared_key = Some(SharedKey::new(std::mem::take(&mut spec.ca_key_pem)));
    cluster
        .update_spec(info.id, None, info.labels, &spec)
        .await
        .unwrap();
}

/// 디스크 없는 작은 VM 생성 요청
pub fn vm_request(name: &str) -> Value {
    json!({
        "name": name,
        "spec": {
            "cpu": { "cores": 1 },
            "memory_mib": 256,
            "machine": "virt",
            "nics": [ { "network": "user", "model": "virtio" } ]
        }
    })
}

/// 라이브 예약 본문에 원본 QEMU의 하드웨어 기록을 싣는다(계획 90-7): MAC이 없는 NIC에는 VM id로 정한 MAC을 주고
/// (도는 VM은 MAC이 정해져 있다) `vm.spec`으로 켠 모양을 `hardware`로 둔다.
#[allow(dead_code)]
pub fn add_running_hardware(body: &mut Value) {
    let id: Uuid = serde_json::from_value(body["vm"]["id"].clone()).unwrap();
    let b = id.as_bytes();
    let spec = &mut body["vm"]["spec"];
    for (n, nic) in spec["nics"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if nic.get("mac").is_none() {
            nic["mac"] = json!(format!("52:54:00:{:02x}:{:02x}:{:02x}", b[14], b[15], n));
        }
    }
    let s: orbivisor_types::vm::VmSpec = serde_json::from_value(spec.clone()).unwrap();
    body["hardware"] = json!({
        "cpu": s.cpu, "memory_mib": s.memory_mib, "firmware": s.firmware, "machine": s.machine,
        "disks": s.disks, "nics": s.nics,
    });
}

/// `FakeStorage::copy_sources`의 (대상, 원본, 태그, 잠금 무시)
pub type CopySource = (Uuid, Uuid, Option<String>, bool);

/// 파일 없이 볼륨 호출을 받아 기록하는 스토리지. `pause()` 뒤 처음 오는 `snapshot_revert`나
/// `resize_volume`은 `resume()`까지 멈춘다. 그사이 테스트가 다른 요청을 끼워 넣는다.
#[derive(Default)]
pub struct FakeStorage {
    /// 공유 폴더들(계획 194 2부): `create_share`가 만들고 `delete_share`가 지운다.
    pub shares: std::sync::Mutex<std::collections::BTreeSet<Uuid>>,
    /// 켜면 `create_share`가 실패한다.
    pub failing_shares: std::sync::atomic::AtomicBool,
    calls: std::sync::Mutex<Vec<(&'static str, Uuid)>>,
    sizes: std::sync::Mutex<std::collections::HashMap<Uuid, u64>>,
    /// 같은 id의 새 사본을 만든 볼륨(디스크 이동) — 다음 지우기는 옛 사본이다.
    moved: std::sync::Mutex<std::collections::HashSet<Uuid>>,
    /// 내용을 정한([`FakeStorage::seed`]) 볼륨의 스냅샷 (볼륨, 태그) 때의 내용
    snapshot_data: std::sync::Mutex<std::collections::HashMap<(Uuid, String), Vec<u8>>>,
    /// 태그를 만든 지 지난 시간([`FakeStorage::age_tag`])
    tag_ages: std::sync::Mutex<std::collections::HashMap<String, Duration>>,
    paused: std::sync::atomic::AtomicBool,
    reached: tokio::sync::Notify,
    release: tokio::sync::Notify,
    /// 남은 횟수만큼 `delete_volume`이 `PoolNotMounted`로 실패한다(풀이 아직 마운트되지 않음).
    unmounted_deletes: std::sync::Mutex<usize>,
    /// 이 볼륨의 `snapshot_create`는 실패한다.
    failing_creates: std::sync::Mutex<Vec<Uuid>>,
    /// 이 볼륨의 `snapshot_create`는 시간을 넘긴다(명령이 아직 돌 수 있다).
    timing_out_creates: std::sync::Mutex<Vec<Uuid>>,
    /// `copy_volume`으로 만든 볼륨과 그 형식
    copy_formats: std::sync::Mutex<Vec<(Uuid, ImageFormat)>>,
    /// `copy_volume`의 (대상, 원본, 태그, 잠금 무시)(계획 88 볼륨 복사)
    copy_sources: std::sync::Mutex<Vec<CopySource>>,
    /// `import_volume`으로 만든 볼륨과 그 형식
    import_formats: std::sync::Mutex<Vec<(Uuid, ImageFormat)>>,
    /// `resize_volume`이 크기를 이 단위로 올린다(LVM의 extent처럼). 0이면 그대로다.
    resize_unit: std::sync::Mutex<u64>,
    /// `reserve_snapshot`이 잡은 볼륨마다의 LV 크기(계획 91-3). 더 작은 요청은 늘리지 않는다.
    reserved: std::sync::Mutex<std::collections::HashMap<Uuid, u64>>,
    /// `reclaim_snapshot`의 (볼륨, 예약, 지우는 방법)(차례대로 — 계획 190)
    reclaims: std::sync::Mutex<Vec<(Uuid, u64, orbivisor_types::storage::WipeMode)>>,
    /// 켜면 `reclaim_snapshot`이 실패한다.
    failing_reclaims: std::sync::atomic::AtomicBool,
    /// `snapshot_many`로 한 번에 찍은 볼륨들
    snapshot_groups: std::sync::Mutex<Vec<Vec<Uuid>>>,
    /// 볼륨마다 스냅샷 태그(만든 순서). 만들기·지우기가 바꾼다.
    tags: std::sync::Mutex<std::collections::HashMap<Uuid, Vec<String>>>,
    /// 볼륨마다 남은 횟수만큼 `snapshot_delete`가 일시 오류다(앞 명령이 아직 돈다).
    busy_deletes: std::sync::Mutex<std::collections::HashMap<Uuid, usize>>,
    /// 막 만든 스냅샷 태그. `snapshot_tags_older_than`이 고르지 않는다.
    fresh_tags: std::sync::Mutex<Vec<String>>,
    /// 이 노드에서 켜져 있는 볼륨(풀 이름, 볼륨). `active_volumes`가 알리고 `deactivate_volume`이 뺀다.
    active: std::sync::Mutex<Vec<(String, Uuid)>>,
    /// 끄는 데 이만큼 걸리는 볼륨
    slow_deactivates: std::sync::Mutex<std::collections::HashMap<Uuid, std::time::Duration>>,
    /// 남은 횟수만큼 `exclusive_volume`이 일시 오류다(다른 노드가 아직 공유로 켜 두었다).
    held_exclusives: std::sync::Mutex<usize>,
    /// 이 노드에 있는 볼륨 파일: `create_volume`이 만들고(있으면 `VolumeExists`), `delete_volume`이
    /// 지운다. `place`로 미리 둔다.
    files: std::sync::Mutex<std::collections::HashSet<Uuid>>,
    /// `delete_volume`으로 지운 볼륨(차례대로)
    deleted: std::sync::Mutex<Vec<Uuid>>,
    /// `delete_volume`을 부른 (볼륨, 풀 이름)(차례대로)
    deleted_from: std::sync::Mutex<Vec<(Uuid, String)>>,
    /// 다른 이미지와 상관없이 풀 (이름)에 이미 있는 볼륨: 만들면 `VolumeExists`다. `place_in`으로 둔다.
    placed_in: std::sync::Mutex<std::collections::HashSet<(String, Uuid)>>,
    /// 남은 횟수만큼 `create_volume`이 만들어 놓고도 시간을 넘겼다고 답한다(명령이 뒤늦게 끝남).
    late_creates: std::sync::Mutex<usize>,
    /// `create_volume`이 다 만들기까지 걸리는 시간(디스크 전체를 0으로 채우는 공유 LVM의 raw처럼)
    create_time: std::sync::Mutex<std::time::Duration>,
    /// 남은 횟수만큼 `delete_volume`이 볼륨을 쓰는 것이 있다며 실패한다(일시 오류가 아니다).
    held_deletes: std::sync::Mutex<usize>,
    /// `create_volume`이 크기를 이 단위로 올린다. 0이면 그대로다.
    create_unit: std::sync::Mutex<u64>,
    /// `copy_volume`이 대상 크기를 이 단위로 올린다(블록 풀의 extent·LUKS 머리처럼). 0이면 그대로다.
    copy_unit: std::sync::Mutex<u64>,
    /// `volume_info`가 알릴 할당량(없으면 0)
    allocated: std::sync::Mutex<std::collections::HashMap<Uuid, u64>>,
    /// `deactivate_volume`의 (풀 이름, 볼륨)(차례대로)
    deactivations: std::sync::Mutex<Vec<(String, Uuid)>>,
    /// `activate_volume`의 볼륨(차례대로)
    activations: std::sync::Mutex<Vec<Uuid>>,
    /// 복제 겹층 호출(`create`·`commit`)과 볼륨(차례대로). 겹층이 없는 `commit_overlay`는 적지 않는다.
    overlays: std::sync::Mutex<Vec<(&'static str, Uuid)>>,
    /// 남은 횟수만큼 `commit_overlay`가 겹층을 남긴 채 실패한다(합치다 끊김).
    failing_commits: std::sync::Mutex<usize>,
    /// 있으면 `commit_overlay`가 (호출을 적은 뒤) 이 세마포어의 허가를 하나 받을 때까지 멈춘다(느린 합치기).
    commit_gate: std::sync::Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    /// 켜면 `volume_source`가 크기를 아는 볼륨에 `/fake/{id}`를 돌려준다(VM 내보내기 시험, 계획 72). 끄면 지원하지 않는다.
    sources: std::sync::atomic::AtomicBool,
    /// 남은 횟수만큼 `export_vmdk`가 반쯤 쓰고 실패한다.
    failing_exports: std::sync::Mutex<usize>,
    /// `open_target`으로 쓴 볼륨 내용(계획 72 VMware 이전 — 같은 프로세스 NBD 서버가 쓴다)
    contents: std::sync::Mutex<std::collections::HashMap<Uuid, Arc<std::sync::Mutex<Vec<u8>>>>>,
    /// `open_target`으로 연 수(볼륨마다)
    opened_targets: std::sync::Mutex<std::collections::HashMap<Uuid, usize>>,
    /// `write_to_nbd`로 보낸 볼륨(차례대로 — 계획 90-8 꺼진 채 옮기기의 원본)
    nbd_writes: std::sync::Mutex<Vec<Uuid>>,
    /// 남은 횟수만큼 `write_to_nbd`가 반쯤 쓰고 실패한다.
    failing_nbd_writes: std::sync::Mutex<usize>,
    /// `create_encrypted_volume`이 받은 LUKS 문구(볼륨마다 — 계획 103-3)
    keys: std::sync::Mutex<std::collections::HashMap<Uuid, String>>,
    /// `wipe_volume`의 (볼륨, 방법, 암호화)(차례대로 — 계획 127-5)
    wipes: std::sync::Mutex<Vec<(Uuid, orbivisor_types::storage::WipeMode, bool)>>,
    /// 남은 횟수만큼 `wipe_volume`이 실패한다.
    failing_wipes: std::sync::Mutex<usize>,
    /// `capacity`가 알릴 찬 비율(%)
    used_percent: std::sync::atomic::AtomicU64,
}

impl FakeStorage {
    /// 풀이 `percent`% 찼다.
    pub fn fill(&self, percent: u64) {
        self.used_percent.store(percent, Ordering::SeqCst);
    }

    /// 볼륨 `id`의 스냅샷 `tag`에 담긴 내용
    pub fn snapshot_contents(&self, id: Uuid, tag: &str) -> Option<Vec<u8>> {
        let all = self.snapshot_data.lock().unwrap();
        all.get(&(id, tag.to_string())).cloned()
    }

    /// `wipe_volume`의 (볼륨, 방법, 암호화)(차례대로, 실패 포함)
    pub fn wipes(&self) -> Vec<(Uuid, orbivisor_types::storage::WipeMode, bool)> {
        self.wipes.lock().unwrap().clone()
    }

    /// 이후 `n`번의 `wipe_volume`이 실패한다.
    pub fn fail_wipes(&self, n: usize) {
        *self.failing_wipes.lock().unwrap() = n;
    }

    /// `create_encrypted_volume`이 받은 문구(평문 볼륨은 없음)
    pub fn key(&self, id: Uuid) -> Option<String> {
        self.keys.lock().unwrap().get(&id).cloned()
    }

    pub fn calls(&self) -> Vec<(&'static str, Uuid)> {
        self.calls.lock().unwrap().clone()
    }

    /// `reclaim_snapshot`의 (볼륨, 예약, 지우는 방법)
    pub fn reclaims(&self) -> Vec<(Uuid, u64, orbivisor_types::storage::WipeMode)> {
        self.reclaims.lock().unwrap().clone()
    }

    pub fn fail_reclaims(&self, on: bool) {
        self.failing_reclaims
            .store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// `reserve_snapshot`이 잡은 LV 크기
    pub fn reserved(&self, id: Uuid) -> Option<u64> {
        self.reserved.lock().unwrap().get(&id).copied()
    }

    /// `volume_info`가 알릴 크기
    pub fn set_size(&self, id: Uuid, size_bytes: u64) {
        self.sizes.lock().unwrap().insert(id, size_bytes);
    }

    /// 볼륨 `id`의 파일이 이 노드에 이미 있다(`create_volume`이 `VolumeExists`). `volume_info`가 알릴
    /// 크기도 정한다.
    pub fn place(&self, id: Uuid, size_bytes: u64) {
        self.files.lock().unwrap().insert(id);
        self.set_size(id, size_bytes);
    }

    /// 볼륨 `id`의 파일과 받은 문구를 잊는다(다른 풀로 옮기는 사본이 `VolumeExists`가 되지 않게 — 가짜 저장소는 풀을
    /// 가르지 않는다).
    pub fn forget_file(&self, id: Uuid) {
        self.files.lock().unwrap().remove(&id);
        self.keys.lock().unwrap().remove(&id);
    }

    /// 볼륨 `id`의 파일이 이 노드에 있는지
    pub fn has_file(&self, id: Uuid) -> bool {
        self.files.lock().unwrap().contains(&id)
    }

    /// `delete_volume`으로 지운 볼륨(차례대로, 실패 제외)
    pub fn deleted(&self) -> Vec<Uuid> {
        self.deleted.lock().unwrap().clone()
    }

    /// `delete_volume`을 부른 (볼륨, 풀 이름)(차례대로, 실패 제외)
    pub fn deleted_from(&self) -> Vec<(Uuid, String)> {
        self.deleted_from.lock().unwrap().clone()
    }

    /// 풀 `pool`에 볼륨 `id`의 이미지가 이미 있는 것처럼 한다(다른 풀의 같은 id와 따로).
    pub fn place_in(&self, pool: &str, id: Uuid) {
        self.placed_in.lock().unwrap().insert((pool.into(), id));
    }

    fn has_placed(&self, pool: &StoragePool, id: Uuid) -> bool {
        let placed = self.placed_in.lock().unwrap();
        placed.contains(&(pool.name.clone(), id))
    }

    /// 다음 `create_volume` `n`번은 만들어 놓고도 시간을 넘겼다고 답한다.
    pub fn late_creates(&self, n: usize) {
        *self.late_creates.lock().unwrap() = n;
    }

    /// 이후의 `create_volume`이 이만큼 걸린다.
    pub fn slow_creates(&self, time: std::time::Duration) {
        *self.create_time.lock().unwrap() = time;
    }

    /// 다음 `n`번의 `delete_volume`이 볼륨을 쓰는 것이 있다며 실패한다.
    pub fn hold_deletes(&self, n: usize) {
        *self.held_deletes.lock().unwrap() = n;
    }

    /// 이후의 `create_volume`이 크기를 `unit` 단위로 올린다(LVM의 extent처럼). 0이면 그대로다.
    pub fn round_creates(&self, unit: u64) {
        *self.create_unit.lock().unwrap() = unit;
    }

    /// 이후의 `copy_volume`이 대상 크기를 `unit` 단위로 올린다(블록 풀처럼). 0이면 그대로다.
    pub fn round_copies(&self, unit: u64) {
        *self.copy_unit.lock().unwrap() = unit;
    }

    /// `activate_volume`의 볼륨(차례대로)
    pub fn activations(&self) -> Vec<Uuid> {
        self.activations.lock().unwrap().clone()
    }

    /// `deactivate_volume`의 (풀 이름, 볼륨)(차례대로)
    pub fn deactivations(&self) -> Vec<(String, Uuid)> {
        self.deactivations.lock().unwrap().clone()
    }

    /// `volume_info`가 알릴 할당량
    pub fn set_allocated(&self, id: Uuid, bytes: u64) {
        self.allocated.lock().unwrap().insert(id, bytes);
    }

    /// 다음 `n`번의 `delete_volume`이 `PoolNotMounted`로 실패한다.
    pub fn fail_deletes_unmounted(&self, n: usize) {
        *self.unmounted_deletes.lock().unwrap() = n;
    }

    /// 볼륨 `id`의 `snapshot_create`가 (호출을 기록한 뒤) 실패한다.
    pub fn fail_snapshot_create(&self, id: Uuid) {
        self.failing_creates.lock().unwrap().push(id);
    }

    /// 볼륨 `id`의 `snapshot_create`가 (호출을 기록한 뒤) `Timeout`으로 실패한다.
    pub fn time_out_snapshot_create(&self, id: Uuid) {
        self.timing_out_creates.lock().unwrap().push(id);
    }

    /// 이후의 `resize_volume`이 크기를 `unit` 단위로 올린다.
    pub fn round_resizes(&self, unit: u64) {
        *self.resize_unit.lock().unwrap() = unit;
    }

    /// `snapshot_many`로 한 번에 찍은 볼륨들(부른 순서)
    pub fn snapshot_groups(&self) -> Vec<Vec<Uuid>> {
        self.snapshot_groups.lock().unwrap().clone()
    }

    /// 볼륨 `id`의 스냅샷 태그(만든 순서)
    pub fn tags(&self, id: Uuid) -> Vec<String> {
        self.tags
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    /// 태그 `tag`를 막 만든 것으로 둔다(`snapshot_tags_older_than`이 고르지 않는다).
    pub fn mark_fresh(&self, tag: &str) {
        self.fresh_tags.lock().unwrap().push(tag.into());
    }

    /// 볼륨에 태그를 찍는다(실행 중인 VM의 스냅샷을 QEMU가 찍은 것처럼). 내용을 정한 볼륨이면 그 내용도 담는다.
    pub fn take_tag(&self, id: Uuid, tag: &str) {
        let mut tags = self.tags.lock().unwrap();
        tags.entry(id).or_default().push(tag.into());
        if let Some(data) = self.contents(id) {
            (self.snapshot_data.lock().unwrap()).insert((id, tag.into()), data);
        }
    }

    /// 태그 `tag`를 만든 지 `age`가 지난 것으로 둔다.
    pub fn age_tag(&self, tag: &str, age: Duration) {
        self.tag_ages.lock().unwrap().insert(tag.into(), age);
    }

    /// 볼륨 `id`의 스냅샷 태그를 바꾼다(Orbivisor 밖에서 만든 스냅샷 등).
    pub fn set_tags(&self, id: Uuid, tags: &[&str]) {
        let tags = tags.iter().map(|t| t.to_string()).collect();
        self.tags.lock().unwrap().insert(id, tags);
    }

    /// 볼륨 `id`의 다음 `n`번의 `snapshot_delete`가 (호출을 기록한 뒤) 일시 오류다.
    pub fn busy_snapshot_deletes(&self, id: Uuid, n: usize) {
        self.busy_deletes.lock().unwrap().insert(id, n);
    }

    /// 풀 `pool`의 볼륨 `id`가 이 노드에서 켜져 있는 것으로 둔다.
    pub fn set_active(&self, pool: &str, id: Uuid) {
        self.active.lock().unwrap().push((pool.into(), id));
    }

    /// 다음 `n`번의 `exclusive_volume`이 (호출을 기록한 뒤) 일시 오류다.
    pub fn hold_exclusives(&self, n: usize) {
        *self.held_exclusives.lock().unwrap() = n;
    }

    /// 볼륨 `id`를 끄는 데 `delay`가 걸리게 한다(호출은 바로 적는다).
    pub fn slow_deactivate(&self, id: Uuid, delay: std::time::Duration) {
        self.slow_deactivates.lock().unwrap().insert(id, delay);
    }

    /// 켜져 있는 볼륨들(켠 순서)
    pub fn active(&self) -> Vec<Uuid> {
        self.active
            .lock()
            .unwrap()
            .iter()
            .map(|(_, id)| *id)
            .collect()
    }

    /// `copy_volume`으로 만든 볼륨과 그 형식
    pub fn copy_formats(&self) -> Vec<(Uuid, ImageFormat)> {
        self.copy_formats.lock().unwrap().clone()
    }

    /// `copy_volume`의 (대상, 원본, 태그, 잠금 무시)(부른 차례)
    pub fn copy_sources(&self) -> Vec<CopySource> {
        self.copy_sources.lock().unwrap().clone()
    }

    /// `import_volume`으로 만든 볼륨과 그 형식
    pub fn import_formats(&self) -> Vec<(Uuid, ImageFormat)> {
        self.import_formats.lock().unwrap().clone()
    }

    /// 복제 겹층 호출(`create`·`commit`)과 볼륨(차례대로)
    pub fn overlays(&self) -> Vec<(&'static str, Uuid)> {
        self.overlays.lock().unwrap().clone()
    }

    /// 다음 `n`번의 `commit_overlay`가 (호출을 적은 뒤) 겹층을 남긴 채 실패한다.
    pub fn fail_commits(&self, n: usize) {
        *self.failing_commits.lock().unwrap() = n;
    }

    /// 이후의 `commit_overlay`가 (호출을 적은 뒤) 돌려준 세마포어에 허가가 생길 때까지 멈춘다(`add_permits`로 푼다).
    pub fn hold_commits(&self) -> Arc<tokio::sync::Semaphore> {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        *self.commit_gate.lock().unwrap() = Some(gate.clone());
        gate
    }

    /// 볼륨 `id`의 파일을 저장소 밖에서 지운 것처럼 없앤다(지우기로 적지 않는다).
    pub fn lose_file(&self, id: Uuid) {
        self.files.lock().unwrap().remove(&id);
        self.sizes.lock().unwrap().remove(&id);
    }

    pub fn pause(&self) {
        self.paused.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// `volume_source`가 원본을 돌려주게 한다(내보내기 시험).
    pub fn enable_sources(&self) {
        self.sources
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// 다음 `n`번의 `export_vmdk`가 실패한다.
    pub fn fail_exports(&self, n: usize) {
        *self.failing_exports.lock().unwrap() = n;
    }

    /// `open_target`으로 쓴 볼륨 `id`의 내용(쓰지 않았으면 없음)
    pub fn contents(&self, id: Uuid) -> Option<Vec<u8>> {
        self.contents
            .lock()
            .unwrap()
            .get(&id)
            .map(|d| d.lock().unwrap().clone())
    }

    /// 볼륨 `id`의 내용을 바꾼다(대상 게스트의 쓰기처럼 — 열지 않은 볼륨이면 없음).
    pub fn poke(&self, id: Uuid, offset: usize, data: &[u8]) {
        let all = self.contents.lock().unwrap();
        let mut d = all.get(&id).expect("volume was written").lock().unwrap();
        d[offset..offset + data.len()].copy_from_slice(data);
    }

    /// 볼륨 `id`의 내용을 정한다(꺼진 채 옮기기의 원본 — `write_to_nbd`가 보낸다). 크기도 그 길이로.
    pub fn seed(&self, id: Uuid, data: Vec<u8>) {
        self.set_size(id, data.len() as u64);
        self.files.lock().unwrap().insert(id);
        self.contents
            .lock()
            .unwrap()
            .insert(id, Arc::new(std::sync::Mutex::new(data)));
    }

    /// `write_to_nbd`로 보낸 볼륨(차례대로)
    pub fn nbd_writes(&self) -> Vec<Uuid> {
        self.nbd_writes.lock().unwrap().clone()
    }

    /// 다음 `n`번의 `write_to_nbd`가 앞 절반만 쓰고 실패한다.
    pub fn fail_nbd_writes(&self, n: usize) {
        *self.failing_nbd_writes.lock().unwrap() = n;
    }

    /// 볼륨 `id`를 `open_target`으로 연 수
    pub fn opened_targets(&self, id: Uuid) -> usize {
        self.opened_targets
            .lock()
            .unwrap()
            .get(&id)
            .copied()
            .unwrap_or(0)
    }

    /// [`Storage::export_vmdk`]가 쓰는 가짜 VMDK 내용(볼륨마다 다르고 512의 배수가 아니다)
    pub fn vmdk_bytes(id: Uuid) -> Vec<u8> {
        let mut out = format!("KDMV fake streamOptimized {id}\n").into_bytes();
        out.resize(1500, b'.');
        out
    }

    /// 멈춘 호출이 들어올 때까지 기다린다.
    pub async fn reached(&self) {
        tokio::time::timeout(WAIT, self.reached.notified())
            .await
            .expect("paused call");
    }

    pub fn resume(&self) {
        self.release.notify_one();
    }

    async fn record(&self, call: &'static str, id: Uuid) {
        self.calls.lock().unwrap().push((call, id));
        if self.paused.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.reached.notify_one();
            self.release.notified().await;
        }
    }
}

#[async_trait::async_trait]
impl Storage for FakeStorage {
    async fn create_share(&self, _: &StoragePool, id: Uuid) -> Result<(), DriverError> {
        if self
            .failing_shares
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(DriverError::InvalidSpec("no write".into()));
        }
        self.shares.lock().unwrap().insert(id);
        Ok(())
    }
    async fn delete_share(&self, _: &StoragePool, id: Uuid) -> Result<(), DriverError> {
        self.shares.lock().unwrap().remove(&id);
        Ok(())
    }
    async fn create_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        size_bytes: u64,
        _: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        if self.has_placed(pool, id) || !self.files.lock().unwrap().insert(id) {
            return Err(DriverError::VolumeExists(id));
        }
        let time = *self.create_time.lock().unwrap();
        tokio::time::sleep(time).await;
        let unit = (*self.create_unit.lock().unwrap()).max(1);
        if self.sizes.lock().unwrap().contains_key(&id) {
            self.moved.lock().unwrap().insert(id);
        }
        self.set_size(id, size_bytes.div_ceil(unit) * unit);
        let mut late = self.late_creates.lock().unwrap();
        if *late > 0 {
            *late -= 1;
            return Err(DriverError::Timeout("create"));
        }
        Ok(PathBuf::new())
    }
    /// 암호화 볼륨(계획 103-3): 받은 문구를 남기고 평문처럼 만든다.
    async fn create_encrypted_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        size_bytes: u64,
        format: ImageFormat,
        key: &orbivisor_types::disk_key::DiskSecret,
    ) -> Result<PathBuf, DriverError> {
        self.keys
            .lock()
            .unwrap()
            .insert(id, key.expose().to_string());
        self.create_volume(pool, id, size_bytes, format).await
    }
    /// 호출을 `import`로 적고 형식을 남긴다. 원본 파일은 읽지 않는다.
    async fn import_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: &Path,
        _: SourceFormat,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.record("import", id).await;
        self.import_formats.lock().unwrap().push((id, format));
        Ok(PathBuf::new())
    }
    /// 호출을 `import`로 적고 1 MiB 볼륨으로 둔다. 백업은 읽지 않는다.
    async fn import_nbd(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: &Path,
        _: &str,
        _: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.record("import", id).await;
        self.set_size(id, 1 << 20);
        Ok(PathBuf::new())
    }
    async fn check_import_source(&self, _: &Path, _: SourceFormat) -> Result<(), DriverError> {
        Ok(())
    }
    async fn delete_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        let mut left = self.unmounted_deletes.lock().unwrap();
        if *left > 0 {
            *left -= 1;
            return Err(DriverError::PoolNotMounted(
                "/nonexistent/opl-pools/p".into(),
            ));
        }
        let mut held = self.held_deletes.lock().unwrap();
        if *held > 0 {
            *held -= 1;
            return Err(DriverError::Lvm("the logical volume is in use".into()));
        }
        self.files.lock().unwrap().remove(&id);
        self.contents.lock().unwrap().remove(&id);
        // 옮긴 볼륨은 id가 같은 새 사본이 다른 풀에 있다.
        if !self.moved.lock().unwrap().remove(&id) {
            self.sizes.lock().unwrap().remove(&id);
        }
        self.deleted.lock().unwrap().push(id);
        (self.deleted_from.lock().unwrap()).push((id, pool.name.clone()));
        Ok(())
    }
    /// 지운 바이트 수는 `volume_info`의 크기(모르면 0)다.
    async fn wipe_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        wipe: &orbivisor_driver::Wipe,
    ) -> Result<u64, DriverError> {
        self.wipes
            .lock()
            .unwrap()
            .push((id, wipe.mode, wipe.encrypted));
        let mut left = self.failing_wipes.lock().unwrap();
        if *left > 0 {
            *left -= 1;
            return Err(DriverError::Io(std::io::Error::other(
                "injected wipe failure",
            )));
        }
        drop(left);
        let size = self.sizes.lock().unwrap().get(&id).copied().unwrap_or(0);
        (wipe.progress)(size, size);
        Ok(size)
    }
    async fn volume_info(
        &self,
        pool: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<VolumeInfo, DriverError> {
        let size = match self.has_placed(pool, id) {
            true => Some(1 << 20),
            false => self.sizes.lock().unwrap().get(&id).copied(),
        };
        let virtual_bytes = size.ok_or(DriverError::VolumeNotFound(id))?;
        let allocated_bytes = self
            .allocated
            .lock()
            .unwrap()
            .get(&id)
            .copied()
            .unwrap_or(0);
        Ok(VolumeInfo {
            virtual_bytes,
            allocated_bytes,
        })
    }
    async fn capacity(&self, _: &StoragePool) -> Result<Capacity, DriverError> {
        let used = self.used_percent.load(Ordering::SeqCst);
        Ok(Capacity {
            total_bytes: 1 << 40,
            available_bytes: (1 << 40) - ((1u64 << 40) * used).div_ceil(100),
        })
    }
    /// 공유 LVM 풀의 볼륨은 켠 장치 노드가 없어도 `/dev/{vg}/opl-{id}` 장치로 연다(Linux의 실제 위치는 `/dev`에 노드가
    /// 있어야 한다). 그 밖은 실제 위치다.
    fn disk_location(
        &self,
        pool: &StoragePool,
        mount_root: &Path,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<DiskLocation, DriverError> {
        if let PoolBackend::LvmShared { .. } = pool.spec.backend {
            let device = orbivisor_driver::pool_root(pool, mount_root).join(format!("opl-{id}"));
            return Ok(DiskLocation::Path(device, DiskKind::Block));
        }
        orbivisor_driver::disk_location(pool, mount_root, id, format)
    }
    /// 볼륨을 `activations`에 적는다.
    async fn activate_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.activations.lock().unwrap().push(id);
        Ok(())
    }
    /// 호출을 `deactivate`로 적는다(풀과 함께 `deactivations`에도).
    async fn deactivate_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.calls.lock().unwrap().push(("deactivate", id));
        let deactivation = (pool.name.clone(), id);
        self.deactivations.lock().unwrap().push(deactivation);
        let delay = self.slow_deactivates.lock().unwrap().get(&id).copied();
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        self.active.lock().unwrap().retain(|(_, v)| *v != id);
        Ok(())
    }
    /// 호출을 `share`로 적는다.
    async fn share_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.calls.lock().unwrap().push(("share", id));
        Ok(())
    }
    /// 호출을 `exclusive`로 적는다.
    async fn exclusive_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.calls.lock().unwrap().push(("exclusive", id));
        let mut held = self.held_exclusives.lock().unwrap();
        if *held > 0 {
            *held -= 1;
            return Err(DriverError::Timeout("another node to stop using the lv"));
        }
        Ok(())
    }
    async fn active_volumes(&self, pool: &StoragePool) -> Result<Vec<Uuid>, DriverError> {
        let active = self.active.lock().unwrap();
        Ok(active
            .iter()
            .filter(|(p, _)| *p == pool.name)
            .map(|(_, id)| *id)
            .collect())
    }
    fn supports_snapshots(&self, pool: &StoragePool, format: ImageFormat) -> bool {
        pool_kind_supports_snapshots(&pool.spec.backend, format)
    }
    async fn snapshot_create(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.record("create", id).await;
        if self.failing_creates.lock().unwrap().contains(&id) {
            return Err(DriverError::Lvm("injected".into()));
        }
        self.take_tag(id, tag);
        if self.timing_out_creates.lock().unwrap().contains(&id) {
            return Err(DriverError::Timeout("lvm command"));
        }
        Ok(())
    }
    /// 묶음을 기록하고 기본처럼 하나씩 찍는다(호출은 `create`로 기록된다).
    async fn snapshot_many(
        &self,
        pool: &StoragePool,
        ids: &[Uuid],
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.snapshot_groups.lock().unwrap().push(ids.to_vec());
        for &id in ids {
            self.snapshot_create(pool, id, format, tag).await?;
        }
        Ok(())
    }
    async fn snapshot_revert(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.record("revert", id).await;
        let then = self
            .snapshot_data
            .lock()
            .unwrap()
            .get(&(id, tag.into()))
            .cloned();
        if let Some(data) = then {
            self.seed(id, data);
        }
        Ok(())
    }
    /// 두 스냅샷의 내용을 4 KiB마다 견준다.
    async fn snapshot_diff(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        from: &str,
        to: &str,
    ) -> Result<Vec<(u64, u64)>, DriverError> {
        let all = self.snapshot_data.lock().unwrap();
        let of = |tag: &str| {
            all.get(&(id, tag.to_string()))
                .ok_or_else(|| DriverError::InvalidSpec(format!("snapshot {tag} not found")))
        };
        let (from, to) = (of(from)?, of(to)?);
        let mut from = from.clone();
        from.resize(to.len(), 0);
        Ok(to
            .chunks(4096)
            .zip(from.chunks(4096))
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, (a, _))| (i as u64 * 4096, a.len() as u64))
            .collect())
    }
    /// 볼륨(또는 스냅샷)의 내용(없으면 0)을 같은 프로세스 NBD 서버로 내보낸다(`qemu-nbd` 없이).
    async fn open_source(
        &self,
        _: &Path,
        src: &VolumeSource,
        socket: &Path,
    ) -> Result<orbivisor_driver::NbdSource, DriverError> {
        let id: Uuid = src
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| DriverError::InvalidSpec("not a fake volume".into()))?;
        let data = match &src.snapshot {
            Some(tag) => {
                let all = self.snapshot_data.lock().unwrap();
                all.get(&(id, tag.clone())).cloned()
            }
            None => self.contents(id),
        };
        let mut data = data.unwrap_or_default();
        data.resize(src.size_bytes as usize, 0);
        let mut server = orbivisor_store::nbd::NbdServer::new();
        server.add(
            "",
            Arc::new(orbivisor_store::nbd::export::MemoryExport::new(
                data,
                Default::default(),
            )),
        );
        let _ = std::fs::remove_file(socket);
        let listener = tokio::net::UnixListener::bind(socket)?;
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(Arc::new(server).serve(listener, async {
            let _ = stopped.await;
        }));
        Ok(orbivisor_driver::NbdSource::in_process(
            socket.to_path_buf(),
            src.size_bytes,
            stop,
        ))
    }
    async fn drop_backup_bitmaps(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.record("drop_bitmaps", id).await;
        Ok(())
    }
    async fn snapshot_delete(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.record("delete", id).await;
        if let Some(left) = self.busy_deletes.lock().unwrap().get_mut(&id)
            && *left > 0
        {
            *left -= 1;
            return Err(DriverError::Timeout("an earlier command still running"));
        }
        if let Some(tags) = self.tags.lock().unwrap().get_mut(&id) {
            tags.retain(|t| t != tag);
        }
        self.snapshot_data.lock().unwrap().remove(&(id, tag.into()));
        Ok(())
    }
    async fn snapshot_tags(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<Vec<String>, DriverError> {
        Ok(self.tags(id))
    }
    async fn snapshot_tags_older_than(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        age: Duration,
    ) -> Result<Vec<String>, DriverError> {
        let fresh = self.fresh_tags.lock().unwrap().clone();
        let ages = self.tag_ages.lock().unwrap().clone();
        Ok(self
            .tags(id)
            .into_iter()
            .filter(|t| !fresh.contains(t) && ages.get(t).is_none_or(|a| *a > age))
            .collect())
    }
    async fn reserve_snapshot(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        bytes: u64,
    ) -> Result<bool, DriverError> {
        self.record("reserve", id).await;
        let mut reserved = self.reserved.lock().unwrap();
        let lv = reserved.entry(id).or_default();
        let grew = bytes > *lv;
        *lv = (*lv).max(bytes);
        Ok(grew)
    }
    async fn reclaim_snapshot(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        bytes: u64,
        wipe: &orbivisor_driver::Wipe,
    ) -> Result<Option<orbivisor_driver::Reclaimed>, DriverError> {
        self.reclaims.lock().unwrap().push((id, bytes, wipe.mode));
        if self
            .failing_reclaims
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(DriverError::Lvm("injected reclaim failure".into()));
        }
        let mut reserved = self.reserved.lock().unwrap();
        let Some(lv) = reserved.get_mut(&id).filter(|lv| **lv > bytes) else {
            return Ok(None);
        };
        let before_bytes = std::mem::replace(lv, bytes);
        Ok(Some(orbivisor_driver::Reclaimed {
            before_bytes,
            after_bytes: bytes,
        }))
    }
    async fn resize_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        size_bytes: u64,
    ) -> Result<(), DriverError> {
        self.record("resize", id).await;
        let unit = (*self.resize_unit.lock().unwrap()).max(1);
        self.set_size(id, size_bytes.div_ceil(unit) * unit);
        Ok(())
    }
    async fn volume_source(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Result<VolumeSource, DriverError> {
        if !self.sources.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(DriverError::InvalidSpec("not supported".into()));
        }
        let then = tag.and_then(|tag| {
            let all = self.snapshot_data.lock().unwrap();
            all.get(&(id, tag.to_string())).map(|d| d.len() as u64)
        });
        let size = then.or_else(|| self.sizes.lock().unwrap().get(&id).copied());
        Ok(VolumeSource {
            key: None,
            path: format!("/fake/{id}").into(),
            format,
            snapshot: tag.map(str::to_string),
            size_bytes: size.ok_or(DriverError::VolumeNotFound(id))?,
            rbd: None,
        })
    }
    /// 볼륨의 메모리 내용(크기가 늘었으면 0으로 늘림)을 같은 프로세스 NBD 서버로 `socket`에 쓰기로 내보낸다(`qemu-nbd`
    /// 없이 — 계획 72). 내용은 [`FakeStorage::contents`]로 읽는다.
    async fn open_target(
        &self,
        _: &Path,
        src: &VolumeSource,
        socket: &Path,
    ) -> Result<orbivisor_driver::NbdTarget, DriverError> {
        let id: Uuid = src
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| DriverError::InvalidSpec("not a fake volume".into()))?;
        let data = self.contents.lock().unwrap().entry(id).or_default().clone();
        {
            let mut d = data.lock().unwrap();
            if (d.len() as u64) < src.size_bytes {
                d.resize(src.size_bytes as usize, 0);
            }
        }
        *self.opened_targets.lock().unwrap().entry(id).or_default() += 1;
        let mut server = orbivisor_store::nbd::NbdServer::new();
        server.add(
            "",
            Arc::new(orbivisor_store::nbd::export::MemoryTarget::new(data)),
        );
        let _ = std::fs::remove_file(socket);
        let listener = tokio::net::UnixListener::bind(socket)?;
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(Arc::new(server).serve(listener, async {
            let _ = stopped.await;
        }));
        Ok(orbivisor_driver::NbdTarget::in_process(
            socket.to_path_buf(),
            "",
            src.size_bytes,
            Box::new(stop),
        ))
    }
    /// 원본 볼륨의 메모리 내용(없으면 0)을 같은 프로세스 NBD 클라이언트로 `socket`에 쓴다(`qemu-img convert` 없이 —
    /// 계획 90-8). `target_is_zero`면 0인 1 MiB 조각은 건너뛴다. 끝에 `FLUSH`.
    async fn write_to_nbd(
        &self,
        _: &Path,
        src: &VolumeSource,
        socket: &Path,
        export: &str,
        target_is_zero: bool,
    ) -> Result<(), DriverError> {
        let id: Uuid = src
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| DriverError::InvalidSpec("not a fake volume".into()))?;
        self.nbd_writes.lock().unwrap().push(id);
        let mut data = self
            .contents
            .lock()
            .unwrap()
            .get(&id)
            .map(|d| d.lock().unwrap().clone())
            .unwrap_or_default();
        data.resize(src.size_bytes as usize, 0);
        let failing = {
            let mut left = self.failing_nbd_writes.lock().unwrap();
            let f = *left > 0;
            *left = left.saturating_sub(1);
            f
        };
        let fail = |e: orbivisor_store::nbd::NbdError| DriverError::ToolFailed {
            tool: "qemu-img",
            stderr: e.to_string(),
        };
        let mut c = orbivisor_store::nbd::NbdClient::connect(socket, export, &[])
            .await
            .map_err(fail)?;
        let end = if failing { data.len() / 2 } else { data.len() };
        for (i, chunk) in data[..end].chunks(1 << 20).enumerate() {
            if target_is_zero && chunk.iter().all(|b| *b == 0) {
                continue;
            }
            c.write((i << 20) as u64, chunk).await.map_err(fail)?;
        }
        if failing {
            return Err(DriverError::ToolFailed {
                tool: "qemu-img",
                stderr: "Connection reset by peer".into(),
            });
        }
        c.flush().await.map_err(fail)?;
        c.disconnect().await.map_err(fail)?;
        Ok(())
    }
    /// `dest`에 [`FakeStorage::vmdk_bytes`]를 쓴다(`export_vmdk`로 적는다). 실패를 주입했으면 반쯤 쓰고 실패한다.
    async fn export_vmdk(&self, src: &VolumeSource, dest: &Path, _: u8) -> Result<(), DriverError> {
        let id: Uuid = src
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.parse().ok())
            .unwrap_or_default();
        self.record("export_vmdk", id).await;
        {
            let mut failing = self.failing_exports.lock().unwrap();
            if *failing > 0 {
                *failing -= 1;
                std::fs::write(dest, b"partial")?;
                return Err(DriverError::ToolFailed {
                    tool: "qemu-img",
                    stderr: "No space left on device".into(),
                });
            }
        }
        std::fs::write(dest, Self::vmdk_bytes(id))?;
        Ok(())
    }
    async fn release_source(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: Option<&str>,
    ) -> Result<(), DriverError> {
        Ok(())
    }
    /// 겹층 파일을 빈 파일로 만들고 `create`로 적는다.
    async fn create_overlay(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        overlay: &Path,
    ) -> Result<(), DriverError> {
        std::fs::write(overlay, b"")?;
        self.overlays.lock().unwrap().push(("create", id));
        Ok(())
    }
    /// 겹층이 있으면 `commit`으로 적고 지운다(실패를 주입했으면 남긴다).
    async fn commit_overlay(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
        overlay: &Path,
    ) -> Result<(), DriverError> {
        if !overlay.exists() {
            return Ok(());
        }
        self.overlays.lock().unwrap().push(("commit", id));
        let gate = self.commit_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        let mut failing = self.failing_commits.lock().unwrap();
        if *failing > 0 {
            *failing -= 1;
            return Err(DriverError::Timeout("qemu-img commit"));
        }
        drop(failing);
        std::fs::remove_file(overlay)?;
        Ok(())
    }
    async fn copy_volume(
        &self,
        _: &StoragePool,
        src_id: Uuid,
        _: ImageFormat,
        tag: Option<&str>,
        force_share: bool,
        _: &StoragePool,
        dst_id: Uuid,
        dst_format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.record("copy", dst_id).await;
        self.copy_formats.lock().unwrap().push((dst_id, dst_format));
        self.copy_sources.lock().unwrap().push((
            dst_id,
            src_id,
            tag.map(str::to_string),
            force_share,
        ));
        let size = self.sizes.lock().unwrap().get(&src_id).copied();
        let size = size.ok_or(DriverError::VolumeNotFound(src_id))?;
        let unit = (*self.copy_unit.lock().unwrap()).max(1);
        self.set_size(dst_id, size.div_ceil(unit) * unit);
        if src_id == dst_id {
            self.moved.lock().unwrap().insert(src_id);
        }
        Ok(())
    }
    /// 호출을 `link`(복제 볼륨)로 적고 기반의 크기로 복제 파일을 둔다. 형식은 파일 풀이면 qcow2, 아니면 raw다.
    async fn link_clone(
        &self,
        pool: &StoragePool,
        base_id: Uuid,
        _: ImageFormat,
        clone_id: Uuid,
    ) -> Result<(PathBuf, ImageFormat), DriverError> {
        self.record("link", clone_id).await;
        let size = self.sizes.lock().unwrap().get(&base_id).copied();
        let size = size.ok_or(DriverError::VolumeNotFound(base_id))?;
        if !self.files.lock().unwrap().insert(clone_id) {
            return Err(DriverError::VolumeExists(clone_id));
        }
        self.set_size(clone_id, size);
        let format = match pool.spec.backend {
            PoolBackend::Dir { .. } | PoolBackend::Nfs { .. } => ImageFormat::Qcow2,
            _ => ImageFormat::Raw,
        };
        Ok((PathBuf::new(), format))
    }
    /// 호출을 `release_base`로 적는다.
    async fn release_base(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.record("release_base", id).await;
        Ok(())
    }
    /// 호출을 `flatten`으로 적는다.
    async fn flatten_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        self.record("flatten", id).await;
        Ok(())
    }
}

/// 받는 쪽 API가 부를 이 노드의 마이그레이션 받기(`IncomingMigrations`, 계획 90-7)를 건다: 받는 소켓 뿌리는 `fleet_in`,
/// 디스크 기록은 `{dir}/migration-disks`(Task 실행기와 같다), 저장소는 `storage`.
#[allow(dead_code)]
pub fn install_fleet_receiver(state: &mut AppState, storage: Arc<FakeStorage>, fleet_in: PathBuf) {
    let dir = state.upload_dir.parent().unwrap().to_path_buf();
    let receiver = orbivisor_api::IncomingMigrations::new(
        state.cluster.clone(),
        state.hv.clone(),
        orbivisor_api::IncomingConfig {
            node: state.node,
            mount_root: MOUNT_ROOT.into(),
            storage: storage as Arc<dyn Storage>,
            listen_host: "127.0.0.1".into(),
            ports: 61100..=61199,
            migration_disks: dir.join("migration-disks"),
            keys: None,
        },
    )
    .with_fleet_in(fleet_in);
    state.fleet_receiver = Some(Arc::new(receiver));
}

/// 클러스터 사이 옮기기의 대상 클러스터(계획 90-7): 받는 쪽 API가 이 노드의 마이그레이션 받기(통로 받는 소켓
/// `{dir}/run/fleet-in`)를 바로 부르고, Task 실행기·받기·reconciler가 같은 `storage`를 쓴다(옮겨 온 VM을 이어 돌리는
/// reconciler도 실제 저장소를 건드리지 않는다).
#[allow(dead_code)]
pub async fn fleet_target(storage: Arc<FakeStorage>) -> Env {
    let (receiver_storage, rc_storage) = (storage.clone(), storage.clone());
    let mut env = Box::pin(Env::start_full(
        move |rc| rc.storage = rc_storage as Arc<dyn Storage>,
        |_| async {},
        move |state| {
            let run = state.upload_dir.with_file_name("run");
            install_fleet_receiver(state, receiver_storage, run.join("fleet-in"));
        },
    ))
    .await;
    env.start_runner_with(storage).await;
    env
}

/// 세워진 SDN(중앙 하나)과 이 노드의 chassis를 저장소에 바로 둔다.
pub async fn sdn(env: &Env) {
    let mut sdn = Resource::new(
        orbivisor_types::sdn::SDN_NAME,
        orbivisor_types::sdn::SdnSpec {
            lockdown: false,
            auto: None,
        },
    );
    sdn.status = orbivisor_types::sdn::SdnStatus {
        phase: orbivisor_types::sdn::SdnPhase::Ready,
        centrals: vec![orbivisor_types::sdn::SdnCentral {
            node: env.node,
            address: "127.0.0.1".parse().unwrap(),
        }],
        init_node: Some(env.node),
        ..orbivisor_types::sdn::SdnStatus::default()
    };
    env.cluster.create(&sdn).await.unwrap();
    let mut status = env
        .cluster
        .get::<orbivisor_types::node::NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.sdn = Some(serde_json::from_value(json!({ "chassis": "ready", "peers": [] })).unwrap());
    env.cluster
        .update_status::<orbivisor_types::node::NodeSpec>(env.node, &status)
        .await
        .unwrap();
}
