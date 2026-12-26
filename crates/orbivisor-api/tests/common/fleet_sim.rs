//! fleet 흉내 서버(계획 90-2 — 설계 §14.3): 가짜 회원 클러스터 하나가 자기 CA로 HTTPS를 열고 허브가 읽는 끝점만 답한다 —
//! `/cluster/ca`·`/auth/whoami`·`/cluster/features`·`/fleet/summary`·`/fleet/inventory`(ETag·304·gzip), `fleet-view`를 모르는
//! 옛 원격이면 `/cluster`·`/nodes`·`/vms`. 노드 수·VM 수는 인자, [`SimState::bump`]으로 인벤토리를 바꾸고, `up`을 끄면 503,
//! `deny`를 켜면 403(토큰 거절)으로 답한다. 받은 요약·인벤토리(200·304) 수를 센다. 허브 시험과 규모 시험이 쓴다.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::serve::ListenerExt;
use orbivisor_types::fleet::{
    FLEET_PROTOCOL, FleetAlertCounts, FleetCapacity, FleetClusterInfo, FleetHa, FleetHaState,
    FleetInventory, FleetNodeAlerts, FleetNodeRole, FleetNodeTile, FleetSummary, FleetVmCounts,
    InventoryKind, InventoryRow,
};
use orbivisor_types::remote::{Remote, RemoteSpec};
use orbivisor_types::resource::Resource;
use serde_json::json;
use uuid::Uuid;

/// 흉내 클러스터의 모양
#[derive(Clone)]
pub struct SimOptions {
    pub name: String,
    pub nodes: usize,
    pub vms: usize,
    /// 거짓이면 `fleet-view`를 모르는 옛 원격
    pub fleet_view: bool,
    /// 인벤토리 끝에 더할 줄(옮기는 중인 VM 따위)
    pub extra: Vec<InventoryRow>,
}

impl SimOptions {
    pub fn new(name: &str, nodes: usize, vms: usize) -> Self {
        Self {
            name: name.into(),
            nodes,
            vms,
            fleet_view: true,
            extra: vec![],
        }
    }
}

/// 만든 답(판마다 한 번)
struct Built {
    version: u64,
    summary: FleetSummary,
    etag: String,
    /// 인벤토리 JSON과 그 gzip
    json: Vec<u8>,
    gzip: Vec<u8>,
    rows: Vec<InventoryRow>,
}

pub struct SimState {
    pub opts: SimOptions,
    pub ca_pem: String,
    /// 거짓이면 모든 요청에 503
    pub up: AtomicBool,
    /// 참이면 `/cluster/ca` 밖의 요청에 403
    pub deny: AtomicBool,
    version: AtomicU64,
    built: Mutex<Option<Arc<Built>>>,
    /// 받은 `GET /fleet/summary` 수
    pub summaries: AtomicUsize,
    /// 본문으로 답한 `GET /fleet/inventory` 수
    pub inventories: AtomicUsize,
    /// 304로 답한 `GET /fleet/inventory` 수
    pub not_modified: AtomicUsize,
    /// gzip으로 답한 수
    pub gzipped: AtomicUsize,
    /// 받은 `/vms` 수(옛 원격 길)
    pub legacy_reads: AtomicUsize,
}

impl SimState {
    /// 인벤토리를 바꾼다(다음 요약의 `inventory_etag`가 바뀜).
    pub fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    fn built(&self) -> Arc<Built> {
        let version = self.version.load(Ordering::SeqCst);
        let mut slot = self.built.lock().unwrap();
        if let Some(b) = slot.as_ref().filter(|b| b.version == version) {
            return b.clone();
        }
        let b = Arc::new(build(&self.opts, version));
        *slot = Some(b.clone());
        b
    }
}

fn node_id(i: usize) -> Uuid {
    Uuid::from_u128(0x5100_0000_0000 + i as u128)
}

/// 이름에서 고른 수(흉내마다 다른 id)
fn seed(name: &str) -> u128 {
    name.bytes().fold(7u128, |h, b| {
        h.wrapping_mul(131).wrapping_add(u128::from(b))
    }) & u128::from(u64::MAX)
}

fn build(o: &SimOptions, version: u64) -> Built {
    let nodes: Vec<FleetNodeTile> = (0..o.nodes)
        .map(|i| FleetNodeTile {
            id: node_id(i),
            name: format!("{}-n{i:02}", o.name),
            online: true,
            maintenance: false,
            role: FleetNodeRole::Voter,
            cpu_pct: Some(10),
            mem_used_mib: Some(1024),
            mem_total_mib: 65536,
            vms_running: (o.vms / o.nodes.max(1)) as u32,
            alerts: FleetNodeAlerts::default(),
        })
        .collect();
    let mut rows: Vec<InventoryRow> = nodes
        .iter()
        .map(|n| InventoryRow {
            k: InventoryKind::Node,
            id: n.id,
            name: n.name.clone(),
            folder_path: None,
            labels: Default::default(),
            state: "online".into(),
            node: None,
            ips: vec![],
            macs: vec![],
            vcpus: Some(64),
            mem_mib: Some(65536),
            pool_kind: None,
            network_kind: None,
            template: false,
            gpu: None,
            moving: None,
        })
        .collect();
    rows.extend((0..o.vms).map(|i| {
        InventoryRow {
            k: InventoryKind::Vm,
            id: Uuid::from_u128((seed(&o.name) << 64) ^ (u128::from(version) << 32) ^ i as u128),
            name: format!("{}-vm-{i:05}", o.name),
            folder_path: Some("/prod".into()),
            labels: [(
                "tier".to_string(),
                if i.is_multiple_of(2) { "web" } else { "db" }.to_string(),
            )]
            .into(),
            // 판이 바뀌면 상태가 바뀐다(인벤토리 판이 바뀜).
            state: if version.is_multiple_of(2) {
                "running"
            } else {
                "stopped"
            }
            .into(),
            node: Some(format!("{}-n{:02}", o.name, i % o.nodes.max(1))),
            ips: vec![format!("10.9.{}.{}", i / 250, i % 250 + 1)],
            macs: vec![format!("52:54:00:00:{:02x}:{:02x}", i / 256, i % 256)],
            vcpus: Some(2),
            mem_mib: Some(2048),
            pool_kind: None,
            network_kind: None,
            template: false,
            gpu: None,
            moving: None,
        }
    }));
    rows.extend(o.extra.iter().cloned());
    let etag = format!("sim-{}-{version}", o.name);
    let inv = FleetInventory {
        etag: etag.clone(),
        rows: rows.clone(),
        truncated: false,
    };
    let json = serde_json::to_vec(&inv).unwrap();
    let gzip = {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(&json).unwrap();
        e.finish().unwrap()
    };
    let summary = FleetSummary {
        cluster: FleetClusterInfo {
            name: o.name.clone(),
            id: Uuid::from_u128(seed(&o.name)),
            version: "0.90.0".into(),
            min_version: Some("0.90.0".into()),
            features: vec!["fleet-view".into()],
            fleet_protocol: FLEET_PROTOCOL,
        },
        revision: version,
        inventory_etag: etag.clone(),
        nodes,
        vms: FleetVmCounts {
            total: o.vms as u64,
            running: if version.is_multiple_of(2) {
                o.vms as u64
            } else {
                0
            },
            migrating: 0,
            incoming: 0,
        },
        alerts: FleetAlertCounts::default(),
        capacity: FleetCapacity {
            vcpus_total: 64 * o.nodes as u64,
            mem_total_mib: 65536 * o.nodes as u64,
            ..FleetCapacity::default()
        },
        ha: FleetHa {
            state: FleetHaState::Off,
            protected_vms: 0,
        },
        upgrading: false,
        generated_at: 1,
    };
    Built {
        version,
        summary,
        etag,
        json,
        gzip,
        rows,
    }
}

type S = State<Arc<SimState>>;

fn gate(s: &SimState) -> Option<Response> {
    if !s.up.load(Ordering::SeqCst) {
        return Some((StatusCode::SERVICE_UNAVAILABLE, "down").into_response());
    }
    if s.deny.load(Ordering::SeqCst) {
        return Some(
            (
                StatusCode::FORBIDDEN,
                axum::Json(json!({ "code": "forbidden", "message": "denied" })),
            )
                .into_response(),
        );
    }
    None
}

async fn ca_cert(State(s): S) -> Response {
    s.ca_pem.clone().into_response()
}

async fn whoami(State(s): S) -> Response {
    gate(&s).unwrap_or_else(|| axum::Json(json!({ "name": "sim" })).into_response())
}

async fn features(State(s): S) -> Response {
    if let Some(r) = gate(&s) {
        return r;
    }
    let features: Vec<&str> = if s.opts.fleet_view {
        vec!["fleet-view"]
    } else {
        vec![]
    };
    axum::Json(json!({ "name": s.opts.name, "version": "0.90.0", "features": features }))
        .into_response()
}

async fn summary(State(s): S) -> Response {
    if let Some(r) = gate(&s) {
        return r;
    }
    if !s.opts.fleet_view {
        return StatusCode::NOT_FOUND.into_response();
    }
    s.summaries.fetch_add(1, Ordering::SeqCst);
    axum::Json(s.built().summary.clone()).into_response()
}

async fn inventory(State(s): S, headers: HeaderMap) -> Response {
    if let Some(r) = gate(&s) {
        return r;
    }
    let b = s.built();
    let tag = format!("\"{}\"", b.etag);
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == tag)
    {
        s.not_modified.fetch_add(1, Ordering::SeqCst);
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, tag)]).into_response();
    }
    s.inventories.fetch_add(1, Ordering::SeqCst);
    let gzip = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("gzip"));
    if gzip {
        s.gzipped.fetch_add(1, Ordering::SeqCst);
        return (
            [
                (header::ETAG, tag),
                (header::CONTENT_ENCODING, "gzip".into()),
                (header::CONTENT_TYPE, "application/json".into()),
            ],
            b.gzip.clone(),
        )
            .into_response();
    }
    (
        [
            (header::ETAG, tag),
            (header::CONTENT_TYPE, "application/json".into()),
        ],
        b.json.clone(),
    )
        .into_response()
}

async fn legacy_cluster(State(s): S) -> Response {
    gate(&s).unwrap_or_else(|| axum::Json(json!({ "name": s.opts.name })).into_response())
}

async fn legacy_nodes(State(s): S) -> Response {
    if let Some(r) = gate(&s) {
        return r;
    }
    let items: Vec<_> = (0..s.opts.nodes)
        .map(|i| {
            json!({ "id": node_id(i), "name": format!("{}-n{i:02}", s.opts.name),
                    "spec": { "witness": false },
                    "status": { "online": true, "cpus": 8, "memory_mib": 16384, "version": "0.80.0" } })
        })
        .collect();
    axum::Json(json!({ "revision": 1, "items": items })).into_response()
}

async fn legacy_vms(State(s): S) -> Response {
    if let Some(r) = gate(&s) {
        return r;
    }
    s.legacy_reads.fetch_add(1, Ordering::SeqCst);
    let items: Vec<_> = s
        .built()
        .rows
        .iter()
        .filter(|r| r.k == InventoryKind::Vm)
        .map(|r| {
            json!({ "id": r.id, "name": r.name,
                    "spec": { "cpu": { "sockets": 1, "cores": 2 }, "memory_mib": 2048, "node": node_id(0),
                              "nics": [{ "mac": r.macs.first() }] },
                    "status": { "phase": r.state } })
        })
        .collect();
    axum::Json(json!({ "revision": 1, "items": items })).into_response()
}

/// 떠 있는 흉내 서버. 버리면 멈춘다.
pub struct FleetSim {
    pub url: String,
    pub state: Arc<SimState>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FleetSim {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FleetSim {
    pub async fn start(opts: SimOptions) -> Self {
        let ca = orbivisor_peer::pki::ClusterCa::generate(&opts.name).unwrap();
        let (key_pem, csr) = orbivisor_peer::pki::node_key_and_csr().unwrap();
        let tls = orbivisor_peer::pki::NodeTls {
            cert_pem: ca.sign_node(&csr, Uuid::now_v7(), &["sim".into()]).unwrap(),
            ca_pem: ca.cert_pem.clone(),
            key_pem,
        };
        let state = Arc::new(SimState {
            opts,
            ca_pem: ca.cert_pem,
            up: AtomicBool::new(true),
            deny: AtomicBool::new(false),
            version: AtomicU64::new(0),
            built: Mutex::new(None),
            summaries: AtomicUsize::new(0),
            inventories: AtomicUsize::new(0),
            not_modified: AtomicUsize::new(0),
            gzipped: AtomicUsize::new(0),
            legacy_reads: AtomicUsize::new(0),
        });
        let app = axum::Router::new()
            .route("/api/v1/cluster/ca", get(ca_cert))
            .route("/api/v1/auth/whoami", get(whoami))
            .route("/api/v1/cluster/features", get(features))
            .route("/api/v1/fleet/summary", get(summary))
            .route("/api/v1/fleet/inventory", get(inventory))
            .route("/api/v1/cluster", get(legacy_cluster))
            .route("/api/v1/nodes", get(legacy_nodes))
            .route("/api/v1/vms", get(legacy_vms))
            .with_state(state.clone());
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", tcp.local_addr().unwrap());
        let config = orbivisor_peer::tls::api_server_config(&tls).unwrap();
        let listener = orbivisor_peer::tls::TlsListener::new(tcp, config)
            .unwrap()
            .tap_io(|_| {});
        let task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        Self { url, state, task }
    }

    pub fn fingerprint(&self) -> String {
        orbivisor_peer::pki::fingerprint(&self.state.ca_pem).unwrap()
    }

    /// 허브 클러스터에 이 흉내를 원격 `name`으로 바로 적는다(등록 확인 없이 — CA를 함께 둔다).
    pub async fn register(&self, cluster: &orbivisor_cluster::Cluster, name: &str) -> Remote {
        let mut remote: Remote = Resource::new(
            name,
            RemoteSpec {
                url: self.url.clone(),
                ca_fingerprint: self.fingerprint(),
                token: "opl_0192f0c15d2e70008000000000000000_simtoken".into(),
                ca_pem: self.state.ca_pem.clone(),
                cluster_identity: None,
                next_ca_fingerprint: None,
            },
        );
        remote.revision = cluster.create(&remote).await.unwrap();
        remote
    }
}
