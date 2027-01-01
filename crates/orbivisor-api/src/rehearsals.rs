//! 변경 예행(계획 180): `POST /rehearsals` — 저장하기 전에 무엇이 끊기고 무엇이 움직이는지 본다(읽기 전용 — Raft 쓰기·Task 없음,
//! 감사 로그에는 바뀜의 종류와 이름만).
//!
//! 바뀜을 차례로 클러스터 상태의 **사본**에 쌓고(권한·스펙 검사는 저장과 같은 함수), 앞뒤 사본에서 기록된 흐름의 길을 견준다
//! ([`orbivisor_types::net_path`]). 노드 끄기는 비우기 시뮬레이션, 보안 그룹은 계획 89의 돌려 보기를 부른다.
//!
//! 흐름은 VM마다 `network.flows`가 있는 것만 읽는다. 없는 VM의 흐름은 **셈하지 않고** NIC 수만 알린다: 셈한 결과를 알리면 정책의
//! 포트 조건을 바꿔 가며 남의 통신을 떠볼 수 있다. 다른 노드·클러스터의 여유는 `/simulate`처럼 루트 `cluster.read`가 있어야
//! 보인다.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::flow::{FlowKey, FlowRecord, PeerKind, PeerRef, Verdict};
use orbivisor_types::flow_simulate::{
    ChangeError, MAX_CHANGE_GROUPS, MAX_CHANGE_NICS, PolicyChange, affected_nics, apply_change,
};
use orbivisor_types::flow_suggest::{
    ObservedSpan, SuggestQuery, SuggestRows, Window, observed_spans,
};
use orbivisor_types::flow_suggestion::DEFAULT_WINDOW_SECS;
use orbivisor_types::flow_watch::{FlowWatchSpec, NicRef};
use orbivisor_types::ft::FtState;
use orbivisor_types::net_path::{CutReason, NetWorld, PathChange, PathIndex, compare};
use orbivisor_types::node::{FLOW_OBSERVE, Node};
use orbivisor_types::rehearsal::{
    Change, Effect, FlowEnd, FlowLine, Lines, MAX_CHANGES, NodeOff, Refusal, Rehearsal,
    RehearsalRequest, RehearsalVerdict, Unknowns, VmEffect,
};
use orbivisor_types::resource::Kind;
use orbivisor_types::security_group::Cidr;
use orbivisor_types::simulate::{HaReadiness, SimRefused};
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::vm::{PowerState, Vm};
use tokio::sync::OwnedSemaphorePermit;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Principal, unix_now};
use crate::authz::{AuthzObject, EffectiveIndex};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::flow_suggestions::{check_window, hide_peer, simulate_change};
use crate::flow_watches::Snapshot;
use crate::routing::{
    World, central_fips, first_gateways, refusal, rehearse_floating_ip, rehearse_router, sees_nodes,
};
use crate::scheduler::{Inventory, disk_moves, reserve_check};
use crate::simulate::{failure_outcome, readiness};
use crate::simulate_api::{
    CONCURRENCY, TIMEOUT, eligible, hidden_vms, simulate_upgrade_drain, timeout_error,
};
use crate::state::AppState;

/// 견주는 흐름 줄 상한(넘으면 `truncated`)
const MAX_ROWS: usize = 200_000;
/// 노드가 흐름 기록을 두는 기간(시간 칸 30일)
const FLOW_KEEP_SECS: u64 = 30 * 24 * 3600;

/// 바뀜(1~16)을 차례로 쌓아 본다(아무것도 바꾸지 않음): 끊길 통신(`cut`), 다시 맺어야 하는 통신(`changed`), 노드를 끌 때
/// 옮겨지거나 멈추는 VM, 지금 저장하면 거절될 까닭(`refused`), 알 수 없는 것(`unknown`)과 결론(`verdict`). 바뀜마다 그것을
/// 저장할 권한이 있어야 한다(403, 볼 수 없는 대상은 404). 흐름은 `network.flows`가 있는 VM의 관측된 NIC만 셈한다. 동시에
/// 둘이 돌면 429 `simulation_busy`, 30초를 넘기면 503 `simulation_timeout`.
#[utoipa::path(post, path = "/rehearsals", tag = "flows", request_body = RehearsalRequest,
    responses((status = 200, body = Rehearsal), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn rehearse(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<RehearsalRequest>,
) -> Result<Json<Rehearsal>, ApiError> {
    require_feature(&state.cluster, FLOW_OBSERVE)?;
    if req.changes.is_empty() || req.changes.len() > MAX_CHANGES {
        return Err(ApiError::bad_request(format!(
            "a rehearsal needs 1 to {MAX_CHANGES} changes"
        )));
    }
    let policies = || {
        req.changes.iter().filter_map(|c| match c {
            Change::SecurityGroups(p) => Some(p),
            _ => None,
        })
    };
    if policies().map(|p| p.groups.len()).sum::<usize>() > MAX_CHANGE_GROUPS
        || policies().map(|p| p.nics.len()).sum::<usize>() > MAX_CHANGE_NICS
    {
        return Err(ApiError::bad_request(ChangeError::TooLarge.to_string()));
    }
    let now = unix_now();
    let window = req.window.unwrap_or(Window {
        from: now.saturating_sub(DEFAULT_WINDOW_SECS),
        to: now,
    });
    check_window(window, now)?;
    audit.detail(format!(
        "rehearse {} change(s): {}",
        req.changes.len(),
        req.changes
            .iter()
            .map(describe)
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let permit = state.simulations.clone().try_acquire_owned().map_err(|_| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "simulation_busy",
            format!(
                "{CONCURRENCY} simulations are already running on this node; try again shortly"
            ),
        )
    })?;
    let run = run(&state, &principal, req, window, Arc::new(permit));
    match tokio::time::timeout(TIMEOUT, Box::pin(run)).await {
        Ok(r) => r.map(Json),
        Err(_) => Err(timeout_error()),
    }
}

/// 요청이 버려지면(시간 초과·끊긴 연결) 뒤에서 도는 셈을 멈춘다.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// 감사에 남길 글(종류와 이름만 — 이름은 아직 검사하지 않았으므로 따옴표로)
fn describe(c: &Change) -> String {
    let what = |kind: &str, name: &str, deleted: bool| match deleted {
        true => format!("{kind} delete {name:?}"),
        false => format!("{kind} {name:?}"),
    };
    match c {
        Change::NodeOff(n) if n.remove => format!("node remove {:?}", n.node),
        Change::NodeOff(n) => format!("node off {:?}", n.node),
        Change::SecurityGroups(p) => {
            let names: Vec<&str> = p.groups.iter().map(|g| g.name.as_str()).collect();
            format!("security groups {names:?} ({} NICs)", p.nics.len())
        }
        Change::Router(r) => what("router", &r.name, r.spec.is_none()),
        Change::FloatingIp(f) => what("fip", &f.name, f.spec.is_none()),
        Change::LoadBalancer(l) => what("lb", &l.name, l.spec.is_none()),
    }
}

/// 바뀜을 쌓는 사본
struct Copy {
    world: World,
    inv: Inventory,
    policy: PolicyChange,
    vms: BTreeMap<Uuid, VmEffect>,
    refused: Vec<Refusal>,
    nodes_off: bool,
}

async fn run(
    state: &AppState,
    principal: &Principal,
    req: RehearsalRequest,
    window: Window,
    permit: Arc<OwnedSemaphorePermit>,
) -> Result<Rehearsal, ApiError> {
    let cancel = CancelOnDrop(Arc::default());
    let cluster = &state.cluster;
    let settings = crate::settings::current(cluster)?.spec;
    let revision = cluster.revision();
    let mut world = World::load(state)?;
    let mut inv = Inventory::load(cluster)?;
    inv.nodes.sort_by_key(|n| n.id);
    inv.vms.sort_by_key(|v| v.id);
    // 두 사본이 같은 때의 VM·노드를 보게 한다.
    world.vms.clone_from(&inv.vms);
    world.nodes.clone_from(&inv.nodes);
    let before = world.clone();
    let snapshots = cluster.list::<SnapshotSpec>()?.1;
    let snapshots: Arc<BTreeSet<Uuid>> = Arc::new(snapshots.iter().map(|s| s.spec.vm).collect());
    let mut copy = Copy {
        world,
        inv,
        policy: PolicyChange::default(),
        vms: BTreeMap::new(),
        refused: Vec::new(),
        nodes_off: false,
    };
    for (i, change) in req.changes.into_iter().enumerate() {
        let refused = match change {
            Change::NodeOff(n) => {
                let node = check_node_off(state, principal, &copy.world, &n)?;
                let mut out = Vec::new();
                if n.remove {
                    let central = crate::sdn::check_node_removal(cluster, &node);
                    refusal(&mut out, central.map(|_| ()))?;
                }
                let (settings, snapshots) = (settings.clone(), snapshots.clone());
                let permit = permit.clone();
                copy = tokio::task::spawn_blocking(move || {
                    // 자리는 요청이 버려져도 셈이 끝날 때까지 잡는다.
                    let _permit = permit;
                    node_off(&mut copy, &settings, &snapshots, &node, n.remove);
                    copy
                })
                .await
                .map_err(ApiError::internal)?;
                out
            }
            Change::SecurityGroups(p) => {
                let mut out = Vec::new();
                let allowed = crate::security_groups::require_change(state, principal, &p);
                refusal(&mut out, allowed)?;
                if out.is_empty() {
                    merge(&mut copy.policy, p);
                }
                out
            }
            Change::Router(r) => {
                rehearse_router(state, principal, &mut copy.world, &r.name, r.spec)?
            }
            Change::FloatingIp(f) => {
                rehearse_floating_ip(state, principal, &mut copy.world, &f.name, f.spec)?
            }
            Change::LoadBalancer(l) => crate::load_balancers::rehearse_load_balancer(
                state,
                principal,
                &mut copy.world,
                &l.name,
                l.spec,
            )?,
        };
        copy.refused
            .extend(refused.into_iter().map(|(code, message)| Refusal {
                change: i as u32,
                code,
                message,
            }));
    }

    let index = state.authz.index(principal.into())?;
    let hidden = hidden_vms(state, principal)?;
    let stops: BTreeSet<Uuid> = copy
        .vms
        .values()
        .filter(|v| v.effect == Effect::Stops)
        .map(|v| v.vm)
        .collect();
    let snap = Snapshot::load(cluster)?;
    let (mut cut, mut changed) = (Lines::default(), Lines::default());
    let mut unknown = Unknowns::default();

    // 길이 바뀔 수 있는 NIC와 멈추는 VM의 NIC
    let ends = [
        Ends::new(&before, BTreeSet::new()),
        Ends::new(&copy.world, stops.clone()),
    ];
    let touched = touched(&before, &copy.world, &ends);
    unknown.unrecorded_lbs = touched.unrecorded_lbs;
    let affected: BTreeSet<NicRef> = before
        .vms
        .iter()
        .filter(|v| !v.spec.template)
        .flat_map(|v| {
            v.spec.nics.iter().zip(0u32..).filter_map(|(nic, index)| {
                (stops.contains(&v.id) || touched.networks.contains(nic.network.as_str()))
                    .then_some(NicRef { vm: v.id, index })
            })
        })
        .collect();
    let (_, watches) = cluster.list::<FlowWatchSpec>()?;
    let observed = observed_spans(&watches, &snap.world(), window);
    let mut partly: BTreeSet<NicRef> = BTreeSet::new();
    let scope = Scope {
        index: &index,
        snap: &snap,
        observed: &observed,
        affected: &affected,
        addresses: &touched.addresses,
    };
    let rows = read(state, window, &scope, &mut unknown, &mut partly).await?;
    unknown.truncated |= window.from < unix_now().saturating_sub(FLOW_KEEP_SECS);
    let [ends_before, ends_after] = ends;
    let after = copy.world;
    let (stop, held) = (cancel.0.clone(), permit.clone());
    let (before, judged) = tokio::task::spawn_blocking(move || {
        let _permit = held;
        let old = ends_before.index(&before);
        let new = ends_after.index(&after);
        let judged: Vec<(FlowRecord, PathChange)> = rows
            .into_iter()
            .take_while(|_| !stop.load(Ordering::Relaxed))
            .map(|r| {
                // 주소로는 못 찾는 상대(단순 네트워크)도 기록이 VM을 알면 안다.
                let peer = r.peer_ref.as_ref().and_then(|p| p.id);
                let change = match peer.is_some_and(|id| ends_after.stopped.contains(&id)) {
                    true => PathChange::Cut(CutReason::EndpointStops),
                    false => compare(&old, &new, &r.key),
                };
                (r, change)
            })
            .collect();
        (before, judged)
    })
    .await
    .map_err(ApiError::internal)?;
    let mut counted: BTreeSet<&FlowKey> = BTreeSet::new();
    let vm_of: BTreeMap<Uuid, &Vm> = before.vms.iter().map(|v| (v.id, v)).collect();
    for (r, change) in &judged {
        match change {
            PathChange::Same => {}
            PathChange::Unknown => unknown.flows += 1,
            PathChange::Changed => changed.add(r, own_end(&vm_of, r), None),
            PathChange::Cut(reason) => {
                counted.insert(&r.key);
                cut.add(r, own_end(&vm_of, r), Some(*reason));
            }
        }
    }

    let (mut opened, mut more) = (0, 0);
    if copy.policy != PolicyChange::default() {
        let old = snap.world();
        let new =
            apply_change(&old, &copy.policy).map_err(|e| ApiError::bad_request(e.to_string()))?;
        for nic in affected_nics(&old, &new.world(&old)) {
            if !reads_flows(&index, vm_of.get(&nic.vm).copied()) {
                unknown.hidden_nics += 1;
            } else if observed.get(&nic).is_some_and(|s| !covers(s, window)) {
                partly.insert(nic);
            }
        }
        let sim = simulate_change(state, principal, &snap, &copy.policy, window).await?;
        unknown.unobserved_nics += u64::from(sim.result.unobserved_nics);
        unknown.flows += sim.result.unknown;
        unknown.incomplete_nodes.extend(sim.incomplete_nodes);
        unknown.truncated |= sim.truncated;
        opened = sim.result.newly_allowed;
        for g in sim.result.groups {
            more += g
                .would_block_flows
                .saturating_sub(g.would_block.len() as u64);
            // 길에서 이미 끊긴 줄은 두 번 세지 않는다.
            let blocked = g.would_block.into_iter();
            for f in blocked.filter(|f| !counted.contains(&f.record.key)) {
                cut.add(&f.record, own_end(&vm_of, &f.record), Some(CutReason::Rule));
            }
        }
    }
    unknown.partly_observed_nics = partly.len() as u64;
    unknown.incomplete_nodes.sort();
    unknown.incomplete_nodes.dedup();

    let names = Names {
        state,
        principal,
        before: &before,
    };
    let (mut cut, cut_more) = cut.finish();
    let (mut changed, changed_more) = changed.finish();
    for line in cut.iter_mut().chain(&mut changed) {
        names.fill(line, &index, &snap);
    }
    let mut vms: Vec<VmEffect> = copy.vms.into_values().collect();
    let all = vms.len();
    let harmed = vms
        .iter()
        .filter(|v| hidden.contains(v.vm) && v.effect.harms())
        .count();
    vms.retain(|v| !hidden.contains(v.vm));
    let hidden_count = all - vms.len();
    vms.sort_by(|a, b| a.vm_name.cmp(&b.vm_name));
    for v in &mut vms {
        if let Some(r) = &mut v.reason {
            hidden.refused(r);
        }
    }
    let sees_nodes = sees_nodes(state, principal);
    if !sees_nodes {
        vms.iter_mut().for_each(hide_nodes);
    }
    let mut ready = None;
    if copy.nodes_off && sees_nodes {
        let inv = copy.inv;
        let mut r = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            ready_after(&inv, &settings)
        })
        .await
        .map_err(ApiError::internal)?;
        hidden.readiness(&mut r);
        ready = Some(r);
    }
    let mut out = Rehearsal {
        revision,
        window,
        verdict: RehearsalVerdict::Clear,
        refused: copy.refused,
        cut,
        changed,
        more: more + cut_more + changed_more,
        opened,
        vms,
        hidden_vms: u32::try_from(hidden_count).unwrap_or(u32::MAX),
        hidden_harmed: u32::try_from(harmed).unwrap_or(u32::MAX),
        readiness: ready,
        unknown,
    };
    out.verdict = out.judge();
    Ok(out)
}

/// 다른 노드와 배치 규칙의 이름을 말하지 않는 까닭(그대로 보인다)
const OWN_REASONS: [&str; 12] = [
    "affinity_partner",
    "affinity_partner_hidden",
    "confidential_live_migration_unsupported",
    "container_live_migration_unsupported",
    "cpu_not_migratable",
    "ft_live_migration_unsupported",
    "gpu_live_migration_unsupported",
    "hvf_node",
    "local_cdrom",
    "local_cdrom_hidden",
    "local_disks",
    "local_disks_snapshots",
];

/// 노드를 볼 수 없는(루트 `cluster.read` 없음) 사람에게는 가는 노드와, 다른 노드·규칙을 말하는 까닭을 뺀다.
fn hide_nodes(v: &mut VmEffect) {
    v.to = None;
    if let Some(r) = &mut v.reason
        && !(r.code.as_deref()).is_some_and(|c| OWN_REASONS.contains(&c))
    {
        *r = SimRefused {
            code: Some("no_capacity".into()),
            ..SimRefused::new(&r.vm_name, "no other node can take this VM")
        };
    }
}

/// 앞뒤 세계에서 미리 셈한 것(외부 게이트웨이와 중앙 NAT 유동 IP, 멈추는 VM)
struct Ends {
    gateways: BTreeMap<Uuid, Uuid>,
    central: BTreeSet<Uuid>,
    stopped: BTreeSet<Uuid>,
}

impl Ends {
    fn new(world: &World, stopped: BTreeSet<Uuid>) -> Self {
        Ends {
            gateways: first_gateways(world),
            central: central_fips(world),
            stopped,
        }
    }

    fn index<'a>(&'a self, world: &'a World) -> PathIndex<'a> {
        PathIndex::new(&NetWorld {
            networks: &world.networks,
            vms: &world.vms,
            routers: &world.routers,
            fips: &world.fips,
            lbs: &world.lbs,
            gateways: &self.gateways,
            central: &self.central,
            stopped: &self.stopped,
        })
    }
}

/// 바뀜이 닿는 것
struct Touched<'a> {
    /// 길이 달라질 수 있는 네트워크: 스펙이나 첫 게이트웨이가 바뀐 라우터, 바뀐 유동 IP의 NIC·LB의 VIP 네트워크가 붙은
    /// 라우터의 인터페이스(앞뒤 모두)
    networks: BTreeSet<&'a str>,
    /// 달라질 수 있는 우리 주소(유동 IP, LB 주소, 멈추는 VM). 손님은 어느 네트워크에나 있을 수 있다.
    addresses: BTreeSet<IpAddr>,
    /// VM NIC가 아닌 구성원이 있는 바뀐 LB
    unrecorded_lbs: u64,
}

fn touched<'a>(before: &'a World, after: &'a World, ends: &[Ends; 2]) -> Touched<'a> {
    let mut routers: BTreeSet<Uuid> = BTreeSet::new();
    let spec = |w: &'a World, id: Uuid| w.routers.iter().find(|r| r.id == id).map(|r| &r.spec);
    for r in before.routers.iter().chain(&after.routers) {
        if spec(before, r.id) != spec(after, r.id)
            || ends[0].gateways.get(&r.id) != ends[1].gateways.get(&r.id)
        {
            routers.insert(r.id);
        }
    }
    let touched_routers = || {
        let all = before.routers.iter().chain(&after.routers);
        all.filter(|r| routers.contains(&r.id))
    };
    let externals: BTreeSet<&str> = touched_routers()
        .filter_map(|r| Some(r.spec.external.as_ref()?.network.as_str()))
        .collect();
    let mut nets: BTreeSet<&str> = BTreeSet::new();
    let mut addresses: BTreeSet<IpAddr> = BTreeSet::new();
    let mut unrecorded: BTreeSet<Uuid> = BTreeSet::new();
    let known: BTreeSet<IpAddr> = before
        .vms
        .iter()
        .flat_map(|v| v.spec.nics.iter().flat_map(|n| n.ips.iter().copied()))
        .collect();
    for w in [before, after] {
        for f in &w.fips {
            let same = |w: &World| w.fips.iter().find(|x| x.id == f.id).map(|x| x.spec.clone());
            let same = same(before) == same(after)
                && ends[0].central.contains(&f.id) == ends[1].central.contains(&f.id);
            if !same || externals.contains(f.spec.network.as_str()) {
                addresses.extend(f.spec.address);
            }
            if same {
                continue;
            }
            let nic = f.spec.target.and_then(|t| {
                let vm = w.vms.iter().find(|v| v.id == t.vm)?;
                vm.spec.nics.iter().find(|n| n.mac == Some(t.mac))
            });
            nets.extend(nic.map(|n| n.network.as_str()));
        }
        for l in &w.lbs {
            let same = |w: &World| w.lbs.iter().find(|x| x.id == l.id).map(|x| x.spec.clone());
            let same = same(before) == same(after);
            let on_touched = || {
                let external = l.spec.external.as_ref();
                external.is_some_and(|e| externals.contains(e.network.as_str()))
                    || touched_routers()
                        .flat_map(|r| &r.spec.interfaces)
                        .any(|i| i.network == l.spec.network)
            };
            if same && !on_touched() {
                continue;
            }
            addresses.extend(l.spec.vip.map(IpAddr::from));
            addresses.extend(
                l.spec
                    .external
                    .iter()
                    .filter_map(|e| e.ip)
                    .map(IpAddr::from),
            );
            let members = l.spec.listeners.iter().flat_map(|x| x.all_members());
            if members
                .filter(|m| m.nic().is_none())
                .any(|m| m.ip.is_none_or(|ip| !known.contains(&ip.into())))
            {
                unrecorded.insert(l.id);
            }
            if !same {
                nets.insert(l.spec.network.as_str());
            }
        }
    }
    let stopped = &ends[1].stopped;
    for v in before.vms.iter().filter(|v| stopped.contains(&v.id)) {
        addresses.extend(v.spec.nics.iter().flat_map(|n| n.ips.iter().copied()));
        let fips = before.fips.iter();
        let fips = fips.filter(|f| f.spec.target.is_some_and(|t| t.vm == v.id));
        addresses.extend(fips.filter_map(|f| f.spec.address));
    }
    // 멈추는 VM을 구성원으로 둔 LB
    for l in &before.lbs {
        let mut members = l.spec.listeners.iter().flat_map(|x| x.all_members());
        if members.any(|m| {
            m.nic().is_some_and(|(vm, _)| stopped.contains(&vm))
                || m.ip.is_some_and(|ip| addresses.contains(&ip.into()))
        }) {
            addresses.extend(l.spec.vip.map(IpAddr::from));
            addresses.extend(
                l.spec
                    .external
                    .iter()
                    .filter_map(|e| e.ip)
                    .map(IpAddr::from),
            );
        }
    }
    let mut networks = nets.clone();
    for r in before.routers.iter().chain(&after.routers) {
        let interfaces = || r.spec.interfaces.iter().map(|i| i.network.as_str());
        if routers.contains(&r.id) || interfaces().any(|n| nets.contains(n)) {
            networks.extend(interfaces());
        }
    }
    Touched {
        networks,
        addresses,
        unrecorded_lbs: unrecorded.len() as u64,
    }
}

/// 기간을 다 덮는 관측인지
pub(crate) fn covers(s: &ObservedSpan, window: Window) -> bool {
    s.from <= window.from && s.to >= window.to
}

fn reads_flows(index: &EffectiveIndex, vm: Option<&Vm>) -> bool {
    index.is_all()
        || vm.is_some_and(|v| {
            index
                .get(&v.authz_target())
                .contains(Privilege::NetworkFlows)
        })
}

/// 읽을 흐름의 범위
struct Scope<'a> {
    index: &'a EffectiveIndex,
    snap: &'a Snapshot,
    observed: &'a BTreeMap<NicRef, ObservedSpan>,
    /// 길이 달라질 수 있는 NIC
    affected: &'a BTreeSet<NicRef>,
    /// 이 주소가 상대인 줄은 다른 NIC의 기록도 본다.
    addresses: &'a BTreeSet<IpAddr>,
}

/// 범위의 지나간 흐름을 읽는다. 볼 권한이 없거나 관측되지 않은 NIC는 수만 세고, 기간의 일부만 관측된 것은 `partly`에 넣는다.
async fn read(
    state: &AppState,
    window: Window,
    scope: &Scope<'_>,
    unknown: &mut Unknowns,
    partly: &mut BTreeSet<NicRef>,
) -> Result<Vec<FlowRecord>, ApiError> {
    let world = scope.snap.world();
    let vms: BTreeMap<Uuid, &Vm> = world.vms.iter().map(|v| (v.id, v)).collect();
    let reads = |nic: &NicRef| reads_flows(scope.index, vms.get(&nic.vm).copied());
    let mut wanted: BTreeSet<NicRef> = BTreeSet::new();
    for nic in scope.affected {
        if !reads(nic) {
            unknown.hidden_nics += 1;
            continue;
        }
        let Some(span) = scope.observed.get(nic) else {
            unknown.unobserved_nics += 1;
            continue;
        };
        if !covers(span, window) {
            partly.insert(*nic);
        }
        wanted.insert(*nic);
    }
    if !scope.addresses.is_empty() {
        wanted.extend(scope.observed.keys().filter(|n| reads(n)));
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let source = state.flow_source.as_ref().ok_or_else(|| {
        ApiError::conflict(
            "flow_source_missing",
            "this node cannot read recorded flows (no flow source is set up on it)",
        )
    })?;
    let vms: BTreeSet<Uuid> = wanted.iter().map(|n| n.vm).collect();
    let rows: SuggestRows = source
        .read(
            state,
            SuggestQuery {
                vms: vms.into_iter().collect(),
                from: window.from,
                to: window.to,
            },
        )
        .await
        .map_err(|e| ApiError::conflict("flows_unavailable", e))?;
    unknown.incomplete_nodes = rows.incomplete_nodes;
    unknown.truncated = rows.truncated || rows.truncated_before.is_some();
    // 손님 쪽 기록: 달라지는 주소가 상대이거나, 접혀서 상대를 모르는 줄
    let points = |r: &FlowRecord| {
        r.key.peer.is_none_or(|c| {
            let host = c.prefix == if c.addr.is_ipv4() { 32 } else { 128 };
            match host {
                true => scope.addresses.contains(&c.addr.to_canonical()),
                false => scope.addresses.iter().any(|a| c.contains(*a)),
            }
        })
    };
    let mut rows: Vec<FlowRecord> = rows
        .rows
        .into_iter()
        .map(|r| r.record)
        .filter(|r| {
            let nic = NicRef {
                vm: r.key.vm,
                index: u32::from(r.key.nic),
            };
            r.key.verdict != Verdict::Deny
                && (scope.affected.contains(&nic) || (wanted.contains(&nic) && points(r)))
        })
        .take(MAX_ROWS + 1)
        .collect();
    unknown.truncated |= rows.len() > MAX_ROWS || rows.iter().any(|r| r.sampled);
    rows.truncate(MAX_ROWS);
    Ok(rows)
}

/// 기록한 NIC 쪽의 끝
fn own_end(vms: &BTreeMap<Uuid, &Vm>, r: &FlowRecord) -> FlowEnd {
    let v4 = r.key.peer.is_none_or(|p| p.addr.is_ipv4());
    let address = vms
        .get(&r.key.vm)
        .and_then(|v| v.spec.nics.get(usize::from(r.key.nic)))
        .and_then(|n| n.ips.iter().find(|ip| ip.is_ipv4() == v4))
        .map(|ip| Cidr {
            addr: *ip,
            prefix: if v4 { 32 } else { 128 },
        });
    FlowEnd {
        address,
        peer: Some(PeerRef {
            kind: PeerKind::Vm,
            id: Some(r.key.vm),
            nic: Some(r.key.nic),
        }),
        name: None,
    }
}

/// 끝의 이름을 채운다(볼 수 있는 것만).
struct Names<'a> {
    state: &'a AppState,
    principal: &'a Principal,
    before: &'a World,
}

impl Names<'_> {
    fn fill(&self, line: &mut FlowLine, index: &EffectiveIndex, snap: &Snapshot) {
        for end in [&mut line.from, &mut line.to] {
            if !index.is_all() {
                hide_peer(&mut end.peer, index, &snap.world());
            }
            end.name = end.peer.as_ref().and_then(|p| self.of(p));
        }
    }

    fn of(&self, p: &PeerRef) -> Option<String> {
        fn named<T: AuthzObject>(
            n: &Names<'_>,
            all: &[T],
            is: impl Fn(&T) -> bool,
            name: impl Fn(&T) -> String,
        ) -> Option<String> {
            let o = all.iter().find(|o| is(o))?;
            n.state
                .authz
                .allows(n.principal, o.read_privilege(), o.authz_target())
                .then(|| name(o))
        }
        let id = p.id?;
        match p.kind {
            PeerKind::Vm => named(self, &self.before.vms, |v| v.id == id, |v| v.name.clone()),
            PeerKind::Router => named(
                self,
                &self.before.routers,
                |r| r.id == id,
                |r| r.name.clone(),
            ),
            PeerKind::Lb => named(self, &self.before.lbs, |l| l.id == id, |l| l.name.clone()),
            _ => None,
        }
    }
}

/// 노드 끄기의 권한: 비우기·끄기는 그 노드의 `node.maintain`, 빼기는 루트 `cluster.admin`
fn check_node_off(
    state: &AppState,
    principal: &Principal,
    world: &World,
    n: &NodeOff,
) -> Result<Node, ApiError> {
    let missing = || ApiError::not_found(format!("node {:?} not found", n.node));
    let node = world
        .nodes
        .iter()
        .find(|x| x.name == n.node || x.id.to_string() == n.node);
    if n.remove
        && !state
            .authz
            .allows(principal, Privilege::ClusterAdmin, AuthzTarget::Root)
    {
        return Err(ApiError::forbidden());
    }
    let node = node.ok_or_else(missing)?;
    state.authz.require_keyed(
        principal,
        Privilege::NodeMaintain,
        node,
        Kind::Node,
        &n.node,
    )?;
    Ok(node.clone())
}

/// 사본에서 노드를 비우고 끈다(`remove`면 뺀다).
fn node_off(
    copy: &mut Copy,
    settings: &orbivisor_types::settings::SettingsSpec,
    snapshots: &BTreeSet<Uuid>,
    node: &Node,
    remove: bool,
) {
    copy.nodes_off = true;
    let inv = &mut copy.inv;
    let effect = |v: &Vm, effect: Effect| VmEffect {
        vm: v.id,
        vm_name: v.name.clone(),
        effect,
        to: None,
        reason: None,
    };
    if remove {
        for v in inv.vms.iter().filter(|v| {
            v.spec.node == Some(node.id) && v.spec.power != PowerState::Running && !v.spec.template
        }) {
            copy.vms.insert(v.id, effect(v, Effect::LeftBehind));
        }
    }
    let protected: Vec<Uuid> = inv
        .vms
        .iter()
        .filter(|v| {
            v.spec.ft.is_some()
                && v.status.ft.as_ref().is_some_and(|ft| {
                    ft.state == FtState::Protected
                        && (ft.primary == node.id || ft.secondary == Some(node.id))
                })
        })
        .map(|v| v.id)
        .collect();
    // 로컬 디스크와 스냅샷이 있는 VM은 비우기가 옮기지 못한다(`tasks::drain`의 `disks_blocked`).
    let pinned: BTreeSet<Uuid> = inv
        .vms
        .iter()
        .filter(|v| {
            v.spec.node == Some(node.id)
                && v.spec.power == PowerState::Running
                && !v.spec.template
                && !protected.contains(&v.id)
                && snapshots.contains(&v.id)
                && !disk_moves(&v.spec, inv, None).is_empty()
        })
        .map(|v| v.id)
        .collect();
    let (moved, mut blocked, _) = simulate_upgrade_drain(inv, settings, node.id, &pinned);
    blocked.extend(inv.vms.iter().filter(|v| pinned.contains(&v.id)).map(|v| {
        let why = SimRefused {
            code: Some("local_disks_snapshots".into()),
            ..SimRefused::new(&v.name, "disks on a local pool and snapshots")
        };
        (v.id, why)
    }));
    for m in moved {
        copy.vms.insert(
            m.vm,
            VmEffect {
                vm: m.vm,
                vm_name: m.vm_name,
                effect: Effect::Moves,
                to: Some(m.to_name),
                reason: None,
            },
        );
    }
    for (id, reason) in blocked {
        let Some(v) = inv.vms.iter_mut().find(|v| v.id == id) else {
            continue;
        };
        v.spec.power = PowerState::Stopped;
        let stops = VmEffect {
            reason: Some(reason),
            ..effect(v, Effect::Stops)
        };
        copy.vms.insert(id, stops);
    }
    for id in protected {
        let Some(v) = inv.vms.iter().find(|v| v.id == id) else {
            continue;
        };
        let e = copy
            .vms
            .entry(id)
            .or_insert_with(|| effect(v, Effect::Unprotected));
        if e.effect == Effect::Moves {
            e.effect = Effect::Unprotected;
        }
    }
    // 노드에 꽂힌 USB 장치를 쓰는 VM(계획 187). 꺼진 VM은 노드를 뺄 때만 — 켜질 때까지 기다리면 되는 것이 아니다.
    for v in inv.vms.iter().filter(|v| {
        !v.spec.template
            && v.spec.usb.iter().any(|u| u.node == node.id)
            && (remove || v.spec.power == PowerState::Running)
    }) {
        let e = copy
            .vms
            .entry(v.id)
            .or_insert_with(|| effect(v, Effect::LosesUsb));
        if e.effect == Effect::Moves {
            e.effect = Effect::LosesUsb;
        }
    }
    if remove {
        inv.nodes.retain(|n| n.id != node.id);
    } else {
        for n in inv.nodes.iter_mut().filter(|n| n.id == node.id) {
            // 켜질 때까지 게이트웨이·HA의 자리가 아니다.
            n.spec.maintenance = true;
            n.status.online = false;
        }
    }
    copy.world.vms.clone_from(&inv.vms);
    copy.world.nodes.clone_from(&inv.nodes);
}

/// 끝 상태의 N+1 판정(`POST /simulate`와 같은 셈, 부하 없이)
fn ready_after(inv: &Inventory, settings: &orbivisor_types::settings::SettingsSpec) -> HaReadiness {
    let loads = crate::score::Loads::default();
    let scorer = crate::score::Scorer {
        loads: &loads,
        policy: settings.placement().policy,
    };
    let cases: Vec<_> = inv
        .nodes
        .iter()
        .filter(|n| n.status.ha.is_some() && n.status.online)
        .map(|n| (n, failure_outcome(inv, &[n.id], eligible, &scorer)))
        .collect();
    readiness(
        inv,
        &cases,
        settings.ha_reserve.map(|r| reserve_check(inv, r)),
    )
}

/// 보안 그룹 바뀜을 하나로 모은다(같은 그룹·NIC는 뒤의 것).
fn merge(into: &mut PolicyChange, next: PolicyChange) {
    into.groups
        .retain(|g| !next.groups.iter().any(|n| n.name == g.name));
    into.groups.extend(next.groups);
    into.nics
        .retain(|g| !next.nics.iter().any(|n| (n.vm, n.nic) == (g.vm, g.nic)));
    into.nics.extend(next.nics);
}
