//! 부하 분산기의 프록시 VM을 만들고 바꾸고 지운다(계획 178-2, 설계 §7.4). 리더가 [자동 확장](crate::lb_autoscale)과 같은 고리에서
//! 한다: 할 일을 부하 분산기 상태(`status.proxy`)에 먼저 적고 다음 고리에서 하므로 리더가 바뀌어도 이어 간다.
//!
//! 프록시에는 잃을 상태가 없다. 고치거나 옮기지 않고, 새것이 준비된 뒤 옛것을 뗀다. 지우는 것은 상태에 적힌 VM과, 부하 분산기가 없어져
//! 남은 프록시([`VmSpec::appliance`]는 이 고리만 적는다)뿐이다.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use orbivisor_cluster::Cluster;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::lb_proxy::{
    LbProxy, LbProxyState, LbProxyVm, MAX_PROXIES, PROXY_LABEL, ProxyPhase,
};
use orbivisor_types::load_balancer::{LoadBalancer, LoadBalancerSpec, LoadBalancerStatus};
use orbivisor_types::node::{LB_PROXY, Node, NodeSpec};
use orbivisor_types::task::TaskOp;
use orbivisor_types::vm::{Arch, MacAddr, Vm, VmPhase, VmSpec};
use serde_json::json;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::dr::scheduler::engine;
use crate::error::ApiError;
use crate::lb_autoscale::{backoff, derived_name, may_act, stop_vm};
use crate::placement::{self, Assign};
use crate::resources::lookup;
use crate::scheduler::Inventory;
use crate::state::AppState;
use crate::vms::{Planned, is_stopped};

/// 이만큼 이어서 답이 없으면 새것으로 바꾼다(초).
const LOST: u64 = 60;
/// 이 안에 준비되지 않으면 치운다(초).
const START_LIMIT: u64 = 300;
/// 뗀 뒤 하던 연결이 끝나기를 기다리는 시간(초)
const DRAIN: u64 = 60;
/// 한 노드에 겹친 프록시를 다른 노드로 풀기 전에 두는 시간(초)
const SPREAD_AFTER: u64 = 300;
/// 지우지 못한 것까지 합쳐 부하 분산기 하나가 적어 두는 VM의 상한
const MAX_LISTED: usize = MAX_PROXIES as usize * 3;

/// 프록시 VM은 부하 분산기가 맡는다. 사용자는 옮기기만 할 수 있다(설계 §7.6).
fn managed(name: &str) -> ApiError {
    ApiError::conflict(
        "managed_vm",
        format!("{name:?} is a load balancer proxy; change the load balancer instead"),
    )
}

/// 프록시 VM이면 409 `managed_vm`
pub(crate) fn refuse_managed(vm: &Vm) -> Result<(), ApiError> {
    match vm.spec.appliance {
        Some(_) => Err(managed(&vm.name)),
        None => Ok(()),
    }
}

/// 프록시 VM을 바꾸거나 그 콘솔을 여는 요청이면 409 `managed_vm`. 새 경로도 막히도록 되는 것만 적는다: 읽기와 켜진 채 옮기기.
/// 권한을 본 뒤에 부른다.
pub(crate) fn check_route(
    state: &AppState,
    method: &Method,
    template: &str,
    key: Option<&str>,
) -> Result<(), ApiError> {
    let read = matches!(*method, Method::GET | Method::HEAD);
    let (Some(key), Some(rest)) = (key, template.strip_prefix("/vms/{key}")) else {
        return Ok(());
    };
    if (read && rest != "/console") || rest == "/migrate" {
        return Ok(());
    }
    match lookup::<VmSpec>(&state.cluster, key) {
        Ok(vm) => refuse_managed(&vm),
        // 없는 VM은 핸들러가 답한다.
        Err(_) => Ok(()),
    }
}

/// 프록시 VM에는 이 고리와 노드 비우기가 쓰는 Task만 만든다. 경로를 거치지 않는 길(백업 작업, 일정)도 여기서 막힌다.
pub(crate) fn check_op(cluster: &Cluster, op: &TaskOp, target: Uuid) -> Result<(), ApiError> {
    if matches!(
        op,
        TaskOp::VmStart
            | TaskOp::VmStop
            | TaskOp::VmForceStop
            | TaskOp::VmMigrate { .. }
            | TaskOp::VmMoveCold { .. }
    ) {
        return Ok(());
    }
    match cluster.get::<VmSpec>(target)? {
        Some(vm) => refuse_managed(&vm),
        None => Ok(()),
    }
}

/// 한 번 떠 쓰는 클러스터
struct World {
    /// 프록시 VM만
    proxies: Vec<Vm>,
    nodes: Vec<Node>,
}

impl World {
    fn vm(&self, id: Uuid) -> Option<&Vm> {
        self.proxies.iter().find(|v| v.id == id)
    }

    fn node(&self, vm: &Vm) -> Option<&Node> {
        let id = vm.status.node.or(vm.spec.node)?;
        self.nodes.iter().find(|n| n.id == id)
    }

    fn online(&self, vm: &Vm) -> bool {
        self.node(vm).is_some_and(|n| n.status.online)
    }

    fn healthy(&self, vm: &Vm) -> bool {
        vm.status.phase == VmPhase::Running
            && vm.status.proxy.as_ref().is_some_and(|p| p.ready)
            && self.online(vm)
    }

    /// 지금 설정이나 노드의 이미지와 다르게 켜졌다.
    fn outdated(&self, vm: &Vm, lb: &LoadBalancer, cfg: &LbProxy) -> bool {
        let runs = vm.status.proxy.as_ref().map(|p| p.image.as_str());
        let node = self.node(vm).and_then(|n| n.status.containers.as_ref());
        let ships = (node.and_then(|c| c.isolation.as_ref())).and_then(|i| i.image.as_deref());
        ships.is_some_and(|new| runs.is_some_and(|old| !old.is_empty() && old != new))
            || vm.spec.cpu.vcpus() != u32::from(cfg.vcpus)
            || vm.spec.memory_mib != cfg.memory_mib
            || vm.spec.folder != cfg.folder
            || (vm.spec.nics.first()).is_none_or(|n| n.network != lb.spec.network)
    }
}

/// 한 고리의 일(시험이 직접 부른다)
pub struct ProxyTicker {
    state: Arc<AppState>,
    /// 답이 없는 프록시와, 부하 분산기가 없어진 프록시를 처음 본 때(VM id → 유닉스 초)
    since: HashMap<Uuid, u64>,
}

impl ProxyTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            state,
            since: HashMap::new(),
        }
    }

    /// 리더이고 모든 노드가 `lb-proxy`를 알리면 부하 분산기마다 한 걸음 나아간다. `now`는 유닉스 초.
    pub async fn tick_once(&mut self, now: u64) {
        let state = self.state.clone();
        let cluster = &state.cluster;
        if cluster.members().leader != Some(cluster.id()) || !may_act(cluster, LB_PROXY).await {
            // 보지 못한 동안은 이어진 시간으로 세지 않는다.
            self.since.clear();
            return;
        }
        let read = || -> Result<_, orbivisor_cluster::ClusterError> {
            let lbs = cluster.list::<LoadBalancerSpec>()?.1;
            let mut proxies = cluster.list::<VmSpec>()?.1;
            proxies.retain(|v| v.spec.appliance.is_some());
            let nodes = cluster.list::<NodeSpec>()?.1;
            Ok((lbs, World { proxies, nodes }))
        };
        let (lbs, world) = match read() {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "load balancer proxies: cannot read the cluster");
                self.since.clear();
                return;
            }
        };
        let listed: BTreeSet<Uuid> = lbs
            .iter()
            .filter_map(|l| l.status.proxy.as_ref())
            .flat_map(|s| s.vms.iter().map(|p| p.vm))
            .collect();
        // 이어서 답이 없던 것만 남긴다.
        self.since.retain(|id, _| {
            world
                .vm(*id)
                .is_some_and(|v| !listed.contains(id) || !world.healthy(v))
        });
        for vm in &world.proxies {
            if !listed.contains(&vm.id) || !world.healthy(vm) {
                self.since.entry(vm.id).or_insert(now);
            }
        }
        for lb in &lbs {
            if lb.spec.proxy.is_some() || lb.status.proxy.is_some() {
                self.step(lb, &world, now).await;
            }
        }
        for vm in world.proxies.iter().filter(|v| !listed.contains(&v.id)) {
            let age = self
                .since
                .get(&vm.id)
                .map_or(0, |at| now.saturating_sub(*at));
            if let Err(e) = remove(&state, &world, vm, age, now).await {
                tracing::warn!(vm = %vm.name, error = %e, "cannot remove a proxy without its load balancer");
            }
        }
    }

    async fn step(&self, lb: &LoadBalancer, world: &World, now: u64) {
        let mut run = Run {
            state: &self.state,
            lb,
            world,
            since: &self.since,
            now,
            next: lb.status.proxy.clone().unwrap_or_default(),
            log: Vec::new(),
        };
        // 풀린 문제는 다시 적히지 않는다(실패는 다시 해 볼 때까지 둔다).
        if run.next.failures == 0 {
            run.next.last_error = None;
        }
        run.advance().await;
        match &lb.spec.proxy {
            Some(cfg) => run.decide(cfg),
            None => run.retire_all(),
        }
        let Run { next, log, .. } = run;
        let proxy = (lb.spec.proxy.is_some() || !next.vms.is_empty()).then_some(next);
        if proxy == lb.status.proxy {
            return;
        }
        let status = LoadBalancerStatus {
            proxy,
            ..lb.status.clone()
        };
        let cluster = &self.state.cluster;
        let write = cluster
            .update_status_checked::<LoadBalancerSpec>(lb.id, lb.revision, &status)
            .await;
        if let Err(e) = write {
            tracing::debug!(lb = %lb.name, error = %e, "load balancer proxies: state not stored; trying again");
            return;
        }
        for what in log {
            self.state.audit.record(system_entry(
                "lb.proxy",
                AuditTarget {
                    kind: "load-balancers".into(),
                    key: lb.name.clone(),
                },
                format!("lb proxy {}: {what}", lb.name),
            ));
        }
    }
}

/// 부하 분산기 하나의 한 걸음
struct Run<'a> {
    state: &'a Arc<AppState>,
    lb: &'a LoadBalancer,
    world: &'a World,
    since: &'a HashMap<Uuid, u64>,
    now: u64,
    next: LbProxyState,
    /// 이번에 적은 일(감사로)
    log: Vec<String>,
}

impl Run<'_> {
    /// 하던 단계를 민다.
    async fn advance(&mut self) {
        for mut p in std::mem::take(&mut self.next.vms) {
            if self.push(&mut p).await {
                self.next.vms.push(p);
            }
        }
    }

    fn to(&self, p: &mut LbProxyVm, phase: ProxyPhase) {
        p.phase = phase;
        p.since = self.now;
    }

    /// 실패를 적고 물러난다.
    fn fail(&mut self, why: String) {
        self.next.failures = self.next.failures.saturating_add(1);
        self.next.retry_at = self.now + backoff(self.next.failures);
        self.log.push(why.clone());
        self.next.last_error = Some(why);
    }

    /// 프록시 하나를 민다. 목록에서 빼야 하면 거짓
    async fn push(&mut self, p: &mut LbProxyVm) -> bool {
        let vm = self.world.vm(p.vm);
        let age = self.now.saturating_sub(p.since);
        match (p.phase, vm) {
            (ProxyPhase::Starting, None) => {
                let Some(cfg) = &self.lb.spec.proxy else {
                    return false;
                };
                if self.now < self.next.retry_at {
                    return true;
                }
                match Box::pin(self.create(p, cfg)).await {
                    Ok(name) => {
                        p.since = self.now;
                        self.log.push(format!("created {name}"));
                    }
                    // 쓰기가 시간 안에 끝나지 않았으면 나중에 커밋될 수 있다: 같은 id로 다음 고리에서 다시 본다.
                    Err(e) if !e.status.is_client_error() => {
                        self.next.last_error = Some(e.message);
                    }
                    Err(e) => self.fail(format!("cannot create a proxy: {}", e.message)),
                }
            }
            (ProxyPhase::Starting, Some(vm)) if self.world.healthy(vm) => {
                self.to(p, ProxyPhase::InService);
                self.next.failures = 0;
                self.next.last_error = None;
                self.log.push(format!("{} is ready", vm.name));
            }
            (ProxyPhase::Starting, Some(vm)) if age >= START_LIMIT => {
                let report = vm.status.proxy.as_ref().and_then(|p| p.error.clone());
                let why = vm.status.last_error.clone().or(report);
                let why = why.unwrap_or_else(|| "it did not answer".into());
                self.fail(format!(
                    "{} was not ready in {START_LIMIT} seconds: {why}",
                    vm.name
                ));
                self.to(p, ProxyPhase::Deleting);
            }
            (ProxyPhase::InService | ProxyPhase::Deleting, None) => return false,
            (ProxyPhase::Draining, vm) if vm.is_none() || age >= DRAIN => {
                self.to(p, ProxyPhase::Deleting);
            }
            (ProxyPhase::Deleting, Some(vm)) => {
                if let Err(e) = remove(self.state, self.world, vm, age, self.now).await {
                    self.next.last_error = Some(e);
                }
            }
            _ => {}
        }
        true
    }

    /// `proxy`를 껐다. VIP는 이미 멤버로 바로 간다.
    fn retire_all(&mut self) {
        self.next.serving = false;
        for p in &mut self.next.vms {
            p.phase = match p.phase {
                ProxyPhase::InService => ProxyPhase::Draining,
                ProxyPhase::Starting => ProxyPhase::Deleting,
                _ => continue,
            };
            p.since = self.now;
        }
    }

    /// 모자라면 더하고 남으면 뗀다. 여기서는 상태만 바꾼다.
    fn decide(&mut self, cfg: &LbProxy) {
        let need = usize::from(cfg.count);
        let crowded = self.crowded();
        // (답이 없음, 바꿔야 함, 오래된 것부터): 앞의 것을 남긴다.
        let mut in_service: Vec<(bool, bool, u64, Uuid)> = (self.next.vms.iter())
            .filter(|p| p.phase == ProxyPhase::InService)
            .filter_map(|p| {
                let vm = self.world.vm(p.vm)?;
                let lost =
                    (self.since.get(&p.vm)).is_some_and(|at| self.now.saturating_sub(*at) >= LOST);
                let stale = self.world.outdated(vm, self.lb, cfg) || crowded == Some(p.vm);
                Some((lost, stale, p.since, p.vm))
            })
            .collect();
        in_service.sort_unstable();
        let healthy = |id: Uuid| self.world.vm(id).is_some_and(|v| self.world.healthy(v));
        if !self.next.serving && in_service.iter().filter(|p| healthy(p.3)).count() >= need {
            self.next.serving = true;
            self.log.push("the VIP now goes through the proxies".into());
        }
        if in_service.len() > need && in_service[..need].iter().all(|p| !p.0) {
            for (_, _, _, id) in in_service.drain(need..) {
                for p in self.next.vms.iter_mut().filter(|p| p.vm == id) {
                    p.phase = ProxyPhase::Draining;
                    p.since = self.now;
                }
                let name = self.world.vm(id).map_or("", |v| &v.name);
                self.log.push(format!("removing {name}"));
            }
        }
        let good = in_service.iter().filter(|p| !p.0 && !p.1).count();
        let starting = |p: &&LbProxyVm| p.phase == ProxyPhase::Starting;
        let starting = self.next.vms.iter().filter(starting).count();
        let missing = need.saturating_sub(good + starting);
        // 이미 일하고 있으면 하나씩 바꾼다.
        let add = match self.next.serving {
            true if starting > 0 => 0,
            true => missing.min(1),
            false => missing,
        };
        if add == 0 || self.now < self.next.retry_at {
            return;
        }
        if self.next.vms.len() + add > MAX_LISTED {
            self.next.last_error = Some(
                "too many old proxies are waiting to be deleted; bring their nodes back or remove the nodes"
                    .into(),
            );
            return;
        }
        for _ in 0..add {
            self.next.vms.push(LbProxyVm {
                vm: Uuid::now_v7(),
                mac: MacAddr::generate(),
                phase: ProxyPhase::Starting,
                since: self.now,
            });
        }
    }

    /// 한 노드에 겹쳐 있는데 이제 다른 노드에 놓을 수 있는 프록시 하나. 노드 비우기나 고장 뒤에 한곳에 모인 채 남지 않게 한다.
    fn crowded(&self) -> Option<Uuid> {
        let settled: Vec<(&LbProxyVm, &Vm)> = (self.next.vms.iter())
            .filter(|p| p.phase == ProxyPhase::InService)
            .filter_map(|p| Some((p, self.world.vm(p.vm)?)))
            .collect();
        let (_, vm) = settled.iter().enumerate().find_map(|(i, (p, vm))| {
            let shares = settled[..i]
                .iter()
                .any(|(_, v)| v.spec.node == vm.spec.node);
            (shares && self.now.saturating_sub(p.since) >= SPREAD_AFTER).then_some((p, vm))
        })?;
        let inv = Inventory::load(&self.state.cluster).ok()?;
        let taken = |n: Uuid| settled.iter().any(|(_, v)| v.spec.node == Some(n));
        let free = placement::candidates(vm, &inv, &Assign::default());
        free.iter().any(|c| !taken(c.node)).then_some(vm.id)
    }

    /// 상태에 적어 둔 id와 MAC으로 VM을 켜진 채 만든다.
    async fn create(&self, p: &LbProxyVm, cfg: &LbProxy) -> Result<String, ApiError> {
        let lb = self.lb;
        // 켤 수 있는 노드가 가장 많은 아키텍처
        let ready = self.world.nodes.iter().filter(|n| {
            let c = n.status.containers.as_ref();
            c.and_then(|c| c.isolation.as_ref())
                .is_some_and(|i| i.ready)
        });
        let archs: Vec<Arch> = ready.filter_map(|n| n.status.arch).collect();
        let most = |a: &&Arch| archs.iter().filter(|b| b == a).count();
        let arch = archs.iter().max_by_key(most).copied();
        let spec = crate::vms::parse_spec(json!({
            "cpu": { "sockets": 1, "cores": cfg.vcpus },
            "memory_mib": cfg.memory_mib,
            "machine": arch.unwrap_or_else(Arch::native).machine(),
            "firmware": "uefi",
            "nics": [{ "network": lb.spec.network, "model": "virtio", "mac": p.mac }],
            "power": "running",
            "folder": cfg.folder,
            "appliance": { "load_balancer": lb.id },
        }))?;
        crate::quota::precheck_vm(&self.state.cluster, None, &spec)?;
        let mut vm = Vm::new(derived_name(&lb.name, "px"), spec);
        vm.id = p.vm;
        vm.labels.insert(PROXY_LABEL.into(), lb.id.to_string());
        let scoring = crate::score::scorer(self.state, true).await;
        let _lock = self.state.vm_lock.lock().await;
        let planned = Planned {
            system: true,
            ..Planned::default()
        };
        crate::vms::prepare_with(self.state, &mut vm, &scoring.scorer(), &planned)?;
        // 다른 API 노드가 그새 같은 주소를 잡았으면 다음 고리에서 다시 고른다.
        match self.state.cluster.create(&vm).await {
            Err(e) if crate::ipam::is_ip_taken(&e) => Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "retry",
                e.to_string(),
            )),
            r => r.map(|_| vm.name).map_err(Into::into),
        }
    }
}

/// 끄고, 꺼졌으면 지운다. 꺼진 노드의 것은 노드가 돌아와 끌 때까지 남는다.
async fn remove(
    state: &Arc<AppState>,
    world: &World,
    vm: &Vm,
    age: u64,
    now: u64,
) -> Result<(), String> {
    if !is_stopped(vm) {
        let age = if world.online(vm) { age } else { 0 };
        return stop_vm(state, vm, age, now).await;
    }
    // 본 그대로일 때만 지운다.
    let mut headers = HeaderMap::new();
    headers.insert("if-match", vm.revision.into());
    let id = Path(vm.id.to_string());
    let deleted = crate::vms::delete_vm(State(state.clone()), engine(), id, headers);
    let deleted = Box::pin(deleted).await;
    deleted
        .map(|_| ())
        .map_err(|e| format!("cannot delete {}: {}", vm.name, e.message))
}
