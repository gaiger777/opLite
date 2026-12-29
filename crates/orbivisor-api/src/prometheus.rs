//! Prometheus 끝점 `GET /api/v1/metrics`(계획 60 §10). 텍스트 형식 0.0.4로 **이 노드의 것만** 내보낸다: 이 노드와
//! 이 노드에서 잰 VM의 마지막 5초 점(gauge), 이 노드에서 준비된 풀, 클러스터 값(노드마다 같다). 위트니스는 지표가
//! 없어 클러스터 값만 내보낸다.
//!
//! 인증은 지금의 API 토큰이나 세션이고 Node와 Vm 읽기 권한이 있어야 한다(viewer 토큰이면 된다). 설정
//! `prometheus.enabled`가 꺼져 있으면 404 `not_found`다. 답은 5초 캐시한다(긁는 쪽이 여럿이어도 Raft 목록을 한 번만
//! 읽는다). 레이블은 `node`·`vm_id`·`pool`·`state`·`phase`(GPU는 `gpu`·`model`·`profile`·`kind`·`xid`도 — 계획 94-6, FC 포트는 `wwpn`도)뿐이고
//! VM 이름은 `orbivisor_vm_info`에만 붙인다(이름을 바꿔도 시리즈가 끊기지 않게). 값을 모르면 그 줄을 뺀다. GPU가 없는
//! 노드의 답은 GPU 전과 같다.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::types::NodeId;
use orbivisor_types::clock::{Clock, SystemClock};
use orbivisor_types::dpm::{NodePowerSpec, PowerPhase};
use orbivisor_types::gpu::GpuPoolSpec;
use orbivisor_types::metrics::{
    GpuSample, MetricsQuery, MetricsScope, NodeSample, VmGpuSample, VmSample,
};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::vm::{VmPhase, VmSpec};
use uuid::Uuid;

use crate::auth::{Action, Principal};
use crate::error::ApiError;
use crate::state::AppState;

/// 같은 답을 다시 만들지 않는 시간(측정 간격과 같다)
pub(crate) const PROMETHEUS_CACHE_TTL: Duration = Duration::from_secs(5);
/// 텍스트 형식 0.0.4
pub(crate) const CONTENT_TYPE_TEXT: &str = "text/plain; version=0.0.4; charset=utf-8";
/// 마지막 점이 이보다 오래됐으면 지금 재지 않는 것으로 보고 내보내지 않는다(측정 간격 5초의 세 배).
const FRESH_MS: i64 = 15_000;
const MIB: f64 = 1_048_576.0;

/// 지금 캐시 칸과 그 칸을 연 때. 칸(`OnceCell`)은 TTL마다 새로 열고, 같은 칸을 기다리는 긁기는 한 번 만든 답을 함께
/// 쓴다(리뷰 2 #10: 만료 뒤 몰린 긁기가 저마다 Raft 목록을 읽지 않게). 만들다 실패하거나 끊기면 다음 요청이 채운다.
#[derive(Default)]
pub(crate) struct PrometheusCache(std::sync::Mutex<Option<(Instant, PrometheusSlot)>>);

type PrometheusSlot = Arc<tokio::sync::OnceCell<Arc<str>>>;

impl PrometheusCache {
    /// TTL 안의 답이나 `render`로 만든 답. 바깥 잠금은 칸을 찾을 때만 잡는다.
    pub(crate) async fn get_or_render<F, Fut, E>(
        &self,
        now: Instant,
        render: F,
    ) -> Result<Arc<str>, E>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Arc<str>, E>>,
    {
        let slot = {
            let mut cache = self.0.lock().unwrap();
            match cache.as_ref() {
                Some((at, slot)) if now.duration_since(*at) < PROMETHEUS_CACHE_TTL => slot.clone(),
                _ => {
                    let slot = PrometheusSlot::default();
                    *cache = Some((now, slot.clone()));
                    slot
                }
            }
        };
        slot.get_or_try_init(render).await.cloned()
    }
}

/// 이 노드의 Prometheus 지표(텍스트 형식 0.0.4, gauge). 이 노드와 이 노드에서 잰 VM의 마지막 5초 점, 이 노드에서
/// 준비된 풀, 클러스터 값(노드 수·VM 수·리더)이다. 노드마다 따로 긁는다. 루트 `cluster.read`와 루트 아래 모든 VM의
/// 읽기(전역 역할이나 propagate 루트 grant)가 필요하고(viewer 토큰이면 된다), 설정 `prometheus.enabled`가 꺼져 있으면 404 `not_found`다. 5초 캐시한다.
#[utoipa::path(get, path = "/metrics", tag = "metrics",
    responses((status = 200, description = "Prometheus text format 0.0.4", body = String,
        content_type = "text/plain; version=0.0.4"),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_prometheus(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Response, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    // 모든 VM의 값이 들어 있다: 루트에서 아래 모두를 읽는 주체(전역 viewer 이상, 그런 토큰)만이다. propagate가 아닌
    // 루트 grant의 `cluster.read`만으로는 못 읽는다(리뷰 1).
    if state.authorizer.builtin()
        && !state.authz.allows(
            &principal,
            orbivisor_types::authz::Privilege::SystemRead,
            orbivisor_types::authz_eval::AuthzTarget::Object {
                kind: orbivisor_types::resource::Kind::Vm,
                id: uuid::Uuid::nil(),
                folder: None,
            },
        )
    {
        return Err(ApiError::forbidden());
    }
    if !crate::settings::current(&state.cluster)?
        .spec
        .prometheus_enabled()
    {
        return Err(ApiError::not_found(
            "the Prometheus endpoint is turned off; turn it on in the settings (prometheus.enabled)",
        ));
    }
    let text = state
        .prometheus_cache
        .get_or_render(Instant::now(), || async {
            let mut snap = snapshot(&state)?;
            // 게스트 안 지표(계획 96 §6): 이 노드가 모아 둔 게스트 정보(새로 묻지 않음)에서
            if let Some(guest) = &state.guest {
                for (id, _, _) in &snap.vms {
                    if let Some(m) = guest.info(*id, false).await.info.and_then(|i| i.metrics) {
                        snap.guest_metrics.push((*id, m));
                    }
                }
            }
            // FC 포트의 누적 오류(계획 189)는 긁을 때 읽는다: 늘 바뀌는 값이라 노드 상태에 적지 않는다.
            snap.fc = orbivisor_driver::san::SanHost::default()
                .fc_counters()
                .await;
            // 클러스터 전력(계획 93-2)은 노드마다 묻는 값이라 리더만 낸다.
            if snap.is_leader {
                snap.cluster_power_w = crate::energy::cluster_power_now(&state).await;
                snap.standby = standby_nodes(&state)?;
                let board = state.pdu.board.lock().unwrap_or_else(|e| e.into_inner());
                snap.pdus = board
                    .up
                    .iter()
                    .map(|(id, (name, up))| {
                        let outlets = board.readings.get(id).map_or(0, |(_, r, _)| {
                            u32::try_from(r.outlets.len()).unwrap_or(u32::MAX)
                        });
                        (name.clone(), *up, outlets)
                    })
                    .collect();
                snap.pdus.sort_by(|a, b| a.0.cmp(&b.0));
                snap.pdu_energy = board
                    .energy_kwh
                    .iter()
                    .map(|(n, k)| (n.clone(), *k))
                    .collect();
            }
            Ok::<_, ApiError>(render(&snap).into())
        })
        .await?;
    Ok(([(CONTENT_TYPE, CONTENT_TYPE_TEXT)], text.to_string()).into_response())
}

/// 전원 관리 설정이 있는 노드와 대기 여부(이름 순)
fn standby_nodes(state: &AppState) -> Result<Vec<(String, bool)>, ApiError> {
    let (_, powers) = state.cluster.list::<NodePowerSpec>()?;
    let mut out: Vec<(String, bool)> = powers
        .into_iter()
        .map(|p| {
            let standby = matches!(p.status.phase, PowerPhase::Standby | PowerPhase::WakeFailed);
            (p.name, standby)
        })
        .collect();
    out.sort();
    Ok(out)
}

/// 한 번 긁을 때 내보내는 값
#[derive(Debug, Default)]
pub(crate) struct Snapshot {
    /// 이 노드 이름
    pub node: String,
    /// 이 노드의 마지막 점(위트니스·지표가 없는 노드는 None)
    pub sample: Option<NodeSample>,
    /// 이 노드의 VM(id 순): id, 이름, 마지막 점(지금 재지 않으면 None)
    pub vms: Vec<(Uuid, String, Option<VmSample>)>,
    /// 이 노드에서 준비된 풀(이름 순): 이름, 쓴 바이트, 전체 바이트
    pub pools: Vec<(String, u64, u64)>,
    /// 클러스터의 노드 수: 켜짐, 꺼짐, 유지 보수(유지 보수가 먼저)
    pub nodes: [u64; 3],
    /// 클러스터의 VM 수(단계마다, [`PHASES`] 순)
    pub phases: [u64; PHASES.len()],
    /// 이 노드가 아는 리더가 있고 정족수가 있다.
    pub leader_present: bool,
    /// 이 노드가 Raft 리더다.
    pub is_leader: bool,
    /// 이 노드가 가진 `firing` 경보 수(info, warning, critical). 경보 장부가 없는 노드(위트니스)는 None이다.
    pub alerts_firing: Option<[u64; 3]>,
    /// 클러스터 지금 W(계획 93-2 — 리더만, 노드 마지막 표본 합). 모르면 None이다.
    pub cluster_power_w: Option<f64>,
    /// 전원 관리 설정이 있는 노드(이름 순)와 대기(`standby`·`wake_failed`) 여부(계획 93 — 리더만: 대기 노드는 꺼져 있다)
    pub standby: Vec<(String, bool)>,
    /// 스마트 PDU(계획 123 — 리더만, 폴러의 게시판): 이름, 마지막 회차 성공, 읽은 콘센트 수
    pub pdus: Vec<(String, bool, u32)>,
    /// 이 노드의 포트 미러링(이름, 보낸 바이트, 버린 패킷 — 계획 183)
    pub mirrors: Vec<(String, u64, u64)>,
    /// 이 노드의 FC 포트(WWPN 순 — 계획 189)
    pub fc: Vec<orbivisor_driver::fc::FcCounters>,
    /// PDU 카운터로 센 노드 kWh(리더만 — 이 리더가 센 것부터)
    pub pdu_energy: Vec<(String, f64)>,
    /// 이 노드 GPU의 마지막 표본(주소 순)과 모델·풀 이름(계획 94-6 — 풀에 없으면 빈 글)
    pub gpus: Vec<(GpuSample, String, String)>,
    /// 이 노드 GPU에 붙은 VM: 주소, VM id
    pub gpu_assigned: Vec<(String, Uuid)>,
    /// 이 노드 VM의 GPU: VM id, 풀, 프로필(없으면 빈 글), 표본
    pub vm_gpus: Vec<(Uuid, String, String, VmGpuSample)>,
    /// GPU 풀 자리(리더만): 풀, 프로필(없으면 빈 글), 전체, 쓰임
    pub gpu_pools: Vec<(String, String, u32, u32)>,
    /// 이 노드 VM의 게스트 안 지표(계획 96 — Orbivisor 에이전트가 답한 VM만, id 순)
    pub guest_metrics: Vec<(Uuid, orbivisor_types::guest::GuestMetrics)>,
}

/// VM 단계(레이블 `phase`). 없는 단계도 0으로 내보내 시리즈가 사라지지 않게 한다.
const PHASES: [VmPhase; 6] = [
    VmPhase::Stopped,
    VmPhase::Starting,
    VmPhase::Running,
    VmPhase::Stopping,
    VmPhase::Failed,
    VmPhase::Migrating,
];

fn phase_name(phase: VmPhase) -> &'static str {
    match phase {
        VmPhase::Stopped => "stopped",
        VmPhase::Starting => "starting",
        VmPhase::Running => "running",
        VmPhase::Stopping => "stopping",
        VmPhase::Failed => "failed",
        VmPhase::Migrating => "migrating",
        // 계획 90: 옮겨 오는 VM은 아직 이 클러스터 것이 아니라 [`PHASES`]에 없다(세지 않음 — 시리즈 그대로).
        VmPhase::Incoming => "incoming",
    }
}

/// 클러스터와 이 노드의 지금 값을 모은다.
fn snapshot(state: &AppState) -> Result<Snapshot, ApiError> {
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let vms = state.cluster.list::<VmSpec>()?.1;
    let me = nodes.iter().find(|n| n.id == state.node);
    let since = Some(SystemClock.now_ms() - FRESH_MS);
    let source = state.metrics.as_ref();
    let sample = source.and_then(|s| {
        s.read(&MetricsQuery {
            scope: MetricsScope::Nodes,
            since,
        })
        .node
        .and_then(|series| series.samples.into_iter().last())
    });
    let mut mine: Vec<_> = vms
        .iter()
        .filter(|vm| vm.status.node == Some(state.node))
        .map(|vm| {
            let last = source.and_then(|s| {
                s.read(&MetricsQuery {
                    scope: MetricsScope::Vm { id: vm.id },
                    since,
                })
                .vms
                .into_iter()
                .filter(|series| series.vm == vm.id)
                .flat_map(|series| series.samples)
                .max_by_key(|s| s.t)
            });
            (vm.id, vm.name.clone(), last)
        })
        .collect();
    mine.sort_by_key(|(id, _, _)| *id);
    let mut pools: Vec<_> = me
        .map(|n| {
            n.status
                .pools
                .iter()
                .filter(|(_, p)| p.ready)
                .map(|(name, p)| {
                    (
                        name.clone(),
                        p.total_bytes.saturating_sub(p.available_bytes),
                        p.total_bytes,
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    pools.sort();
    let mut counts = [0u64; 3];
    for n in &nodes {
        let i = if n.spec.maintenance {
            2
        } else if n.status.online {
            0
        } else {
            1
        };
        counts[i] += 1;
    }
    let mut phases = [0u64; PHASES.len()];
    for vm in &vms {
        if let Some(i) = PHASES.iter().position(|p| *p == vm.status.phase) {
            phases[i] += 1;
        }
    }
    let health = state.cluster.health();
    let is_leader = health.leader == Some(NodeId(state.node));
    // GPU(계획 94-6): 표본의 GPU에 노드 목록의 모델과 풀 상태의 풀 이름을 붙인다.
    let gpu_pools = state.cluster.list::<GpuPoolSpec>()?.1;
    let me_name = me.map(|n| n.name.as_str());
    let pool_of = |address: &str| {
        (gpu_pools.iter())
            .find(|p| {
                (p.status.nodes.iter()).any(|n| {
                    Some(n.node.as_str()) == me_name && n.devices.iter().any(|d| d == address)
                })
            })
            .map(|p| p.name.clone())
            .unwrap_or_default()
    };
    let gpus = (sample.iter())
        .flat_map(|s| s.gpus.iter())
        .map(|g| {
            let model = (me.and_then(|n| n.status.gpus.as_ref()))
                .and_then(|list| list.devices.iter().find(|d| d.address == g.address))
                .map(|d| d.model.clone())
                .unwrap_or_default();
            (g.clone(), model, pool_of(&g.address))
        })
        .collect();
    let mut gpu_assigned = Vec::new();
    let mut vm_gpus = Vec::new();
    for vm in vms.iter().filter(|vm| vm.status.node == Some(state.node)) {
        for a in vm.status.gpus.iter().filter(|a| a.node == state.node) {
            gpu_assigned.push((a.address.clone(), vm.id));
        }
        let last = mine
            .iter()
            .find(|(id, _, _)| *id == vm.id)
            .and_then(|(_, _, s)| s.as_ref());
        for g in last.iter().flat_map(|s| s.gpus.iter()) {
            let a = vm.status.gpus.iter().find(|a| a.address == g.address);
            vm_gpus.push((
                vm.id,
                a.map(|a| a.pool.clone()).unwrap_or_default(),
                a.and_then(|a| a.profile.clone()).unwrap_or_default(),
                g.clone(),
            ));
        }
    }
    gpu_assigned.sort();
    let gpu_capacity = if is_leader {
        let mut list: Vec<_> = (gpu_pools.iter())
            .flat_map(|p| {
                p.status.capacity.iter().map(|c| {
                    let profile = c.profile.clone().unwrap_or_default();
                    (p.name.clone(), profile, c.total, c.used)
                })
            })
            .collect();
        list.sort();
        list
    } else {
        Vec::new()
    };
    Ok(Snapshot {
        node: me.map_or_else(|| state.node.to_string(), |n| n.name.clone()),
        sample,
        vms: mine,
        pools,
        nodes: counts,
        phases,
        leader_present: health.quorum,
        is_leader,
        alerts_firing: crate::alerts::firing_counts(state),
        cluster_power_w: None,
        standby: Vec::new(),
        pdus: Vec::new(),
        mirrors: state.mirrors.get(),
        fc: Vec::new(),
        pdu_energy: Vec::new(),
        gpus,
        gpu_assigned,
        vm_gpus,
        gpu_pools: gpu_capacity,
        guest_metrics: Vec::new(),
    })
}

/// 레이블 값 이스케이프(`\` → `\\`, `"` → `\"`, 줄바꿈 → `\n`)
fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

/// 지표 하나(같은 이름의 줄들). 줄이 없으면 HELP·TYPE도 쓰지 않는다.
struct Family {
    name: &'static str,
    help: &'static str,
    /// `gauge`, 누적 수는 `counter`(계획 94-6)
    kind: &'static str,
    lines: Vec<(String, f64)>,
}

impl Family {
    fn new(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            help,
            kind: "gauge",
            lines: Vec::new(),
        }
    }

    fn counter(name: &'static str, help: &'static str) -> Self {
        Self {
            kind: "counter",
            ..Self::new(name, help)
        }
    }

    /// 레이블 `labels`(이름, 값)의 줄. 값을 모르거나 유한하지 않으면 뺀다.
    fn add(&mut self, labels: &[(&str, &str)], value: Option<f64>) {
        let Some(value) = value.filter(|v| v.is_finite()) else {
            return;
        };
        let labels = labels
            .iter()
            .map(|(k, v)| format!("{k}=\"{}\"", escape(v)))
            .collect::<Vec<_>>()
            .join(",");
        self.lines.push((labels, value));
    }

    fn write(&self, out: &mut String) {
        if self.lines.is_empty() {
            return;
        }
        let _ = writeln!(out, "# HELP {} {}", self.name, self.help);
        let _ = writeln!(out, "# TYPE {} {}", self.name, self.kind);
        for (labels, value) in &self.lines {
            if labels.is_empty() {
                let _ = writeln!(out, "{} {value}", self.name);
            } else {
                let _ = writeln!(out, "{}{{{labels}}} {value}", self.name);
            }
        }
    }
}

fn mib(v: Option<u64>) -> Option<f64> {
    v.map(|v| v as f64 * MIB)
}

fn ratio(percent: Option<f64>) -> Option<f64> {
    percent.map(|p| p / 100.0)
}

/// 텍스트 형식 0.0.4로 쓴다.
pub(crate) fn render(s: &Snapshot) -> String {
    let mut families = Vec::new();
    let mut f = Family::new(
        "orbivisor_cluster_leader_present",
        "Whether this node knows a cluster leader that has a quorum (1) or not (0).",
    );
    f.add(&[], Some(f64::from(u8::from(s.leader_present))));
    families.push(f);
    let mut f = Family::new(
        "orbivisor_cluster_nodes",
        "Cluster nodes by state (maintenance before online/offline).",
    );
    for (state, n) in ["online", "offline", "maintenance"].iter().zip(s.nodes) {
        f.add(&[("state", state)], Some(n as f64));
    }
    families.push(f);
    let mut f = Family::new("orbivisor_cluster_vms", "Cluster VMs by phase.");
    for (phase, n) in PHASES.iter().zip(s.phases) {
        f.add(&[("phase", phase_name(*phase))], Some(n as f64));
    }
    families.push(f);
    let node = [("node", s.node.as_str())];
    let mut f = Family::new(
        "orbivisor_node_is_raft_leader",
        "Whether this node is the Raft leader (1) or not (0).",
    );
    f.add(&node, Some(f64::from(u8::from(s.is_leader))));
    families.push(f);
    if let Some(counts) = s.alerts_firing {
        let mut f = Family::new(
            "orbivisor_alerts_firing",
            "Firing alerts this node holds (its node alerts, and the leader alerts on the leader), by severity.",
        );
        for (severity, n) in ["info", "warning", "critical"].iter().zip(counts) {
            f.add(&[("severity", severity)], Some(n as f64));
        }
        families.push(f);
    }
    if let Some(n) = &s.sample {
        let rows: [(&'static str, &'static str, Option<f64>); 12] = [
            (
                "orbivisor_node_cpu_usage_ratio",
                "CPU usage of the node over all cores (0-1), last 5 s sample.",
                ratio(n.cpu),
            ),
            (
                "orbivisor_node_memory_used_bytes",
                "Memory used on the node.",
                mib(n.mem_used_mib),
            ),
            (
                "orbivisor_node_memory_total_bytes",
                "Memory of the node.",
                mib(n.mem_total_mib),
            ),
            (
                "orbivisor_node_disk_read_bytes_per_second",
                "Bytes read from the node's physical disks per second.",
                n.disk_read_bps,
            ),
            (
                "orbivisor_node_disk_write_bytes_per_second",
                "Bytes written to the node's physical disks per second.",
                n.disk_write_bps,
            ),
            (
                "orbivisor_node_network_receive_bytes_per_second",
                "Bytes received on the node's physical NICs per second.",
                n.net_rx_bps,
            ),
            (
                "orbivisor_node_network_transmit_bytes_per_second",
                "Bytes sent on the node's physical NICs per second.",
                n.net_tx_bps,
            ),
            (
                "orbivisor_node_fs_used_bytes",
                "Used bytes of the file system holding the data directory.",
                mib(n.fs_used_mib),
            ),
            (
                "orbivisor_node_fs_total_bytes",
                "Size of the file system holding the data directory.",
                mib(n.fs_total_mib),
            ),
            // 계획 111-3
            (
                "orbivisor_node_cpu_steal_ratio",
                "CPU time the hypervisor under this node took (0-1, when the node is itself a VM), last 5 s sample.",
                ratio(n.cpu_steal),
            ),
            (
                "orbivisor_node_cpu_iowait_ratio",
                "CPU time idle while waiting for I/O (0-1), last 5 s sample.",
                ratio(n.cpu_iowait),
            ),
            (
                "orbivisor_node_disk_latency_seconds",
                "Average time per I/O on the node's physical disks, last 5 s sample (absent without I/O).",
                n.disk_latency_ms.map(|ms| ms / 1000.0),
            ),
        ];
        for (name, help, value) in rows {
            let mut f = Family::new(name, help);
            f.add(&node, value);
            families.push(f);
        }
        // 노드 전력(계획 93-2): 원천을 레이블로, 추정 원천(RAPL·모델)이면 1
        if let Some(source) = n.power_source {
            let mut f = Family::new(
                "orbivisor_node_power_watts",
                "Power drawn by the node in watts, by reading source (BMC, IPMI, hwmon meter, RAPL or model), last 5 s sample.",
            );
            // GPU W를 더한 추정 원천(계획 94-6)은 `rapl+gpu`처럼 적는다.
            let source = match n.power_gpu_w {
                Some(_) => format!("{}+gpu", source.as_str()),
                None => source.as_str().to_string(),
            };
            f.add(&[node[0], ("source", &source)], n.power_w);
            families.push(f);
            let mut f = Family::new(
                "orbivisor_node_power_estimated",
                "Whether the node power is an estimate (RAPL or model) (1) or measured (0).",
            );
            f.add(
                &node,
                n.power_w.map(|_| f64::from(u8::from(n.power_estimated))),
            );
            families.push(f);
        }
    }
    fc_families(s, &mut families);
    gpu_families(s, &mut families);
    let mut f = Family::new(
        "orbivisor_cluster_power_watts",
        "Power drawn by all nodes in watts (sum of their last samples); only the Raft leader exports it.",
    );
    f.add(&[], s.cluster_power_w);
    families.push(f);
    let mut f = Family::new(
        "orbivisor_node_standby",
        "Whether the node is in standby or failed to wake (1) or not (0), for nodes with power settings; only the Raft leader exports it.",
    );
    for (name, standby) in &s.standby {
        f.add(&[("node", name)], Some(f64::from(u8::from(*standby))));
    }
    families.push(f);
    let mut up = Family::new(
        "orbivisor_pdu_up",
        "Whether the leader read the smart PDU in its last round (1) or not (0); only the Raft leader exports it.",
    );
    let mut outlets = Family::new(
        "orbivisor_pdu_outlets",
        "Outlets the leader read from the smart PDU; only the Raft leader exports it.",
    );
    for (name, ok, n) in &s.pdus {
        up.add(&[("pdu", name)], Some(f64::from(u8::from(*ok))));
        outlets.add(&[("pdu", name)], Some(f64::from(*n)));
    }
    families.push(up);
    families.push(outlets);
    let mut sent = Family::counter(
        "orbivisor_port_mirror_sent_bytes_total",
        "Mirrored traffic this node sent, since it set up the mirror; read once a minute.",
    );
    let mut dropped = Family::counter(
        "orbivisor_port_mirror_dropped_packets_total",
        "Mirrored packets this node dropped over the limit, since it set up the mirror; read once a minute.",
    );
    for (name, bytes, packets) in &s.mirrors {
        let labels = [("node", s.node.as_str()), ("mirror", name.as_str())];
        sent.add(&labels, Some(*bytes as f64));
        dropped.add(&labels, Some(*packets as f64));
    }
    families.push(sent);
    families.push(dropped);
    let mut f = Family::counter(
        "orbivisor_pdu_node_energy_kwh_total",
        "Energy the node drew in kWh by its PDU outlet counters, since this leader started counting; only the Raft leader exports it.",
    );
    for (node, kwh) in &s.pdu_energy {
        f.add(&[("node", node)], Some(*kwh));
    }
    families.push(f);
    let mut used = Family::new(
        "orbivisor_pool_used_bytes",
        "Used bytes of a storage pool ready on this node.",
    );
    let mut total = Family::new(
        "orbivisor_pool_total_bytes",
        "Size of a storage pool ready on this node.",
    );
    for (pool, u, t) in &s.pools {
        used.add(&[("pool", pool)], Some(*u as f64));
        total.add(&[("pool", pool)], Some(*t as f64));
    }
    families.push(used);
    families.push(total);
    let mut info = Family::new(
        "orbivisor_vm_info",
        "VMs placed on this node; joins vm_id to the VM name.",
    );
    type VmValue = fn(&VmSample) -> Option<f64>;
    let vm_rows: [(&'static str, &'static str, VmValue); 15] = [
        (
            "orbivisor_vm_cpu_usage_ratio",
            "CPU usage of the VM relative to its vCPUs (1 = all busy), last 5 s sample.",
            |v| ratio(v.cpu),
        ),
        (
            "orbivisor_vm_memory_rss_bytes",
            "Resident memory of the VM's QEMU process.",
            |v| mib(v.mem_rss_mib),
        ),
        (
            "orbivisor_vm_disk_read_bytes_per_second",
            "Bytes read by the VM from all its disks per second.",
            |v| v.disk_read_bps,
        ),
        (
            "orbivisor_vm_disk_write_bytes_per_second",
            "Bytes written by the VM to all its disks per second.",
            |v| v.disk_write_bps,
        ),
        (
            "orbivisor_vm_disk_read_ops_per_second",
            "Read operations of the VM on all its disks per second.",
            |v| v.disk_read_iops,
        ),
        (
            "orbivisor_vm_disk_write_ops_per_second",
            "Write operations of the VM on all its disks per second.",
            |v| v.disk_write_iops,
        ),
        (
            "orbivisor_vm_network_receive_bytes_per_second",
            "Bytes received by the VM's guest NICs per second.",
            |v| v.net_rx_bps,
        ),
        (
            "orbivisor_vm_network_transmit_bytes_per_second",
            "Bytes sent by the VM's guest NICs per second.",
            |v| v.net_tx_bps,
        ),
        (
            "orbivisor_vm_power_watts",
            "Estimated power share of the VM in watts (CPU time share of the dynamic power plus memory share of the idle power).",
            |v| v.power_w,
        ),
        // 계획 111-3
        (
            "orbivisor_vm_cpu_wait_ratio",
            "Time the VM's vCPUs were ready but waited for a host CPU, per vCPU (0-1, like vSphere CPU ready), last 5 s sample.",
            |v| ratio(v.cpu_wait),
        ),
        (
            "orbivisor_vm_disk_latency_seconds",
            "Average time per guest disk I/O as QEMU measured it, last 5 s sample (absent without I/O).",
            |v| v.disk_latency_ms.map(|ms| ms / 1000.0),
        ),
        // 계획 188
        (
            "orbivisor_vm_memory_compressed_bytes",
            "Guest memory the node keeps compressed in its own memory (zswap, size before compression).",
            |v| mib(v.memory.map(|m| m.compressed_mib)),
        ),
        (
            "orbivisor_vm_memory_swapped_bytes",
            "Guest memory on the node's swap devices.",
            |v| mib(v.memory.map(|m| m.swapped_mib)),
        ),
        (
            "orbivisor_vm_memory_balloon_bytes",
            "Guest memory taken by the balloon.",
            |v| mib(v.memory.map(|m| m.balloon_mib)),
        ),
        (
            "orbivisor_vm_memory_refault_bytes_per_second",
            "Reclaimed guest memory read back per second.",
            |v| v.memory?.refault_bps,
        ),
    ];
    let mut vm_families: Vec<Family> = vm_rows
        .iter()
        .map(|(name, help, _)| Family::new(name, help))
        .collect();
    for (id, name, sample) in &s.vms {
        let id = id.to_string();
        info.add(
            &[("vm_id", &id), ("vm", name), ("node", &s.node)],
            Some(1.0),
        );
        if let Some(sample) = sample {
            for ((_, _, value), f) in vm_rows.iter().zip(&mut vm_families) {
                f.add(&[("vm_id", &id)], value(sample));
            }
        }
    }
    families.push(info);
    families.extend(vm_families);
    vm_gpu_families(s, &mut families);
    guest_families(s, &mut families);
    let mut out = String::new();
    for f in &families {
        f.write(&mut out);
    }
    out
}

/// 이 노드의 FC 포트 지표(계획 189). FC HBA가 없으면 아무 줄도 없다.
fn fc_families(s: &Snapshot, families: &mut Vec<Family>) {
    let mut up = Family::new(
        "orbivisor_node_fc_port_up",
        "1 when the FC port has a link, by WWPN.",
    );
    let mut failures = Family::counter(
        "orbivisor_node_fc_link_failures_total",
        "Link failures of the FC port since its driver was loaded.",
    );
    let mut crc = Family::counter(
        "orbivisor_node_fc_crc_errors_total",
        "Frames with a bad CRC received by the FC port since its driver was loaded.",
    );
    let mut signal = Family::counter(
        "orbivisor_node_fc_signal_losses_total",
        "Times the FC port lost the signal since its driver was loaded.",
    );
    for p in &s.fc {
        let labels = [("node", s.node.as_str()), ("wwpn", p.wwpn.as_str())];
        up.add(&labels, Some(f64::from(u8::from(p.online))));
        failures.add(&labels, p.link_failures.map(|n| n as f64));
        crc.add(&labels, p.crc_errors.map(|n| n as f64));
        signal.add(&labels, p.signal_losses.map(|n| n as f64));
    }
    families.extend([up, failures, crc, signal]);
}

/// 노드 GPU 지표(계획 94-6, 설계 §10.3 — DCGM의 `DCGM_FI_DEV_GPU_UTIL`·`FB_USED`·`GPU_TEMP`·`POWER_USAGE`·`ECC_*_TOTAL`·
/// `XID_ERRORS`와 같은 뜻). GPU가 없으면 아무 줄도 없다.
fn gpu_families(s: &Snapshot, families: &mut Vec<Family>) {
    type GpuValue = fn(&GpuSample) -> Option<f64>;
    let rows: [(&'static str, &'static str, GpuValue); 5] = [
        (
            "orbivisor_gpu_utilization_ratio",
            "GPU utilization (0-1), last 5 s sample (DCGM_FI_DEV_GPU_UTIL).",
            |g| ratio(g.util),
        ),
        (
            "orbivisor_gpu_memory_used_bytes",
            "GPU framebuffer memory used (DCGM_FI_DEV_FB_USED).",
            |g| mib(g.fb_used_mib),
        ),
        (
            "orbivisor_gpu_memory_total_bytes",
            "GPU framebuffer memory size.",
            |g| mib(g.fb_total_mib),
        ),
        (
            "orbivisor_gpu_temperature_celsius",
            "GPU temperature in Celsius (DCGM_FI_DEV_GPU_TEMP).",
            |g| g.temp_c,
        ),
        (
            "orbivisor_gpu_power_watts",
            "GPU power draw in watts (DCGM_FI_DEV_POWER_USAGE).",
            |g| g.power_w,
        ),
    ];
    let mut list: Vec<Family> = (rows.iter())
        .map(|(name, help, _)| Family::new(name, help))
        .collect();
    let mut ecc = Family::counter(
        "orbivisor_gpu_ecc_errors_total",
        "GPU ECC errors since the driver loaded, by kind (DCGM_FI_DEV_ECC_SBE_VOL_TOTAL / DBE).",
    );
    let mut xid = Family::counter(
        "orbivisor_gpu_xid_errors_total",
        "GPU Xid errors seen since this node started, by Xid (DCGM_FI_DEV_XID_ERRORS).",
    );
    for (g, model, pool) in &s.gpus {
        let labels = [
            ("node", s.node.as_str()),
            ("gpu", g.address.as_str()),
            ("model", model.as_str()),
            ("pool", pool.as_str()),
        ];
        for ((_, _, value), f) in rows.iter().zip(&mut list) {
            f.add(&labels, value(g));
        }
        let with = |k: &'static str, v: &str| {
            let mut l: Vec<(&str, String)> =
                labels.iter().map(|(a, b)| (*a, b.to_string())).collect();
            l.push((k, v.to_string()));
            l
        };
        for (kind, n) in [
            ("corrected", g.ecc_corrected),
            ("uncorrected", g.ecc_uncorrected),
        ] {
            let l = with("kind", kind);
            let l: Vec<(&str, &str)> = l.iter().map(|(a, b)| (*a, b.as_str())).collect();
            ecc.add(&l, n.map(|n| n as f64));
        }
        for x in &g.xids {
            let l = with("xid", &x.xid.to_string());
            let l: Vec<(&str, &str)> = l.iter().map(|(a, b)| (*a, b.as_str())).collect();
            xid.add(&l, Some(x.count as f64));
        }
    }
    let mut assigned = Family::new(
        "orbivisor_gpu_assigned",
        "GPUs on this node given to a VM (1), by VM id.",
    );
    for (address, vm) in &s.gpu_assigned {
        let vm = vm.to_string();
        assigned.add(
            &[("node", &s.node), ("gpu", address), ("vm_id", &vm)],
            Some(1.0),
        );
    }
    families.extend(list);
    families.push(ecc);
    families.push(xid);
    families.push(assigned);
    let mut capacity = Family::new(
        "orbivisor_gpu_pool_capacity",
        "GPU units of a pool profile (whole GPUs, vGPU or MIG instances); only the Raft leader exports it.",
    );
    let mut used = Family::new(
        "orbivisor_gpu_pool_used",
        "GPU units of a pool profile given to VMs; only the Raft leader exports it.",
    );
    for (pool, profile, total, u) in &s.gpu_pools {
        let labels = [("pool", pool.as_str()), ("profile", profile.as_str())];
        capacity.add(&labels, Some(f64::from(*total)));
        used.add(&labels, Some(f64::from(*u)));
    }
    families.push(capacity);
    families.push(used);
}

/// 게스트 안 지표(계획 96 §6): Orbivisor 에이전트가 알린 메모리·CPU. 그 에이전트가 없는 VM은 시리즈가 없다.
fn guest_families(s: &Snapshot, families: &mut Vec<Family>) {
    let mut available = Family::new(
        "orbivisor_vm_guest_memory_available_bytes",
        "Memory available inside the guest (MemAvailable), from the Orbivisor guest agent.",
    );
    let mut total = Family::new(
        "orbivisor_vm_guest_memory_total_bytes",
        "Memory the guest operating system sees, from the Orbivisor guest agent.",
    );
    let mut cpu = Family::new(
        "orbivisor_vm_guest_cpu_ratio",
        "CPU use inside the guest (0-1, all CPUs), from the Orbivisor guest agent.",
    );
    for (vm, m) in &s.guest_metrics {
        let vm = vm.to_string();
        let labels = [("vm_id", vm.as_str())];
        available.add(&labels, Some(m.mem_available as f64));
        total.add(&labels, Some(m.mem_total as f64));
        cpu.add(&labels, m.cpu_percent.map(|p| f64::from(p) / 100.0));
    }
    families.push(available);
    families.push(total);
    families.push(cpu);
}

/// VM GPU 지표(계획 94-6): vGPU·MIG는 호스트 NVML, 통째 넘긴 GPU는 게스트 에이전트의 값
fn vm_gpu_families(s: &Snapshot, families: &mut Vec<Family>) {
    let mut util = Family::new(
        "orbivisor_vm_gpu_utilization_ratio",
        "GPU utilization of a VM's GPU (0-1), from host NVML (vGPU/MIG) or the guest agent (passthrough).",
    );
    let mut mem = Family::new(
        "orbivisor_vm_gpu_memory_used_bytes",
        "GPU framebuffer memory used by a VM's GPU.",
    );
    for (vm, pool, profile, g) in &s.vm_gpus {
        let vm = vm.to_string();
        let labels = [
            ("vm_id", vm.as_str()),
            ("gpu", g.address.as_str()),
            ("pool", pool.as_str()),
            ("profile", profile.as_str()),
        ];
        util.add(&labels, ratio(g.util));
        mem.add(&labels, mib(g.fb_used_mib));
    }
    families.push(util);
    families.push(mem);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_sample() -> NodeSample {
        NodeSample {
            t: 1,
            cpu: Some(25.0),
            mem_used_mib: Some(1024),
            mem_total_mib: Some(4096),
            disk_read_bps: None,
            disk_write_bps: Some(512.5),
            net_rx_bps: Some(0.0),
            net_tx_bps: Some(f64::NAN),
            fs_used_mib: Some(1),
            fs_total_mib: Some(2),
            interfaces: Vec::new(),
            temp_max_c: None,
            net_errors: None,
            power_w: None,
            power_source: None,
            power_age_s: None,
            power_estimated: false,
            co2_rate: None,
            gpus: Vec::new(),
            power_gpu_w: None,
            cpu_steal: None,
            cpu_iowait: None,
            disk_latency_ms: None,
        }
    }

    fn vm_sample() -> VmSample {
        VmSample {
            t: 1,
            cpu: Some(150.0),
            mem_rss_mib: Some(300),
            disk_read_bps: Some(1.0),
            disk_write_bps: None,
            disk_read_iops: Some(2.0),
            disk_write_iops: None,
            net_rx_bps: None,
            net_tx_bps: Some(3.0),
            power_w: None,
            gpus: Vec::new(),
            cpu_wait: None,
            memory: None,
            disk_latency_ms: None,
        }
    }

    #[test]
    fn renders_text_format_with_low_cardinality_labels() {
        let s = Snapshot {
            node: "node1".into(),
            sample: Some(node_sample()),
            vms: vec![
                (Uuid::from_u128(1), "web \"1\"\\x".into(), Some(vm_sample())),
                (Uuid::from_u128(2), "idle".into(), None),
            ],
            pools: vec![("local".into(), 10, 30)],
            nodes: [2, 1, 1],
            phases: [3, 0, 1, 0, 0, 0],
            leader_present: true,
            is_leader: false,
            alerts_firing: Some([0, 2, 1]),
            cluster_power_w: None,
            standby: Vec::new(),
            pdus: Vec::new(),
            mirrors: Vec::new(),
            pdu_energy: Vec::new(),
            ..Default::default()
        };
        let expected = r#"# HELP orbivisor_cluster_leader_present Whether this node knows a cluster leader that has a quorum (1) or not (0).
# TYPE orbivisor_cluster_leader_present gauge
orbivisor_cluster_leader_present 1
# HELP orbivisor_cluster_nodes Cluster nodes by state (maintenance before online/offline).
# TYPE orbivisor_cluster_nodes gauge
orbivisor_cluster_nodes{state="online"} 2
orbivisor_cluster_nodes{state="offline"} 1
orbivisor_cluster_nodes{state="maintenance"} 1
# HELP orbivisor_cluster_vms Cluster VMs by phase.
# TYPE orbivisor_cluster_vms gauge
orbivisor_cluster_vms{phase="stopped"} 3
orbivisor_cluster_vms{phase="starting"} 0
orbivisor_cluster_vms{phase="running"} 1
orbivisor_cluster_vms{phase="stopping"} 0
orbivisor_cluster_vms{phase="failed"} 0
orbivisor_cluster_vms{phase="migrating"} 0
# HELP orbivisor_node_is_raft_leader Whether this node is the Raft leader (1) or not (0).
# TYPE orbivisor_node_is_raft_leader gauge
orbivisor_node_is_raft_leader{node="node1"} 0
# HELP orbivisor_alerts_firing Firing alerts this node holds (its node alerts, and the leader alerts on the leader), by severity.
# TYPE orbivisor_alerts_firing gauge
orbivisor_alerts_firing{severity="info"} 0
orbivisor_alerts_firing{severity="warning"} 2
orbivisor_alerts_firing{severity="critical"} 1
# HELP orbivisor_node_cpu_usage_ratio CPU usage of the node over all cores (0-1), last 5 s sample.
# TYPE orbivisor_node_cpu_usage_ratio gauge
orbivisor_node_cpu_usage_ratio{node="node1"} 0.25
# HELP orbivisor_node_memory_used_bytes Memory used on the node.
# TYPE orbivisor_node_memory_used_bytes gauge
orbivisor_node_memory_used_bytes{node="node1"} 1073741824
# HELP orbivisor_node_memory_total_bytes Memory of the node.
# TYPE orbivisor_node_memory_total_bytes gauge
orbivisor_node_memory_total_bytes{node="node1"} 4294967296
# HELP orbivisor_node_disk_write_bytes_per_second Bytes written to the node's physical disks per second.
# TYPE orbivisor_node_disk_write_bytes_per_second gauge
orbivisor_node_disk_write_bytes_per_second{node="node1"} 512.5
# HELP orbivisor_node_network_receive_bytes_per_second Bytes received on the node's physical NICs per second.
# TYPE orbivisor_node_network_receive_bytes_per_second gauge
orbivisor_node_network_receive_bytes_per_second{node="node1"} 0
# HELP orbivisor_node_fs_used_bytes Used bytes of the file system holding the data directory.
# TYPE orbivisor_node_fs_used_bytes gauge
orbivisor_node_fs_used_bytes{node="node1"} 1048576
# HELP orbivisor_node_fs_total_bytes Size of the file system holding the data directory.
# TYPE orbivisor_node_fs_total_bytes gauge
orbivisor_node_fs_total_bytes{node="node1"} 2097152
# HELP orbivisor_pool_used_bytes Used bytes of a storage pool ready on this node.
# TYPE orbivisor_pool_used_bytes gauge
orbivisor_pool_used_bytes{pool="local"} 10
# HELP orbivisor_pool_total_bytes Size of a storage pool ready on this node.
# TYPE orbivisor_pool_total_bytes gauge
orbivisor_pool_total_bytes{pool="local"} 30
# HELP orbivisor_vm_info VMs placed on this node; joins vm_id to the VM name.
# TYPE orbivisor_vm_info gauge
orbivisor_vm_info{vm_id="00000000-0000-0000-0000-000000000001",vm="web \"1\"\\x",node="node1"} 1
orbivisor_vm_info{vm_id="00000000-0000-0000-0000-000000000002",vm="idle",node="node1"} 1
# HELP orbivisor_vm_cpu_usage_ratio CPU usage of the VM relative to its vCPUs (1 = all busy), last 5 s sample.
# TYPE orbivisor_vm_cpu_usage_ratio gauge
orbivisor_vm_cpu_usage_ratio{vm_id="00000000-0000-0000-0000-000000000001"} 1.5
# HELP orbivisor_vm_memory_rss_bytes Resident memory of the VM's QEMU process.
# TYPE orbivisor_vm_memory_rss_bytes gauge
orbivisor_vm_memory_rss_bytes{vm_id="00000000-0000-0000-0000-000000000001"} 314572800
# HELP orbivisor_vm_disk_read_bytes_per_second Bytes read by the VM from all its disks per second.
# TYPE orbivisor_vm_disk_read_bytes_per_second gauge
orbivisor_vm_disk_read_bytes_per_second{vm_id="00000000-0000-0000-0000-000000000001"} 1
# HELP orbivisor_vm_disk_read_ops_per_second Read operations of the VM on all its disks per second.
# TYPE orbivisor_vm_disk_read_ops_per_second gauge
orbivisor_vm_disk_read_ops_per_second{vm_id="00000000-0000-0000-0000-000000000001"} 2
# HELP orbivisor_vm_network_transmit_bytes_per_second Bytes sent by the VM's guest NICs per second.
# TYPE orbivisor_vm_network_transmit_bytes_per_second gauge
orbivisor_vm_network_transmit_bytes_per_second{vm_id="00000000-0000-0000-0000-000000000001"} 3
"#;
        assert_eq!(render(&s), expected);
    }

    /// 위트니스(지표 없음): 클러스터 값과 리더 여부만
    #[test]
    fn a_node_without_samples_exports_cluster_values_only() {
        let s = Snapshot {
            node: "w".into(),
            leader_present: false,
            is_leader: false,
            ..Snapshot::default()
        };
        let text = render(&s);
        assert!(text.contains("orbivisor_cluster_leader_present 0\n"));
        assert!(text.contains("orbivisor_node_is_raft_leader{node=\"w\"} 0\n"));
        assert!(!text.contains("orbivisor_node_cpu"));
        assert!(!text.contains("orbivisor_vm_"));
        // 경보 장부가 없는 노드(위트니스)는 경보 수를 내지 않는다.
        assert!(!text.contains("orbivisor_alerts_firing"));
        assert!(!text.contains("orbivisor_pool_"));
    }

    /// 계획 93-2: 노드 전력은 원천 레이블과 추정 표시, VM은 추정 몫, 클러스터 전력은 값이 있을 때(리더)만 낸다. 전력을
    /// 모르면 그 줄들이 없다(옛 출력 그대로).
    #[test]
    fn renders_power_lines() {
        let plain = render(&Snapshot {
            node: "node1".into(),
            sample: Some(node_sample()),
            vms: vec![(Uuid::from_u128(1), "web".into(), Some(vm_sample()))],
            ..Snapshot::default()
        });
        assert!(!plain.contains("power"), "{plain}");
        let mut sample = node_sample();
        sample.power_w = Some(312.5);
        sample.power_source = Some(orbivisor_types::power::PowerSource::Rapl);
        sample.power_estimated = true;
        let mut vm = vm_sample();
        vm.power_w = Some(41.25);
        let text = render(&Snapshot {
            node: "node1".into(),
            sample: Some(sample),
            vms: vec![(Uuid::from_u128(1), "web".into(), Some(vm))],
            cluster_power_w: Some(900.0),
            ..Snapshot::default()
        });
        for line in [
            "# TYPE orbivisor_node_power_watts gauge",
            "orbivisor_node_power_watts{node=\"node1\",source=\"rapl\"} 312.5",
            "orbivisor_node_power_estimated{node=\"node1\"} 1",
            "orbivisor_cluster_power_watts 900",
            "orbivisor_vm_power_watts{vm_id=\"00000000-0000-0000-0000-000000000001\"} 41.25",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}\n{text}");
        }
    }

    /// 계획 189: FC 포트의 링크와 누적 오류. 드라이버가 세지 않는 값과 FC가 없는 노드는 줄이 없다.
    #[test]
    fn renders_fc_port_lines() {
        let none = Snapshot::default();
        assert!(!render(&none).contains("_fc_"));
        let text = render(&Snapshot {
            node: "node1".into(),
            fc: vec![orbivisor_driver::fc::FcCounters {
                wwpn: "50:01:43:80:00:00:00:0a".into(),
                online: true,
                link_failures: Some(3),
                ..Default::default()
            }],
            ..Snapshot::default()
        });
        let labels = "{node=\"node1\",wwpn=\"50:01:43:80:00:00:00:0a\"}";
        for line in [
            "# TYPE orbivisor_node_fc_link_failures_total counter".to_string(),
            format!("orbivisor_node_fc_link_failures_total{labels} 3"),
            format!("orbivisor_node_fc_port_up{labels} 1"),
        ] {
            assert!(text.lines().any(|l| l == line), "{line}\n{text}");
        }
        assert!(!text.contains("fc_crc_errors"), "{text}");
    }

    /// 계획 93(설계 §13): 전원 관리 설정이 있는 노드의 대기 여부(대기·깨우기 실패면 1) — 꺼진 노드는 스스로 내지 못하므로
    /// 리더가 낸다. 없으면 줄이 없다.
    #[test]
    fn renders_standby_lines() {
        let plain = render(&Snapshot {
            node: "node1".into(),
            ..Snapshot::default()
        });
        assert!(!plain.contains("standby"), "{plain}");
        let text = render(&Snapshot {
            node: "node1".into(),
            standby: vec![("node2".into(), true), ("node3".into(), false)],
            pdus: vec![("rack1-a".into(), true, 24)],
            mirrors: vec![("ids".into(), 1500, 7)],
            pdu_energy: vec![("node2".into(), 1.5)],
            ..Snapshot::default()
        });
        for line in [
            "# TYPE orbivisor_node_standby gauge",
            "orbivisor_node_standby{node=\"node2\"} 1",
            "orbivisor_node_standby{node=\"node3\"} 0",
            "orbivisor_pdu_up{pdu=\"rack1-a\"} 1",
            "orbivisor_pdu_outlets{pdu=\"rack1-a\"} 24",
            "orbivisor_port_mirror_sent_bytes_total{node=\"node1\",mirror=\"ids\"} 1500",
            "orbivisor_port_mirror_dropped_packets_total{node=\"node1\",mirror=\"ids\"} 7",
            "# TYPE orbivisor_pdu_node_energy_kwh_total counter",
            "orbivisor_pdu_node_energy_kwh_total{node=\"node2\"} 1.5",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}\n{text}");
        }
    }

    /// 계획 96: Orbivisor 에이전트가 알린 게스트 지표만 줄이 생긴다(없으면 출력 그대로).
    #[test]
    fn renders_guest_lines() {
        let plain = render(&Snapshot {
            node: "node1".into(),
            ..Snapshot::default()
        });
        assert!(!plain.contains("guest"), "{plain}");
        let vm = Uuid::from_u128(1);
        let out = render(&Snapshot {
            node: "node1".into(),
            guest_metrics: vec![(
                vm,
                orbivisor_types::guest::GuestMetrics {
                    cpu_percent: Some(25),
                    cpus: 2,
                    mem_total: 4096,
                    mem_available: 1024,
                    ..Default::default()
                },
            )],
            ..Snapshot::default()
        });
        assert!(
            out.contains(&format!(
                "orbivisor_vm_guest_memory_available_bytes{{vm_id=\"{vm}\"}} 1024\n"
            )),
            "{out}"
        );
        assert!(out.contains(&format!(
            "orbivisor_vm_guest_memory_total_bytes{{vm_id=\"{vm}\"}} 4096\n"
        )));
        assert!(out.contains(&format!(
            "orbivisor_vm_guest_cpu_ratio{{vm_id=\"{vm}\"}} 0.25\n"
        )));
    }

    /// 계획 94-6: GPU 줄(노드 GPU·Xid·ECC 누적·붙은 VM·VM GPU·풀 자리)과 GPU W를 더한 노드 전력 원천(`rapl+gpu`). GPU가 없으면
    /// `gpu`가 든 줄이 없다(위 고정물이 그대로다).
    #[test]
    fn renders_gpu_lines() {
        use orbivisor_types::metrics::{GpuMetricSource, XidCount};
        let plain = render(&Snapshot {
            node: "node1".into(),
            sample: Some(node_sample()),
            vms: vec![(Uuid::from_u128(1), "web".into(), Some(vm_sample()))],
            ..Snapshot::default()
        });
        assert!(!plain.contains("gpu"), "{plain}");
        let vm = Uuid::from_u128(1);
        let mut sample = node_sample();
        sample.power_w = Some(562.5);
        sample.power_gpu_w = Some(250.0);
        sample.power_source = Some(orbivisor_types::power::PowerSource::Rapl);
        let gpu = GpuSample {
            address: "0000:41:00.0".into(),
            util: Some(80.0),
            fb_used_mib: Some(1),
            fb_total_mib: Some(2),
            temp_c: Some(70.0),
            power_w: Some(250.0),
            ecc_corrected: Some(3),
            ecc_uncorrected: Some(0),
            xids: vec![XidCount {
                xid: 79,
                count: 2,
                last_t: 1,
            }],
            ..Default::default()
        };
        let vm_gpu = VmGpuSample {
            address: "0000:41:00.0".into(),
            source: GpuMetricSource::Guest,
            util: Some(50.0),
            fb_used_mib: Some(1),
            ..Default::default()
        };
        let text = render(&Snapshot {
            node: "node1".into(),
            sample: Some(sample),
            vms: vec![(vm, "web".into(), Some(vm_sample()))],
            gpus: vec![(gpu, "NVIDIA L40S".into(), "pt".into())],
            gpu_assigned: vec![("0000:41:00.0".into(), vm)],
            vm_gpus: vec![(vm, "pt".into(), String::new(), vm_gpu)],
            gpu_pools: vec![("pt".into(), String::new(), 4, 1)],
            ..Snapshot::default()
        });
        let id = "00000000-0000-0000-0000-000000000001";
        let gpu = r#"node="node1",gpu="0000:41:00.0",model="NVIDIA L40S",pool="pt""#;
        for line in [
            "orbivisor_node_power_watts{node=\"node1\",source=\"rapl+gpu\"} 562.5".to_string(),
            "# TYPE orbivisor_gpu_utilization_ratio gauge".into(),
            format!("orbivisor_gpu_utilization_ratio{{{gpu}}} 0.8"),
            format!("orbivisor_gpu_memory_used_bytes{{{gpu}}} 1048576"),
            format!("orbivisor_gpu_memory_total_bytes{{{gpu}}} 2097152"),
            format!("orbivisor_gpu_temperature_celsius{{{gpu}}} 70"),
            format!("orbivisor_gpu_power_watts{{{gpu}}} 250"),
            "# TYPE orbivisor_gpu_ecc_errors_total counter".into(),
            format!("orbivisor_gpu_ecc_errors_total{{{gpu},kind=\"corrected\"}} 3"),
            format!("orbivisor_gpu_ecc_errors_total{{{gpu},kind=\"uncorrected\"}} 0"),
            "# TYPE orbivisor_gpu_xid_errors_total counter".into(),
            format!("orbivisor_gpu_xid_errors_total{{{gpu},xid=\"79\"}} 2"),
            format!(
                "orbivisor_gpu_assigned{{node=\"node1\",gpu=\"0000:41:00.0\",vm_id=\"{id}\"}} 1"
            ),
            format!(
                "orbivisor_vm_gpu_utilization_ratio{{vm_id=\"{id}\",gpu=\"0000:41:00.0\",pool=\"pt\",profile=\"\"}} 0.5"
            ),
            format!(
                "orbivisor_vm_gpu_memory_used_bytes{{vm_id=\"{id}\",gpu=\"0000:41:00.0\",pool=\"pt\",profile=\"\"}} 1048576"
            ),
            "orbivisor_gpu_pool_capacity{pool=\"pt\",profile=\"\"} 4".into(),
            "orbivisor_gpu_pool_used{pool=\"pt\",profile=\"\"} 1".into(),
        ] {
            assert!(text.lines().any(|l| l == line), "{line}\n{text}");
        }
    }

    /// 만료 뒤 동시에 온 긁기는 한 번만 만들고 그 답을 함께 쓴다. TTL이 지나면 다시 만든다. 실패는 캐시하지 않는다
    /// (리뷰 2 #10).
    #[tokio::test]
    async fn concurrent_scrapes_render_once_per_ttl() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cache = PrometheusCache::default();
        let renders = AtomicUsize::new(0);
        let render = || async {
            renders.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok::<Arc<str>, ()>("text".into())
        };
        let now = Instant::now();
        let (a, b, c) = tokio::join!(
            cache.get_or_render(now, render),
            cache.get_or_render(now, render),
            cache.get_or_render(now + Duration::from_secs(1), render),
        );
        assert_eq!(
            (&*a.unwrap(), &*b.unwrap(), &*c.unwrap()),
            ("text", "text", "text")
        );
        assert_eq!(renders.load(Ordering::SeqCst), 1);
        let later = now + PROMETHEUS_CACHE_TTL;
        assert!(
            cache
                .get_or_render(later, || async { Err::<Arc<str>, _>(()) })
                .await
                .is_err()
        );
        cache.get_or_render(later, render).await.unwrap();
        assert_eq!(renders.load(Ordering::SeqCst), 2);
    }
}
