//! 지표를 watch 연결에 싣기(계획 100-3, 설계 §5). 브라우저가 `metrics=true`로 연 watch 연결에
//! `{"type":"metrics-subscribe","targets":[…]}`를 보내면 [`MetricsRouter`]가 연결들의 구독을 노드별로 합쳐 노드마다 흐름
//! **하나**를 연다: 이 노드는 저장소 방송을 바로, 다른 노드는 `StreamMetrics`, 그 기능을 알리지 않는 노드(옛 노드)나 밀어 주지
//! 않는 소스는 [`POLL`]마다 `ReadMetrics`로 묻는다. 받은 표본은 대상마다 `{"type":"metrics",…}` 하나로 구독한 연결에 나눠 준다.
//!
//! VM은 도는 노드(`status.node`)에서 잰다. 연결이 [`REFRESH`]마다 [`Subscription::refresh`]를 부르면 VM 자리를 다시 보아
//! 옮긴 VM을 새 노드 흐름으로 옮긴다. 연결마다 버퍼는 틱 [`CONN_BUFFER`]개, 넘치면 그 틱은 버리고 `metrics-gap`을 알린다
//! (브라우저가 그 대상을 한 번 다시 읽는다). 지표 때문에 watch 연결을 닫지 않는다.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{MetricsTick, StreamMetricsRequest};
use orbivisor_types::metrics::{
    MetricField, MetricsQuery, MetricsScope, NODE_FIELDS, POWER_FIELDS, VM_FIELDS,
};
use orbivisor_types::node::{METRICS_STREAM, Node, NodeSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use uuid::Uuid;

use crate::auth::Principal;
use crate::metrics::{NodeRead, read_node};
use crate::state::AppState;

/// 연결마다 구독할 수 있는 대상 수(차트 화면 한 장에 넉넉하다)
pub(crate) const MAX_TARGETS: usize = 64;
/// 연결마다 쌓아 두는 틱 수
const CONN_BUFFER: usize = 8;
/// 밀어 주지 않는 노드에 묻는 간격(노드가 재는 간격과 같다)
const POLL: Duration = Duration::from_secs(5);
/// VM 자리를 다시 보는 간격
pub(crate) const REFRESH: Duration = Duration::from_secs(5);
/// 흐름이 끊긴 뒤 다시 여는 기다림의 처음과 끝
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// 다른 노드의 흐름을 여는 시간 제한
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// 지표 대상 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    pub kind: TargetKind,
    pub id: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TargetKind {
    Node,
    Vm,
}

/// watch 연결로 들어오는 메시지
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Incoming {
    /// 지금 구독을 이것으로 바꾼다(빈 목록은 끊기).
    MetricsSubscribe { targets: Vec<Target> },
}

/// 받지 못하는 대상과 그 까닭(`forbidden`: 없거나 읽을 수 없다, `limit`: [`MAX_TARGETS`]를 넘었다)
pub(crate) type Denied = Vec<(&'static str, Vec<Target>)>;

/// API 노드 하나의 구독 합치기
#[derive(Default)]
pub struct MetricsRouter {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    conns: HashMap<u64, Conn>,
    /// 노드마다 여는 흐름(바라는 것을 보내는 쪽 — 떨구면 흐름 작업이 끝난다)
    feeds: HashMap<Uuid, watch::Sender<StreamMetricsRequest>>,
    /// 마지막으로 VM 자리를 다시 본 때
    refreshed: Option<Instant>,
}

struct Conn {
    nodes: BTreeSet<Uuid>,
    vms: BTreeSet<Uuid>,
    tx: mpsc::Sender<Vec<Arc<str>>>,
    gap: Arc<AtomicBool>,
}

/// watch 연결 하나의 구독. 떨구면 구독이 빠진다.
pub(crate) struct Subscription {
    router: Arc<MetricsRouter>,
    id: u64,
    pub rx: mpsc::Receiver<Vec<Arc<str>>>,
    gap: Arc<AtomicBool>,
    targets: bool,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut inner = self.router.inner.lock().unwrap();
        inner.conns.remove(&self.id);
        if inner
            .conns
            .values()
            .all(|c| c.nodes.is_empty() && c.vms.is_empty())
        {
            inner.feeds.clear();
        }
    }
}

impl MetricsRouter {
    /// 빈 구독을 하나 연다.
    pub(crate) fn open(self: &Arc<Self>) -> Subscription {
        let (tx, rx) = mpsc::channel(CONN_BUFFER);
        let gap = Arc::new(AtomicBool::new(false));
        let mut inner = self.inner.lock().unwrap();
        let id = inner.next;
        inner.next += 1;
        inner.conns.insert(
            id,
            Conn {
                nodes: BTreeSet::new(),
                vms: BTreeSet::new(),
                tx,
                gap: gap.clone(),
            },
        );
        Subscription {
            router: self.clone(),
            id,
            rx,
            gap,
            targets: false,
        }
    }

    /// 구독들을 노드별로 합쳐 흐름을 열고 바꾸고 닫는다.
    fn rebalance(&self, state: &Arc<AppState>) {
        let placed: HashMap<Uuid, Uuid> = (state.cluster.list::<VmSpec>())
            .map(|(_, vms)| vms)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|vm: Vm| Some((vm.id, vm.status.node?)))
            .collect();
        let mut inner = self.inner.lock().unwrap();
        inner.refreshed = Some(Instant::now());
        let mut want: BTreeMap<Uuid, StreamMetricsRequest> = BTreeMap::new();
        for conn in inner.conns.values() {
            for node in &conn.nodes {
                want.entry(*node).or_default().node = true;
            }
            for vm in &conn.vms {
                if let Some(node) = placed.get(vm) {
                    let req = want.entry(*node).or_default();
                    if !req.vms.contains(vm) {
                        req.vms.push(*vm);
                    }
                }
            }
        }
        inner.feeds.retain(|node, _| want.contains_key(node));
        for (node, mut req) in want {
            req.vms.sort();
            match inner.feeds.get(&node) {
                Some(feed) => {
                    feed.send_if_modified(|old| {
                        let changed = *old != req;
                        *old = req;
                        changed
                    });
                }
                None => {
                    let (tx, rx) = watch::channel(req);
                    tokio::spawn(feed(state.clone(), node, rx));
                    inner.feeds.insert(node, tx);
                }
            }
        }
    }

    /// 노드 `node`의 틱을 구독한 연결들에 나눠 준다. 버퍼가 찬 연결은 그 틱을 버리고 틈을 적는다.
    fn dispatch(&self, node: Uuid, tick: &MetricsTick) {
        let message = |kind: TargetKind,
                       id: Uuid,
                       sample: serde_json::Value,
                       values: serde_json::Map<String, serde_json::Value>|
         -> Arc<str> {
            serde_json::json!({
                "type": "metrics",
                "kind": kind,
                "id": id,
                "at": tick.at,
                "sample": sample,
                "values": values,
            })
            .to_string()
            .into()
        };
        let node_msg = tick.node.as_ref().and_then(|s| {
            let mut values = columns(&NODE_FIELDS, &s.values());
            values.extend(columns(
                &POWER_FIELDS,
                &s.power_values().unwrap_or_default(),
            ));
            Some(message(
                TargetKind::Node,
                node,
                serde_json::to_value(s).ok()?,
                values,
            ))
        });
        let vm_msgs: Vec<(Uuid, Arc<str>)> = (tick.vms.iter())
            .filter_map(|(id, s)| {
                let values = columns(&VM_FIELDS, &s.values());
                Some((
                    *id,
                    message(TargetKind::Vm, *id, serde_json::to_value(s).ok()?, values),
                ))
            })
            .collect();
        let inner = self.inner.lock().unwrap();
        for conn in inner.conns.values() {
            let mut batch = Vec::new();
            if let Some(msg) = &node_msg
                && conn.nodes.contains(&node)
            {
                batch.push(msg.clone());
            }
            for (id, msg) in &vm_msgs {
                if conn.vms.contains(id) {
                    batch.push(msg.clone());
                }
            }
            if !batch.is_empty()
                && let Err(mpsc::error::TrySendError::Full(_)) = conn.tx.try_send(batch)
            {
                conn.gap.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl Subscription {
    /// 구독을 `targets`로 바꾼다. 없거나 읽을 수 없는 대상과 [`MAX_TARGETS`]를 넘은 대상은 빼고 돌려준다. 노드는
    /// `GET /nodes/{key}/metrics`, VM은 `GET /vms/{key}/metrics`와 같은 권한(읽기)이다.
    pub(crate) fn set(
        &mut self,
        state: &Arc<AppState>,
        principal: &Principal,
        targets: Vec<Target>,
    ) -> Denied {
        let mut unique = Vec::new();
        for t in targets {
            if !unique.contains(&t) {
                unique.push(t);
            }
        }
        let over = unique.split_off(unique.len().min(MAX_TARGETS));
        let readable = |kind: TargetKind| -> BTreeSet<Uuid> {
            let ids = match kind {
                TargetKind::Node => (state.cluster.list::<NodeSpec>())
                    .map(|(_, nodes)| state.authz.filter(principal, nodes))
                    .ok()
                    .and_then(Result::ok)
                    .map(|nodes: Vec<Node>| nodes.into_iter().map(|n| n.id).collect()),
                TargetKind::Vm => (state.cluster.list::<VmSpec>())
                    .map(|(_, vms)| state.authz.filter(principal, vms))
                    .ok()
                    .and_then(Result::ok)
                    .map(|vms: Vec<Vm>| vms.into_iter().map(|v| v.id).collect()),
            };
            ids.unwrap_or_default()
        };
        let (nodes, vms) = (readable(TargetKind::Node), readable(TargetKind::Vm));
        let mut forbidden = Vec::new();
        let (mut want_nodes, mut want_vms) = (BTreeSet::new(), BTreeSet::new());
        for t in unique {
            match t.kind {
                TargetKind::Node if nodes.contains(&t.id) => {
                    want_nodes.insert(t.id);
                }
                TargetKind::Vm if vms.contains(&t.id) => {
                    want_vms.insert(t.id);
                }
                _ => forbidden.push(t),
            }
        }
        self.targets = !want_nodes.is_empty() || !want_vms.is_empty();
        {
            let mut inner = self.router.inner.lock().unwrap();
            if let Some(conn) = inner.conns.get_mut(&self.id) {
                conn.nodes = want_nodes;
                conn.vms = want_vms;
            }
        }
        self.router.rebalance(state);
        let mut denied = Vec::new();
        if !forbidden.is_empty() {
            denied.push(("forbidden", forbidden));
        }
        if !over.is_empty() {
            denied.push(("limit", over));
        }
        denied
    }

    /// 구독한 대상이 있는지
    pub(crate) fn active(&self) -> bool {
        self.targets
    }

    /// VM 자리를 다시 본다(연결들이 함께 불러도 [`REFRESH`]에 한 번).
    pub(crate) fn refresh(&self, state: &Arc<AppState>) {
        let due = {
            let inner = self.router.inner.lock().unwrap();
            inner
                .refreshed
                .is_none_or(|at| at.elapsed() >= REFRESH - Duration::from_millis(100))
        };
        if due {
            self.router.rebalance(state);
        }
    }

    /// 버퍼가 넘쳐 틱을 버린 적이 있으면 참(한 번 알리고 지운다)
    pub(crate) fn take_gap(&self) -> bool {
        self.gap.swap(false, Ordering::Relaxed)
    }
}

/// 기록 칸 이름 → 값(차트가 1시간 기록 열 끝에 그대로 더한다 — 기록 파일의 5초 칸과 같은 값)
fn columns(
    fields: &[MetricField],
    values: &[Option<f32>],
) -> serde_json::Map<String, serde_json::Value> {
    (fields.iter().zip(values))
        .map(|(f, v)| (f.as_str().to_string(), serde_json::json!(v)))
        .collect()
}

/// 노드 하나의 흐름을 연 결과
enum Opened {
    Stream(BoxStream<'static, MetricsTick>),
    /// 밀어 주지 않는 노드: 묻는다.
    Poll,
    /// 열지 못했다(닿지 않음): 기다렸다 다시
    Failed,
}

/// 노드 `node`의 흐름 하나. 바라는 것(`want`)이 바뀌면 다시 열고, 보내는 쪽이 떨어지면 끝난다.
async fn feed(state: Arc<AppState>, node: Uuid, mut want: watch::Receiver<StreamMetricsRequest>) {
    let mut backoff = BACKOFF_MIN;
    loop {
        let req = want.borrow_and_update().clone();
        let opened = tokio::select! {
            opened = open(&state, node, req.clone()) => opened,
            changed = want.changed() => {
                if changed.is_err() { return; }
                continue;
            }
        };
        let ended = match opened {
            Opened::Stream(mut ticks) => {
                backoff = BACKOFF_MIN;
                loop {
                    tokio::select! {
                        tick = ticks.next() => match tick {
                            Some(tick) => state.metrics_router.dispatch(node, &tick),
                            None => break true,
                        },
                        changed = want.changed() => {
                            if changed.is_err() { return; }
                            break false;
                        }
                    }
                }
            }
            Opened::Poll => {
                backoff = BACKOFF_MIN;
                let mut poll = Poller::default();
                let mut every = tokio::time::interval(POLL);
                loop {
                    tokio::select! {
                        _ = every.tick() => {
                            for tick in poll.read(&state, node, &req).await {
                                state.metrics_router.dispatch(node, &tick);
                            }
                        }
                        changed = want.changed() => {
                            if changed.is_err() { return; }
                            break false;
                        }
                    }
                }
            }
            Opened::Failed => true,
        };
        if ended {
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                changed = want.changed() => {
                    if changed.is_err() { return; }
                }
            }
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }
}

/// 노드의 흐름을 연다.
async fn open(state: &Arc<AppState>, node: Uuid, req: StreamMetricsRequest) -> Opened {
    if node == state.node {
        return match state.metrics.as_ref().map(|m| m.subscribe()) {
            Some(Some(ticks)) => Opened::Stream(local(ticks, req)),
            Some(None) => Opened::Poll,
            None => Opened::Failed,
        };
    }
    let streams = (state.cluster.get::<NodeSpec>(node))
        .ok()
        .flatten()
        .is_some_and(|n| n.status.features.iter().any(|f| f == METRICS_STREAM));
    if !streams {
        return Opened::Poll;
    }
    let (Some(peers), Some(addr)) = (&state.peers, address(state, node)) else {
        return Opened::Failed;
    };
    match peers
        .stream_metrics(NodeId(node), &addr, req, OPEN_TIMEOUT)
        .await
    {
        Ok(Some(ticks)) => Opened::Stream(ticks),
        Ok(None) => Opened::Poll,
        Err(_) => Opened::Failed,
    }
}

/// 이 노드 저장소의 방송을 바라는 것만 남겨 흐름으로(뒤처지면 놓친 틱은 건너뛴다)
fn local(
    ticks: tokio::sync::broadcast::Receiver<Arc<MetricsTick>>,
    req: StreamMetricsRequest,
) -> BoxStream<'static, MetricsTick> {
    futures_util::stream::unfold(ticks, |mut ticks| async move {
        loop {
            match ticks.recv().await {
                Ok(tick) => return Some((tick, ticks)),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
    .filter_map(move |tick| std::future::ready(tick.select(&req)))
    .boxed()
}

/// 노드의 첫 클러스터 주소
fn address(state: &AppState, node: Uuid) -> Option<String> {
    let members = state.cluster.members();
    (members.voters.iter())
        .chain(&members.learners)
        .chain(&members.observers)
        .find(|(id, _)| id.0 == node)
        .map(|(_, addr)| addr.clone())
}

/// 밀어 주지 않는 노드에 묻기: 대상마다 마지막으로 본 `t` 뒤의 점만 틱으로 만든다. 처음 물을 때는 자리만 잡는다
/// (브라우저는 구독 전에 이미 읽었다).
#[derive(Default)]
struct Poller {
    node: Option<i64>,
    vms: HashMap<Uuid, i64>,
}

impl Poller {
    async fn read(
        &mut self,
        state: &Arc<AppState>,
        node: Uuid,
        req: &StreamMetricsRequest,
    ) -> Vec<MetricsTick> {
        let Some(addr) = address(state, node) else {
            return Vec::new();
        };
        let mut ticks = Vec::new();
        if req.node {
            let since = self.node;
            let query = MetricsQuery {
                scope: MetricsScope::Nodes,
                since,
            };
            if let NodeRead::Reply(reply) = read_node(state, NodeId(node), &addr, query).await {
                for s in reply.node.map(|n| n.samples).unwrap_or_default() {
                    self.node = Some(self.node.map_or(s.t, |t| t.max(s.t)));
                    if since.is_some() {
                        ticks.push(MetricsTick {
                            at: s.t,
                            node: Some(s),
                            vms: Vec::new(),
                        });
                    }
                }
            }
        }
        for vm in &req.vms {
            let since = self.vms.get(vm).copied();
            let query = MetricsQuery {
                scope: MetricsScope::Vm { id: *vm },
                since,
            };
            if let NodeRead::Reply(reply) = read_node(state, NodeId(node), &addr, query).await {
                let samples = (reply.vms.into_iter())
                    .filter(|s| s.vm == *vm)
                    .flat_map(|s| s.samples);
                for s in samples {
                    let last = self.vms.entry(*vm).or_insert(s.t);
                    *last = (*last).max(s.t);
                    if since.is_some() {
                        ticks.push(MetricsTick {
                            at: s.t,
                            node: None,
                            vms: vec![(*vm, s)],
                        });
                    }
                }
            }
        }
        ticks
    }
}
