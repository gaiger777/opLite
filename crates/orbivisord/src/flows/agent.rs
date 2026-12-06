//! 흐름 수집 에이전트(Linux): NFLOG 그룹(설정 `[flows] nflog_group`)에 붙은 받기 스레드와, 받은 기록을 [`Collector`]에 넣고
//! 상대 풀기 표를 Raft 변화에 맞춰 다시 만들며(0.5초 모아) 관측 카운터를 10초마다 읽고 노드 상태를 1분마다 쓰는 작업.
//! 같은 작업이 SDN NIC 기록(`[flows] ovn_log` — `ovn-controller.log`)을 1초마다 꼬리 읽기하고, OVN 기록을 받은 적이 있으면
//! 기록 상한 미터가 버린 수를 1분마다 읽는다.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::firewall::LOG_SNAPLEN;
use orbivisor_driver::nflog::NflogSocket;
use orbivisor_driver::ovn::OvnHost;
use orbivisor_types::floating_ip::FloatingIpSpec;
use orbivisor_types::flow::NodeFlows;
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{FLOW_OBSERVE, NodeSpec};
use orbivisor_types::resource::Kind;
use orbivisor_types::router::RouterSpec;
use orbivisor_types::security_group::SecurityGroupSpec;
use orbivisor_types::vm::VmSpec;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::ovn_log::OvnLogSource;
use super::query::FlowNode;
use super::resolve::{Inputs, Table};
use super::{COUNTERS_EVERY, Collector, STATUS_EVERY, observed_here, parse_counters, unix_ms};
use crate::bootstrap;
use crate::config::Config;

/// Raft가 바뀌면 이만큼 모아 표를 다시 만든다.
const DEBOUNCE: Duration = Duration::from_millis(500);
/// 바뀐 것이 없어도 표를 다시 만드는 간격(노드 주소 등 구독하지 않는 종류)
const REBUILD_EVERY: Duration = Duration::from_secs(60);
/// OVN 로그를 꼬리 읽기하는 간격(되풀이 셈의 지난 창도 이때 버린다)
const OVN_LOG_EVERY: Duration = Duration::from_secs(1);
/// 닫힌 분 칸을 보관(`flows.redb`)에 더하는 간격
const FLUSH_EVERY: Duration = Duration::from_secs(60);
/// 받기 스레드 → 작업 사이에 쌓아 둘 데이터그램 수(넘치면 버리고 `overloaded` — 놓친 수는 카운터가 센다)
const QUEUE: usize = 4096;

/// 흐름 수집 에이전트
pub struct FlowAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    stop: Arc<AtomicBool>,
    reader: std::thread::JoinHandle<()>,
    /// 분 칸과 보관(멈출 때 남은 분을 보관에 쓴다)
    node: Arc<FlowNode>,
}

impl FlowAgent {
    /// 위트니스가 아니고 방화벽(nftables)이 있는 노드에서 띄운다. NFLOG에 붙지 못하면(권한·모듈) 경고하고 없음. `ovn`은
    /// 기록 상한 미터를 읽는 chassis 단계(SDN 에이전트와 같은 것), `node`는 분 칸을 쓰고 1분마다 보관에 더할 곳(계획 89-5).
    pub fn spawn(
        cluster: Arc<Cluster>,
        config: &Config,
        tag: String,
        ovn: Arc<OvnHost>,
        node: Arc<FlowNode>,
    ) -> Option<Self> {
        let group = config.flows.nflog_group;
        let socket = match NflogSocket::bind(group, LOG_SNAPLEN) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, group, "cannot bind the NFLOG group; flow collection is off on this node");
                return None;
            }
        };
        let (tx, rx) = mpsc::channel::<(Vec<u8>, i64)>(QUEUE);
        let stop = Arc::new(AtomicBool::new(false));
        let overflow = Arc::new(AtomicBool::new(false));
        let reader = {
            let stop = stop.clone();
            let overflow = overflow.clone();
            std::thread::Builder::new()
                .name("flow-nflog".into())
                .spawn(move || read_loop(&socket, &tx, &stop, &overflow))
                .ok()?
        };
        let collector = Collector {
            aggregator: node.aggregator.clone(),
            ..Collector::default()
        };
        node.set_collecting(true);
        let (shutdown, shutdown_rx) = oneshot::channel();
        let source = OvnLogSource::new(&config.flows.ovn_log);
        let task = tokio::spawn(run(
            cluster,
            tag,
            collector,
            Ovn { source, host: ovn },
            node.clone(),
            rx,
            overflow,
            shutdown_rx,
        ));
        Some(Self {
            shutdown,
            task,
            stop,
            reader,
            node,
        })
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
        self.stop.store(true, Ordering::SeqCst);
        let reader = self.reader;
        let _ = tokio::task::spawn_blocking(move || reader.join()).await;
        // 남은 분(열린 분까지)을 보관에 쓴다 — 다시 시작하면 메모리의 분 칸은 없다.
        self.node.set_collecting(false);
        let node = self.node;
        let flushed = tokio::task::spawn_blocking(move || node.flush(unix_ms(), true)).await;
        if let Ok(Err(e)) = flushed {
            tracing::warn!(
                error = format!("{e:#}"),
                "cannot write the last flow minutes"
            );
        }
    }
}

/// 받기 스레드: 데이터그램을 받는 대로 작업에 넘긴다. 받기 버퍼가 넘쳤거나(`ENOBUFS`) 줄이 가득하면 `overflow`.
fn read_loop(
    socket: &NflogSocket,
    tx: &mpsc::Sender<(Vec<u8>, i64)>,
    stop: &AtomicBool,
    overflow: &AtomicBool,
) {
    let mut buf = vec![0u8; 256 * 1024];
    let mut warned = false;
    while !stop.load(Ordering::Relaxed) && !tx.is_closed() {
        match socket.recv(&mut buf) {
            Ok(n) => {
                if tx.try_send((buf[..n].to_vec(), unix_ms())).is_err() {
                    overflow.store(true, Ordering::Relaxed);
                }
            }
            Err(e) if e.raw_os_error() == Some(libc::ENOBUFS) => {
                overflow.store(true, Ordering::Relaxed);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(e) => {
                if !warned {
                    tracing::warn!(error = %e, "cannot read NFLOG messages");
                    warned = true;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

/// 장치 번호 → 이름(`if_indextoname`)
fn ifname(index: u32) -> Option<String> {
    let mut buf = [0u8; libc::IF_NAMESIZE];
    // SAFETY: buf는 IF_NAMESIZE 바이트 — if_indextoname이 요구하는 크기
    let p = unsafe { libc::if_indextoname(index, buf.as_mut_ptr().cast()) };
    if p.is_null() {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).into_owned())
}

/// SDN NIC 기록 출처와 미터를 읽을 chassis 단계
struct Ovn {
    source: OvnLogSource,
    host: Arc<OvnHost>,
}

#[allow(clippy::too_many_arguments)]
async fn run(
    cluster: Arc<Cluster>,
    tag: String,
    mut collector: Collector,
    mut ovn: Ovn,
    node: Arc<FlowNode>,
    mut rx: mpsc::Receiver<(Vec<u8>, i64)>,
    overflow: Arc<AtomicBool>,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut counters = tokio::time::interval(COUNTERS_EVERY);
    let mut status = tokio::time::interval(STATUS_EVERY);
    let mut refresh = tokio::time::interval(REBUILD_EVERY);
    let mut ovn_log = tokio::time::interval(OVN_LOG_EVERY);
    let mut meter = tokio::time::interval(STATUS_EVERY);
    let mut flush = tokio::time::interval(FLUSH_EVERY);
    for t in [
        &mut flush,
        &mut counters,
        &mut status,
        &mut refresh,
        &mut ovn_log,
        &mut meter,
    ] {
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    }
    // 첫 상태는 1분 뒤에(그 사이 기록으로 셈)
    status.reset();
    let mut watch: Option<Watch> = None;
    let mut rebuild_at: Option<Instant> = None;
    let mut here = BTreeSet::new();
    let meter_name = orbivisor_api::ovn_sync::acl::meter_name(&tag);
    let mut ovn_warned = false;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            got = rx.recv() => {
                let Some((buf, at_ms)) = got else { return };
                collector.datagram(&buf, at_ms, &mut ifname);
            }
            _ = refresh.tick() => rebuild_at = Some(Instant::now()),
            () = changed(&mut watch) => {
                rebuild_at.get_or_insert(Instant::now() + DEBOUNCE);
            }
            () = until(rebuild_at) => {
                rebuild_at = None;
                // 이번에 읽을 목록 뒤의 변경을 놓치지 않게 먼저 구독한다.
                if watch.is_none() {
                    watch = cluster
                        .list::<VmSpec>()
                        .ok()
                        .and_then(|(revision, _)| cluster.watch(revision).ok());
                }
                match rebuild(&cluster) {
                    Ok((table, taps)) => {
                        collector.set_table(Arc::new(table));
                        here = taps;
                    }
                    Err(e) => tracing::warn!(error = %e, "cannot read cluster state for flow collection"),
                }
            }
            _ = counters.tick() => {
                if overflow.swap(false, Ordering::Relaxed) {
                    collector.overflowed();
                }
                if !here.is_empty()
                    && let Some(c) = read_counters(&tag).await
                {
                    collector.counters(c, unix_ms());
                }
            }
            _ = ovn_log.tick() => {
                match collector.ovn_log(&mut ovn.source) {
                    Ok(()) => ovn_warned = false,
                    Err(e) => {
                        if !ovn_warned {
                            tracing::warn!(error = %e, "cannot read the OVN ACL log");
                            ovn_warned = true;
                        }
                    }
                }
                collector.prune(unix_ms());
            }
            _ = meter.tick(), if collector.ovn_seen() => {
                match ovn.host.meter_drops(&meter_name).await {
                    Ok(total) => collector.meter_drops(total, unix_ms()),
                    Err(e) => tracing::debug!(error = %e, "cannot read the OVN flow log meter"),
                }
            }
            _ = status.tick() => {
                let flows = collector.status(unix_ms(), !here.is_empty());
                write_status(&cluster, flows).await;
            }
            _ = flush.tick() => store(&cluster, &node).await,
        }
    }
}

/// 닫힌 분을 보관에 더하고(1분마다) 하루 한 번 보존 정리(지운 VM의 줄도)를 한다. 파일을 쓰므로 막혀도 되는 실행기에서.
async fn store(cluster: &Cluster, node: &Arc<FlowNode>) {
    // VM 목록을 읽지 못했거나 비었으면(막 띄운 상태 등) 지운 VM 정리는 건너뛴다 — 모든 기록을 지우지 않게.
    let live: Option<std::collections::HashSet<uuid::Uuid>> = cluster
        .list::<VmSpec>()
        .ok()
        .map(|(_, vms)| vms.into_iter().map(|v| v.id).collect())
        .filter(|live: &std::collections::HashSet<_>| !live.is_empty());
    let node = node.clone();
    let done = tokio::task::spawn_blocking(move || {
        let now = unix_ms();
        node.flush(now, false)?;
        node.prune(now, live.as_ref())?;
        anyhow::Ok(())
    })
    .await;
    if let Ok(Err(e)) = done {
        tracing::warn!(error = format!("{e:#}"), "cannot write the flow store");
    }
}

async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// 상대 풀기 표와 이 노드의 관측 tap
fn rebuild(cluster: &Cluster) -> anyhow::Result<(Table, BTreeSet<String>)> {
    let (_, vms) = cluster.list::<VmSpec>()?;
    let (_, networks) = cluster.list::<NetworkSpec>()?;
    let (_, load_balancers) = cluster.list::<LoadBalancerSpec>()?;
    let (_, floating_ips) = cluster.list::<FloatingIpSpec>()?;
    let (_, routers) = cluster.list::<RouterSpec>()?;
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let (_, groups) = cluster.list::<SecurityGroupSpec>()?;
    let observed = crate::firewall::observed(cluster, &vms, &groups, &networks)?;
    let table = Table::build(Inputs {
        vms: &vms,
        networks: &networks,
        load_balancers: &load_balancers,
        floating_ips: &floating_ips,
        routers: &routers,
        nodes: &nodes,
    });
    Ok((table, observed_here(&observed, &vms, cluster.id().0)))
}

/// 표에 드는 리소스가 바뀔 때까지 기다린다(노드는 상태 쓰기가 잦아 주기 다시 만들기에 맡긴다). 구독이 끊기면 버리고
/// 돌아간다.
async fn changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    loop {
        match w.next().await {
            Ok(WatchEvent::Put { kind, .. } | WatchEvent::Deleted { kind, .. })
                if matches!(
                    kind,
                    Kind::Vm
                        | Kind::Network
                        | Kind::LoadBalancer
                        | Kind::FloatingIp
                        | Kind::Router
                        | Kind::SecurityGroup
                        | Kind::FlowWatch
                        | Kind::Folder
                ) =>
            {
                return;
            }
            Ok(WatchEvent::Reset { .. }) | Err(_) => {
                *watch = None;
                return;
            }
            Ok(_) => {}
        }
    }
}

/// 이 클러스터 테이블의 관측 카운터(`nft -j list counters`). 테이블이 없거나 읽지 못하면 없음.
async fn read_counters(tag: &str) -> Option<std::collections::HashMap<String, u64>> {
    let table = format!("opl_{tag}");
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("nft")
            .args(["-j", "list", "counters", "table", "bridge", &table])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_counters(&String::from_utf8_lossy(&out.stdout)))
}

/// 노드 상태 `flows`를 바뀌었을 때만 쓴다(모든 노드가 `flow-observe`를 알 때만).
async fn write_status(cluster: &Cluster, flows: Option<NodeFlows>) {
    let me = cluster.id().0;
    let stored = match cluster.get::<NodeSpec>(me) {
        Ok(Some(node)) => node.status.flows,
        _ => return,
    };
    if stored == flows || !ready(cluster) {
        return;
    }
    let written = bootstrap::update_node_status(cluster, |status| {
        if status.flows == flows {
            return false;
        }
        status.flows = flows.clone();
        true
    })
    .await;
    if let Err(e) = written {
        tracing::warn!(
            error = format!("{e:#}"),
            "cannot record the flow collector status"
        );
    }
}

/// `flow-observe`를 모르는 노드가 없다(옛 노드가 섞였으면 쓰지 않는다).
fn ready(cluster: &Cluster) -> bool {
    orbivisor_api::cluster::missing_feature(cluster, FLOW_OBSERVE).is_ok_and(|old| old.is_empty())
}
