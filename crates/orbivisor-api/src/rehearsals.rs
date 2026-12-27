//! 변경 예행(계획 180): `POST /rehearsals` — 저장하기 전에 무엇이 끊기고 무엇이 움직이는지 본다(읽기 전용 — Raft 쓰기·Task 없음,
//! 감사 로그에는 바뀜의 종류와 이름만).
//!
//! 바뀜을 차례로 클러스터 상태의 **사본**에 쌓고(권한·스펙 검사는 저장과 같은 함수), 앞뒤 사본에서 기록된 흐름의 길을 견준다
//! ([`orbivisor_types::net_path`]). 노드 끄기는 비우기 시뮬레이션, 보안 그룹은 계획 89의 돌려 보기를 부른다.
//!
//! 흐름은 VM마다 `network.flows`가 있는 것만 읽는다. 없는 VM의 흐름은 **셈하지 않고** NIC 수만 알린다: 셈한 결과를 알리면 정책의
//! 포트 조건을 바꿔 가며 남의 통신을 떠볼 수 있다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::flow::{FlowRecord, PeerKind, PeerRef, Verdict};
use orbivisor_types::flow_simulate::{PolicyChange, affected_nics, apply_change};
use orbivisor_types::flow_suggest::{SuggestQuery, SuggestRows, Window, observed_spans};
use orbivisor_types::flow_suggestion::DEFAULT_WINDOW_SECS;
use orbivisor_types::flow_watch::{FlowWatchSpec, NicRef};
use orbivisor_types::ft::FtState;
use orbivisor_types::net_path::{CutReason, NetWorld, PathChange, PathIndex, compare};
use orbivisor_types::node::{FLOW_OBSERVE, Node};
use orbivisor_types::rehearsal::{
    Change, Effect, FlowEnd, FlowLine, Lines, MAX_CHANGES, NodeOff, Refusal, Rehearsal,
    RehearsalRequest, RehearsalVerdict, Unknowns, VmEffect,
};
use orbivisor_types::security_group::Cidr;
use orbivisor_types::simulate::HaReadiness;
use orbivisor_types::vm::{PowerState, Vm};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Principal, unix_now};
use crate::authz::{AuthzObject, EffectiveIndex};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::flow_suggestions::{check_window, hide_peer, simulate_change};
use crate::flow_watches::Snapshot;
use crate::routing::{
    World, central_fips, first_gateways, refusal, rehearse_floating_ip, rehearse_router,
};
use crate::scheduler::{Inventory, reserve_check};
use crate::simulate::{failure_outcome, readiness};
use crate::simulate_api::{
    CONCURRENCY, TIMEOUT, eligible, hidden_vms, simulate_upgrade_drain, timeout_error,
};
use crate::state::AppState;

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
    let now = unix_now();
    let window = req.window.unwrap_or(Window {
        from: now.saturating_sub(DEFAULT_WINDOW_SECS),
        to: now,
    });
    check_window(window, now)?;
    audit.detail(format!(
        "rehearse {}",
        req.changes
            .iter()
            .map(describe)
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let _permit = state.simulations.clone().try_acquire_owned().map_err(|_| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "simulation_busy",
            format!(
                "{CONCURRENCY} simulations are already running on this node; try again shortly"
            ),
        )
    })?;
    match tokio::time::timeout(TIMEOUT, Box::pin(run(&state, &principal, req, window))).await {
        Ok(r) => r.map(Json),
        Err(_) => Err(timeout_error()),
    }
}

/// 감사에 남길 글(종류와 이름만)
fn describe(c: &Change) -> String {
    let what = |kind: &str, name: &str, deleted: bool| match deleted {
        true => format!("{kind} delete {name}"),
        false => format!("{kind} {name}"),
    };
    match c {
        Change::NodeOff(n) if n.remove => format!("node remove {}", n.node),
        Change::NodeOff(n) => format!("node off {}", n.node),
        Change::SecurityGroups(p) => {
            let names: Vec<&str> = p.groups.iter().map(|g| g.name.as_str()).collect();
            format!(
                "security groups [{}] ({} NICs)",
                names.join(" "),
                p.nics.len()
            )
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
) -> Result<Rehearsal, ApiError> {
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
                let settings = settings.clone();
                copy = tokio::task::spawn_blocking(move || {
                    node_off(&mut copy, &settings, &node, n.remove);
                    copy
                })
                .await
                .map_err(ApiError::internal)?;
                out
            }
            Change::SecurityGroups(p) => {
                crate::security_groups::require_change(state, principal, &p)?;
                merge(&mut copy.policy, p);
                Vec::new()
            }
            Change::Router(r) => {
                rehearse_router(state, principal, &mut copy.world, &r.name, r.spec)?
            }
            Change::FloatingIp(f) => {
                rehearse_floating_ip(state, principal, &mut copy.world, &f.name, f.spec)?;
                Vec::new()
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
    let ends = [Ends::new(&before), Ends::new(&copy.world)];
    let networks = touched(&before, &copy.world, &ends);
    let affected: BTreeSet<NicRef> = before
        .vms
        .iter()
        .filter(|v| !v.spec.template)
        .flat_map(|v| {
            v.spec.nics.iter().zip(0u32..).filter_map(|(nic, index)| {
                (stops.contains(&v.id) || networks.contains(nic.network.as_str()))
                    .then_some(NicRef { vm: v.id, index })
            })
        })
        .collect();
    let rows = read(state, &index, &snap, window, &affected, &mut unknown).await?;
    let [ends_before, ends_after] = ends;
    let after = copy.world;
    let stopped = stops.clone();
    let (before, judged) = tokio::task::spawn_blocking(move || {
        let old = ends_before.index(&before);
        let new = ends_after.index(&after);
        let judged: Vec<(FlowRecord, PathChange)> = rows
            .into_iter()
            .map(|r| {
                let change = match stopped.contains(&r.key.vm) {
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
    let vm_of: BTreeMap<Uuid, &Vm> = before.vms.iter().map(|v| (v.id, v)).collect();
    for (r, change) in &judged {
        match change {
            PathChange::Same => {}
            PathChange::Unknown => unknown.flows += 1,
            PathChange::Changed => changed.add(r, own_end(&vm_of, r), None),
            PathChange::Cut(reason) => cut.add(r, own_end(&vm_of, r), Some(*reason)),
        }
    }

    let (mut opened, mut more) = (0, 0);
    if copy.policy != PolicyChange::default() {
        let old = snap.world();
        let new =
            apply_change(&old, &copy.policy).map_err(|e| ApiError::bad_request(e.to_string()))?;
        unknown.hidden_nics += affected_nics(&old, &new.world(&old))
            .iter()
            .filter(|n| !reads_flows(&index, vm_of.get(&n.vm).copied()))
            .count() as u64;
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
            for f in g.would_block {
                cut.add(&f.record, own_end(&vm_of, &f.record), Some(CutReason::Rule));
            }
        }
    }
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
    vms.retain(|v| !hidden.contains(v.vm));
    let hidden_count = all - vms.len();
    vms.sort_by(|a, b| a.vm_name.cmp(&b.vm_name));
    for v in &mut vms {
        if let Some(r) = &mut v.reason {
            hidden.refused(r);
        }
    }
    let mut ready = None;
    if copy.nodes_off {
        let inv = copy.inv;
        let mut r = tokio::task::spawn_blocking(move || ready_after(&inv, &settings))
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
        readiness: ready,
        unknown,
    };
    out.verdict = out.judge();
    Ok(out)
}

/// 앞뒤 세계에서 미리 셈한 것(외부 게이트웨이와 중앙 NAT 유동 IP)
struct Ends {
    gateways: BTreeMap<Uuid, Uuid>,
    central: BTreeSet<Uuid>,
}

impl Ends {
    fn new(world: &World) -> Self {
        Ends {
            gateways: first_gateways(world),
            central: central_fips(world),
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
        })
    }
}

/// 길이 달라질 수 있는 네트워크: 스펙이나 첫 게이트웨이가 바뀐 라우터, 바뀐 유동 IP의 NIC·LB의 VIP 네트워크가 붙은 라우터의
/// 인터페이스(앞뒤 모두)
fn touched<'a>(before: &'a World, after: &'a World, ends: &[Ends; 2]) -> BTreeSet<&'a str> {
    let mut routers: BTreeSet<Uuid> = BTreeSet::new();
    let spec = |w: &'a World, id: Uuid| w.routers.iter().find(|r| r.id == id).map(|r| &r.spec);
    for r in before.routers.iter().chain(&after.routers) {
        if spec(before, r.id) != spec(after, r.id)
            || ends[0].gateways.get(&r.id) != ends[1].gateways.get(&r.id)
        {
            routers.insert(r.id);
        }
    }
    let mut nets: BTreeSet<&str> = BTreeSet::new();
    for w in [before, after] {
        for f in &w.fips {
            let same = |w: &World| w.fips.iter().find(|x| x.id == f.id).map(|x| x.spec.clone());
            if same(before) == same(after)
                && ends[0].central.contains(&f.id) == ends[1].central.contains(&f.id)
            {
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
            if same(before) != same(after) {
                nets.insert(l.spec.network.as_str());
            }
        }
    }
    let mut out = nets.clone();
    for r in before.routers.iter().chain(&after.routers) {
        let interfaces = || r.spec.interfaces.iter().map(|i| i.network.as_str());
        if routers.contains(&r.id) || interfaces().any(|n| nets.contains(n)) {
            out.extend(interfaces());
        }
    }
    out
}

fn reads_flows(index: &EffectiveIndex, vm: Option<&Vm>) -> bool {
    index.is_all()
        || vm.is_some_and(|v| {
            index
                .get(&v.authz_target())
                .contains(Privilege::NetworkFlows)
        })
}

/// NIC `affected`의 지나간 흐름을 읽는다. 볼 권한이 없거나 관측되지 않은 NIC는 수만 센다.
async fn read(
    state: &AppState,
    index: &EffectiveIndex,
    snap: &Snapshot,
    window: Window,
    affected: &BTreeSet<NicRef>,
    unknown: &mut Unknowns,
) -> Result<Vec<FlowRecord>, ApiError> {
    let world = snap.world();
    let (_, watches) = state.cluster.list::<FlowWatchSpec>()?;
    let observed = observed_spans(&watches, &world, window);
    let mut wanted: BTreeSet<NicRef> = BTreeSet::new();
    for nic in affected {
        if !reads_flows(index, world.vms.iter().find(|v| v.id == nic.vm)) {
            unknown.hidden_nics += 1;
        } else if !observed.contains_key(nic) {
            unknown.unobserved_nics += 1;
        } else {
            wanted.insert(*nic);
        }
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
    Ok(rows
        .rows
        .into_iter()
        .map(|r| r.record)
        .filter(|r| {
            r.key.verdict != Verdict::Deny
                && wanted.contains(&NicRef {
                    vm: r.key.vm,
                    index: u32::from(r.key.nic),
                })
        })
        .collect())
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
    state
        .authz
        .require(principal, Privilege::NodeMaintain, node)?;
    Ok(node.clone())
}

/// 사본에서 노드를 비우고 끈다(`remove`면 뺀다).
fn node_off(
    copy: &mut Copy,
    settings: &orbivisor_types::settings::SettingsSpec,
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
    let (moved, blocked, _) = simulate_upgrade_drain(inv, settings, node.id, &BTreeSet::new());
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
