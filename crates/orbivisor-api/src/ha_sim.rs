//! 장애 미리보기 엔진(계획 117 §d, 설계 §5 "HA 미리보기"). 지금 클러스터 상태의 사본에 경우 표의 장애 하나를 넣고 1초 틱의
//! 모의 시계로 돌린다. 판단은 따로 흉내 내지 않고 리더·노드가 쓰는 함수를 그대로 부른다:
//!
//! - 리더: 리스 나이([`lease_age`] — 가짜 [`Leases`]의 `Instant`는 기준 시각 + 모의 초), 죽은 노드([`expired`] + 끄기 확인 —
//!   [`crate::ha`]의 `dead`와 같은 셈), 전원 끄기 때([`power_off_due`])와 임기당 한도([`power_off_limit`]), 복구 대상
//!   ([`recovery_round`]·[`recovery_pick`]·[`may_receive`]·[`ready`]·[`count_move`]), 동시 시작([`Starting`]), 얼린 노드
//!   (`NodeStatus::frozen`), 플랩 셈([`crate::flap`]).
//! - 노드: 리스를 `fence_after` 넘게 잃으면 자기 HA VM을 끔, 리스가 돌아오면 배정이 그대로인 HA VM을 다시 켬, 데몬이 없으면
//!   watchdog 재시작(`recover_after` − `fence_after` − 여유 — 노드가 알린 시간에서 거꾸로 셈).
//! - 프로필 바꿔 보기는 노드 등록과 같은 [`NodeHa::from_times`]로 시간을 다시 센다.
//!
//! 결정적이다: 노드·VM은 이름 순, 시계·난수 없음. 실측에 따라 다른 값(선출·끄기 확인·QEMU 시작·부팅·ACPI·데몬 재시작)은
//! 상수로 두고 답의 `assumptions`에 싣는다.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use orbivisor_cluster::Leases;
use orbivisor_cluster::types::NodeId;
use orbivisor_types::ha_check::{HaCheckAction, HaCheckRole, HaCheckSpec};
use orbivisor_types::ha_sim::{
    HaScenario, HaSimAssumptions, HaSimEvent, HaSimEventKind as K, HaSimNode, HaSimOutcome,
    HaSimRequest, HaSimResponse, HaSimVm,
};
use orbivisor_types::node::{
    Fencing, NodeHa, NodeShutdown, RECOVER_MARGIN_SECS, ShutdownAction, ha_capable,
};
use orbivisor_types::settings::{SettingsSpec, ShutdownPolicy};
use orbivisor_types::storage::is_shared;
use orbivisor_types::vm::{PowerState, Vm, VmPhase};
use tokio::time::Instant;
use uuid::Uuid;

use crate::flap::{Age, Gaps, loss_after, next_status};
use crate::ha::{
    Pick, Starting, count_move, expired, lease_age, may_receive, pick_error, pick_live,
    power_off_due, power_off_limit, ready, recoverable, recovery_pick, recovery_round, runs_ha,
    stays_stopped,
};
use crate::placement::Assign;
use crate::scheduler::{Inventory, disk_moves};
use crate::score::{Loads, Scorer};

/// Raft 새 리더 뽑기(실측 3.2~6.8초 — 신뢰성 문서)
pub(crate) const ELECTION_SECS: u64 = 5;
/// 끊겼던 투표 멤버가 더 높은 임기로 돌아와 일으킨 다시 뽑기(선거 제한 시간 1~2초 — 실험실 3초, 계획 117). 리더 쪽은 살아
/// 있으므로 리더를 잃은 것을 알아채는 시간이 들지 않는다.
pub(crate) const REELECTION_SECS: u64 = 2;
/// 전원 끄기 명령과 꺼짐 확인(방법 하나에 최대 약 45초, 보통 몇 초)
pub(crate) const POWER_OFF_SECS: u64 = 3;
/// 옮긴 VM의 QEMU가 뜨기까지(게스트 부팅 빼고)
pub(crate) const VM_START_SECS: u64 = 3;
/// 전원이 돌아온 노드가 부팅해 orbivisord가 등록하기까지
pub(crate) const NODE_BOOT_SECS: u64 = 60;
/// 정상 종료 때 게스트 ACPI 종료(설정 상한 60초)
pub(crate) const ACPI_SECS: u64 = 10;
/// 죽은 데몬이 다시 등록하기까지(systemd `RestartSec=2` + 시작)
pub(crate) const DAEMON_RESTART_SECS: u64 = 7;
/// 볼 시간(초)
pub(crate) const DEFAULT_HORIZON: u64 = 300;
pub(crate) const MIN_HORIZON: u64 = 30;
pub(crate) const MAX_HORIZON: u64 = 1800;
/// 플랩 되풀이 수 한도
pub(crate) const MAX_FLAPS: u32 = 20;
/// 바꿔 보기로 더한 위트니스의 id·이름
const VIRTUAL_WITNESS: Uuid = Uuid::from_u128(0x0b17_0117);
const VIRTUAL_WITNESS_NAME: &str = "witness (simulated)";

/// 미리보기가 실제와 다를 수 있는 점(답의 `warnings`)
pub(crate) const WARNING: &str = "times are simulated from the node settings and estimates (see assumptions); guest boot time, HA health checks on target nodes and disk lock waits are not included";

/// 시뮬레이션의 입력: 클러스터 상태의 사본
pub(crate) struct World {
    pub inv: Inventory,
    /// 투표 멤버(위트니스 포함)
    pub voters: Vec<Uuid>,
    pub leader: Option<Uuid>,
    /// 전원 끄기 펜싱이 있는 노드
    pub fences: BTreeSet<Uuid>,
    pub settings: SettingsSpec,
    /// HA 상태 검사(이름, 설정)
    pub checks: Vec<(String, HaCheckSpec)>,
}

/// 노드 하나의 모의 상태
#[derive(Debug, Clone)]
struct NodeSim {
    id: Uuid,
    name: String,
    witness: bool,
    ha: Option<NodeHa>,
    /// 전원과 OS가 켜져 있다.
    power: bool,
    /// orbivisord가 돈다.
    daemon: bool,
    /// 망의 쪽(0 = 처음, 끊긴 노드는 다른 쪽)
    side: u8,
    /// 노드가 본 마지막 갱신 성공(노드 쪽 자기 펜싱 셈)
    local_renew: u64,
    /// 리스를 잃은 때(리더가 갱신을 못 받기 시작한 앞 갱신)
    lost_at: Option<u64>,
    /// 이번 끊김에서 자기 펜싱을 했다.
    fenced: bool,
    /// 처음에 온라인이었다(리스 끊김을 알릴 노드).
    known: bool,
    /// 전원이 돌아와 등록할 때
    boot_at: Option<u64>,
    /// 데몬이 다시 뜰 때
    daemon_at: Option<u64>,
    /// 데몬 없이 watchdog가 노드를 재시작할 때
    watchdog_at: Option<u64>,
    /// 전원 끄기 펜싱으로 꺼짐(사람이 켤 때까지)
    fenced_off: bool,
    /// watchdog를 wdmd로 쓴다(죽은 데몬의 클라이언트 기한은 다시 뜬 데몬이 풀지 못함)
    wdmd: bool,
    /// 망에서 끊긴 때
    cut_at: Option<u64>,
}

/// VM 하나의 모의 상태
#[derive(Debug, Clone)]
struct VmSim {
    id: Uuid,
    name: String,
    ha: bool,
    first_node: Uuid,
    /// QEMU가 도는 노드
    on: Option<Uuid>,
    /// 켜기로 한 노드와 켜지는 때
    start: Option<(Uuid, u64)>,
    down_since: Option<u64>,
    down_total: u64,
    migrated: bool,
    degraded: bool,
    waiting: bool,
}

/// 장애 일정의 한 동작
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Cut(Uuid),
    Join(Uuid),
    PowerOff(Uuid),
    PowerOn(Uuid),
    DaemonDie(Uuid),
    DaemonUp(Uuid),
}

struct Sim<'w> {
    w: World,
    nodes: Vec<NodeSim>,
    vms: Vec<VmSim>,
    voters: Vec<Uuid>,
    witnesses: BTreeSet<Uuid>,
    fences: BTreeSet<Uuid>,
    leader: Option<Uuid>,
    term: u64,
    term_start: u64,
    election_at: Option<u64>,
    /// 돌아온 노드가 일으킨 다시 뽑기 중(리스 갱신이 멈춤 — 끊김으로 세지 않음)과 그때의 리더
    reelecting: Option<Uuid>,
    no_quorum: bool,
    renewed: BTreeMap<Uuid, u64>,
    attempts: BTreeMap<Uuid, u64>,
    confirmed_off: BTreeSet<Uuid>,
    budget: usize,
    starting: Starting,
    gaps: Gaps,
    waiting_told: BTreeSet<Uuid>,
    events: Vec<HaSimEvent>,
    base: Instant,
    t: u64,
    names: &'w BTreeMap<Uuid, String>,
}

fn ev(at: u64, kind: K) -> HaSimEvent {
    HaSimEvent {
        at_secs: at,
        kind,
        node: None,
        to: None,
        vms: Vec::new(),
        secs: None,
        reason: None,
    }
}

impl Sim<'_> {
    fn node(&self, id: Uuid) -> Option<&NodeSim> {
        self.nodes.iter().find(|n| n.id == id)
    }

    fn node_mut(&mut self, id: Uuid) -> Option<&mut NodeSim> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    fn name(&self, id: Uuid) -> String {
        self.names
            .get(&id)
            .cloned()
            .unwrap_or_else(|| id.to_string())
    }

    /// 사건을 더한다. 바로 앞 사건과 시간·종류·노드·대상이 같으면 VM 목록을 합친다.
    fn push(&mut self, e: HaSimEvent) {
        if let Some(last) = self.events.last_mut()
            && last.at_secs == e.at_secs
            && last.kind == e.kind
            && last.node == e.node
            && last.to == e.to
            && last.reason == e.reason
            && !e.vms.is_empty()
            && !last.vms.is_empty()
        {
            last.vms.extend(e.vms);
            return;
        }
        self.events.push(e);
    }

    fn event(&mut self, kind: K, node: Option<Uuid>, to: Option<Uuid>, vms: Vec<String>) {
        let e = HaSimEvent {
            node: node.map(|n| self.name(n)),
            to: to.map(|n| self.name(n)),
            vms,
            ..ev(self.t, kind)
        };
        self.push(e);
    }

    /// 살아 있는 투표 멤버(전원과 데몬)
    fn alive_voter(&self, id: Uuid) -> Option<u8> {
        if self.witnesses.contains(&id) && self.node(id).is_none() {
            return Some(0); // 바꿔 보기로 더한 위트니스는 처음 쪽에 산다
        }
        self.node(id)
            .filter(|n| n.power && n.daemon)
            .map(|n| n.side)
    }

    /// 과반수 쪽(있으면)
    fn majority_side(&self) -> Option<u8> {
        let need = self.voters.len() / 2 + 1;
        let mut count: BTreeMap<u8, usize> = BTreeMap::new();
        for v in &self.voters {
            if let Some(side) = self.alive_voter(*v) {
                *count.entry(side).or_default() += 1;
            }
        }
        count.into_iter().find(|(_, c)| *c >= need).map(|(s, _)| s)
    }

    fn stop_vm(&mut self, vm: Uuid) {
        let t = self.t;
        if let Some(v) = self.vms.iter_mut().find(|v| v.id == vm)
            && v.on.is_some()
        {
            v.on = None;
            v.down_since = Some(t);
        }
    }

    /// 노드가 꺼짐: 그 노드의 VM이 모두 멈춘다.
    fn power_down(&mut self, id: Uuid) {
        let on: Vec<Uuid> = self
            .vms
            .iter()
            .filter(|v| v.on == Some(id))
            .map(|v| v.id)
            .collect();
        for vm in on {
            self.stop_vm(vm);
        }
        for v in self
            .vms
            .iter_mut()
            .filter(|v| v.start.is_some_and(|(n, _)| n == id))
        {
            v.start = None;
        }
        if let Some(n) = self.node_mut(id) {
            n.power = false;
            n.daemon = false;
            n.watchdog_at = None;
        }
        if let Some(n) = self.w.inv.nodes.iter_mut().find(|n| n.id == id) {
            n.status.online = false;
        }
    }

    fn apply(&mut self, act: Act) {
        let t = self.t;
        match act {
            Act::Cut(id) => {
                if let Some(n) = self.node_mut(id) {
                    n.side = 1;
                    n.cut_at = Some(t);
                }
            }
            Act::Join(id) => {
                let cut_at = self.node_mut(id).and_then(|n| {
                    n.side = 0;
                    n.cut_at.take().filter(|_| n.power && n.daemon)
                });
                // 끊긴 동안 선거를 되풀이해 임기를 올린 투표 멤버는 돌아오며 리더를 물러나게 한다(Raft pre-vote 없음).
                // 로그가 뒤처진 그 노드는 이기지 못하고 보통 앞 리더가 다시 뽑힌다(계획 117 실험실).
                if let (Some(leader), Some(cut)) = (self.leader, cut_at)
                    && self.voters.contains(&id)
                    && leader != id
                    && t >= cut + REELECTION_SECS
                {
                    self.leader = None;
                    self.reelecting = Some(leader);
                    self.election_at = Some(t + REELECTION_SECS);
                    self.event(K::Reelection, Some(id), None, vec![]);
                }
            }
            Act::PowerOff(id) => self.power_down(id),
            Act::PowerOn(id) => {
                if let Some(n) = self.node_mut(id)
                    && !n.fenced_off
                {
                    n.boot_at = Some(t + NODE_BOOT_SECS);
                }
            }
            Act::DaemonDie(id) => {
                let wd = self.node(id).and_then(|n| n.ha).and_then(|ha| {
                    let after = ha.fence_after_secs.unwrap_or(0);
                    (ha.fencing == Fencing::Watchdog).then(|| {
                        ha.recover_after_secs
                            .saturating_sub(after)
                            .saturating_sub(RECOVER_MARGIN_SECS)
                    })
                });
                // 장치는 HA VM이 돌 때만 열려 있다.
                let armed = self.w.inv.vms.iter().any(|vm| {
                    runs_ha(vm, id) && self.vms.iter().any(|v| v.id == vm.id && v.on == Some(id))
                });
                if let Some(n) = self.node_mut(id) {
                    n.daemon = false;
                    n.watchdog_at = wd.filter(|_| armed).map(|w| t + w);
                }
            }
            Act::DaemonUp(id) => {
                if let Some(n) = self.node_mut(id)
                    && n.power
                    && !n.daemon
                {
                    n.daemon = true;
                    // wdmd: 죽은 데몬이 남긴 클라이언트 기한은 다시 뜬 데몬(새 클라이언트)이 풀지 못한다.
                    if !n.wdmd {
                        n.watchdog_at = None;
                    }
                    // 리스는 orbivisord가 시작한 때부터 센다.
                    n.local_renew = t;
                    let e = HaSimEvent {
                        node: Some(n.name.clone()),
                        ..ev(t, K::DaemonBack)
                    };
                    self.push(e);
                }
            }
        }
    }

    /// 한 틱
    fn tick(&mut self, acts: &[Act]) {
        let t = self.t;
        for a in acts {
            self.apply(*a);
        }
        // 부팅이 끝난 노드·watchdog 재시작
        for i in 0..self.nodes.len() {
            let (id, boot, wd) = (
                self.nodes[i].id,
                self.nodes[i].boot_at,
                self.nodes[i].watchdog_at,
            );
            if wd == Some(t) && (!self.nodes[i].daemon || self.nodes[i].wdmd) {
                self.event(K::WatchdogReset, Some(id), None, vec![]);
                self.power_down(id);
                self.nodes[i].boot_at = Some(t + NODE_BOOT_SECS);
                self.nodes[i].daemon_at = None;
            }
            if self.nodes[i].daemon_at == Some(t) {
                self.nodes[i].daemon_at = None;
                self.apply(Act::DaemonUp(id));
            }
            if boot == Some(t) {
                let n = &mut self.nodes[i];
                n.boot_at = None;
                n.power = true;
                n.daemon = true;
                n.local_renew = t;
                n.fenced = false;
                if let Some(inv) = self.w.inv.nodes.iter_mut().find(|x| x.id == id) {
                    // 다시 등록하면 호스트 종료 표시를 지운다(얼림이 풀린다).
                    inv.status.shutdown = None;
                }
                self.event(K::NodeBack, Some(id), None, vec![]);
            }
        }
        self.quorum();
        self.renew();
        self.self_fence();
        self.leader_tick();
        self.local_restart();
        self.starts();
    }

    /// 과반수와 리더
    fn quorum(&mut self) {
        let t = self.t;
        let side = self.majority_side();
        let leader_ok = self.leader.is_some_and(|l| {
            self.node(l).is_some_and(|n| n.power && n.daemon)
                && self.alive_voter(l) == side
                && side.is_some()
        });
        if leader_ok {
            return;
        }
        if let Some(old) = self.leader.take() {
            self.event(K::LeaderLost, Some(old), None, vec![]);
            self.election_at = None;
        }
        let Some(side) = side else {
            if !self.no_quorum {
                self.no_quorum = true;
                self.election_at = None;
                self.event(K::NoQuorum, None, None, vec![]);
            }
            return;
        };
        if self.no_quorum {
            self.no_quorum = false;
            self.event(K::QuorumBack, None, None, vec![]);
        }
        match self.election_at {
            None => self.election_at = Some(t + ELECTION_SECS),
            Some(at) if at <= t => {
                // 과반수 쪽의 살아 있는 위트니스 아닌 노드(이름 순)
                let mut c: Vec<&NodeSim> = self
                    .nodes
                    .iter()
                    .filter(|n| {
                        !n.witness
                            && n.power
                            && n.daemon
                            && n.side == side
                            && self.voters.contains(&n.id)
                    })
                    .collect();
                // 다시 뽑기면 앞 리더(로그가 앞섬)가 먼저다.
                let prefer = self.reelecting.take();
                c.sort_by_key(|n| (Some(n.id) != prefer, n.name.clone()));
                if let Some(new) = c.first().map(|n| n.id) {
                    self.leader = Some(new);
                    self.term += 1;
                    self.term_start = t;
                    self.renewed.clear();
                    self.attempts.clear();
                    self.confirmed_off.clear();
                    self.budget = 0;
                    self.starting = Starting::default();
                    self.election_at = None;
                    self.event(K::LeaderElected, Some(new), None, vec![]);
                }
            }
            Some(_) => {}
        }
    }

    fn leader_side(&self) -> Option<u8> {
        self.leader.and_then(|l| self.alive_voter(l))
    }

    /// 리스 갱신: 리더와 같은 쪽의 살아 있는 HA 노드
    fn renew(&mut self) {
        // 다시 뽑기 동안은 갱신이 잠깐 멈출 뿐이다(노드가 리스를 잃었다고 세지 않는다).
        if self.reelecting.is_some() {
            return;
        }
        let t = self.t;
        let side = self.leader_side();
        for i in 0..self.nodes.len() {
            let n = &self.nodes[i];
            if n.ha.is_none() {
                continue;
            }
            let can = n.power && n.daemon && side == Some(n.side);
            let id = n.id;
            if can {
                if let Some(lost) = self.nodes[i].lost_at.take() {
                    let e = HaSimEvent {
                        node: Some(self.nodes[i].name.clone()),
                        secs: Some(t.saturating_sub(lost)),
                        ..ev(t, K::LeaseBack)
                    };
                    self.push(e);
                }
                let n = &mut self.nodes[i];
                n.local_renew = t;
                n.fenced = false;
                self.renewed.insert(id, t);
                self.confirmed_off.remove(&id);
            } else if self.nodes[i].lost_at.is_none() && self.nodes[i].known {
                self.nodes[i].lost_at = Some(self.nodes[i].local_renew);
                self.event(K::LeaseLost, Some(id), None, vec![]);
            }
        }
    }

    /// 노드 쪽 자기 펜싱: 리스를 `fence_after` 넘게 잃은 노드가 자기 HA VM을 끈다.
    fn self_fence(&mut self) {
        let t = self.t;
        for i in 0..self.nodes.len() {
            let n = &self.nodes[i];
            let Some(after) = n.ha.and_then(|h| h.fence_after_secs) else {
                continue;
            };
            if !(n.power && n.daemon)
                || n.fenced
                || n.lost_at.is_none()
                || t < n.local_renew + after
            {
                continue;
            }
            let id = n.id;
            self.nodes[i].fenced = true;
            let ha_on: Vec<Uuid> = self
                .w
                .inv
                .vms
                .iter()
                .filter(|vm| {
                    vm.spec.ha_active()
                        && self.vms.iter().any(|v| v.id == vm.id && v.on == Some(id))
                })
                .map(|vm| vm.id)
                .collect();
            let names: Vec<String> = ha_on.iter().map(|v| self.vm_name(*v)).collect();
            for vm in ha_on {
                self.stop_vm(vm);
            }
            if !names.is_empty() {
                self.event(K::SelfFence, Some(id), None, names);
            }
        }
    }

    fn vm_name(&self, id: Uuid) -> String {
        self.vms
            .iter()
            .find(|v| v.id == id)
            .map_or_else(|| id.to_string(), |v| v.name.clone())
    }

    fn leases(&self) -> Leases {
        Leases {
            term: self.term,
            renewed: self
                .renewed
                .iter()
                .map(|(n, at)| (NodeId(*n), self.base + Duration::from_secs(*at)))
                .collect(),
            ..Leases::default()
        }
    }

    /// 리더의 한 틱: 전원 끄기, 죽은 노드의 복구, 플랩 셈
    fn leader_tick(&mut self) {
        let Some(me) = self.leader else { return };
        let t = self.t;
        let leases = self.leases();
        let now = self.base + Duration::from_secs(t);
        let b = self.base + Duration::from_secs(self.term_start);
        // 끄기 확인
        let confirm: Vec<Uuid> = self
            .attempts
            .iter()
            .filter(|(n, at)| **at + POWER_OFF_SECS == t && !self.confirmed_off.contains(n))
            .map(|(n, _)| *n)
            .collect();
        for n in confirm {
            self.power_down(n);
            if let Some(ns) = self.node_mut(n) {
                ns.fenced_off = true;
                ns.boot_at = None;
            }
            self.confirmed_off.insert(n);
            self.event(K::PowerOffConfirmed, Some(n), None, vec![]);
        }
        // 전원 끄기 시작
        let my_age = leases
            .renewed
            .get(&NodeId(me))
            .map(|r| now.saturating_duration_since(*r));
        let limit = power_off_limit(&self.w.inv);
        let due: Vec<Uuid> = self
            .w
            .inv
            .nodes
            .iter()
            .filter(|n| self.fences.contains(&n.id) && !self.attempts.contains_key(&n.id))
            .filter(|n| power_off_due(n, me, my_age, lease_age(now, b, &leases, n.id), &self.w.inv))
            .map(|n| n.id)
            .collect();
        for n in due {
            if self.budget >= limit {
                break;
            }
            self.budget += 1;
            self.attempts.insert(n, t);
            self.event(K::PowerOffStart, Some(n), None, vec![]);
        }
        self.recover(me, &leases, now, b);
        self.flaps(me, &leases, now, b);
    }

    /// 죽은 노드의 HA VM을 옮긴다(`recover_node`·`recover_vm`과 같은 차례·조건).
    fn recover(&mut self, me: Uuid, leases: &Leases, now: Instant, b: Instant) {
        let limit = self.w.settings.ha_start_concurrency();
        self.starting.prune(&self.w.inv, now);
        let failed: Vec<Uuid> = self
            .w
            .inv
            .nodes
            .iter()
            .filter(|n| n.id != me && !n.status.frozen())
            .filter(|n| expired(now, b, leases, n) || self.confirmed_off.contains(&n.id))
            .filter(|n| self.w.inv.vms.iter().any(|vm| recoverable(vm, n.id)))
            .map(|n| n.id)
            .collect();
        let loads = Loads::default();
        let scorer = Scorer {
            loads: &loads,
            policy: self.w.settings.placement().policy,
        };
        let down: BTreeSet<Uuid> = self.attempts.keys().copied().collect();
        for node in failed {
            let inv = &self.w.inv;
            let Some(failed_node) = inv.nodes.iter().find(|n| n.id == node).cloned() else {
                continue;
            };
            let mut assign = Assign::default();
            let order: Vec<Uuid> = recovery_round(inv, node, &mut assign)
                .iter()
                .map(|v| v.id)
                .collect();
            let mut moves: Vec<(Uuid, Uuid)> = Vec::new();
            let mut queued: Vec<(Uuid, Uuid)> = Vec::new();
            let mut stranded: Vec<(Uuid, String)> = Vec::new();
            for id in order {
                let inv = &self.w.inv;
                let Some(vm) = inv.vms.iter().find(|v| v.id == id) else {
                    continue;
                };
                let eligible = |n: &orbivisor_types::node::Node| {
                    may_receive(n, vm, &[node]) && !down.contains(&n.id) && ready(now, b, leases, n)
                };
                let pick = recovery_pick(vm, inv, &assign, eligible, &scorer, &failed_node);
                let target = match &pick {
                    Pick::Node(t) | Pick::Violating(t, _) => *t,
                    _ => {
                        stranded.push((id, pick_error(&pick).unwrap_or_default()));
                        continue;
                    }
                };
                let starts = !stays_stopped(vm);
                if starts && self.starting.full(target, limit) {
                    queued.push((id, target));
                    continue;
                }
                let vm = vm.clone();
                count_move(&mut assign, &vm, target);
                if starts {
                    self.starting.add(target, id, now);
                }
                moves.push((id, target));
                // 사본을 고친다(spec 노드·status 비움)
                let v = self.w.inv.vms.iter_mut().find(|v| v.id == id).expect("vm");
                v.spec.node = Some(target);
                v.status.phase = VmPhase::Stopped;
                v.status.node = None;
                if !starts {
                    v.spec.power = PowerState::Stopped;
                }
            }
            for (id, target) in &moves {
                let name = self.vm_name(*id);
                self.event(K::Recover, Some(node), Some(*target), vec![name]);
                // 옛 노드에서 아직 돌면(데몬이 죽은 process 펜싱) 두 벌이 될 수 있다.
                if self.vms.iter().any(|v| v.id == *id && v.on == Some(node)) {
                    let n = self.vm_name(*id);
                    self.event(K::DoubleRunRisk, Some(node), None, vec![n]);
                }
                let t = self.t;
                if let Some(v) = self.vms.iter_mut().find(|v| v.id == *id) {
                    v.waiting = false;
                    if !stays_stopped_id(&self.w.inv, *id) {
                        v.start = Some((*target, t + VM_START_SECS));
                    }
                }
            }
            for (id, target) in queued {
                let name = self.vm_name(id);
                self.event(K::StartQueued, Some(node), Some(target), vec![name]);
            }
            for (id, reason) in stranded {
                if let Some(v) = self.vms.iter_mut().find(|v| v.id == id) {
                    v.waiting = true;
                }
                if self.waiting_told.insert(id) {
                    let e = HaSimEvent {
                        node: Some(self.name(node)),
                        vms: vec![self.vm_name(id)],
                        reason: Some(reason),
                        ..ev(self.t, K::RecoverWaiting)
                    };
                    self.push(e);
                }
            }
        }
    }

    /// 플랩 셈(리더의 [`crate::flap::tick`]과 같은 순수 함수)
    fn flaps(&mut self, me: Uuid, leases: &Leases, now: Instant, b: Instant) {
        let ages: Vec<Age> = self
            .w
            .inv
            .nodes
            .iter()
            .filter(|n| n.id != me && !n.spec.maintenance && n.status.shutdown.is_none())
            .filter_map(|n| {
                let ha = n.status.ha?;
                let after =
                    Duration::from_secs(ha.fence_after_secs.unwrap_or(ha.recover_after_secs));
                Some(Age {
                    node: n.id,
                    age: lease_age(now, b, leases, n.id),
                    after: loss_after(after),
                    renewed: leases.renewed.contains_key(&NodeId(n.id)),
                })
            })
            .collect();
        let fresh = leases
            .renewed
            .get(&NodeId(me))
            .is_none_or(|r| now.saturating_duration_since(*r) < Duration::from_secs(3));
        let back = self.gaps.observe(self.term, &ages, fresh, now);
        let flap = self.w.settings.ha_flap();
        for (node, secs) in back {
            let e = HaSimEvent {
                node: Some(self.name(node)),
                secs: Some(secs),
                ..ev(self.t, K::LeaseLossRecorded)
            };
            self.push(e);
            let t = self.t;
            let Some(n) = self.w.inv.nodes.iter_mut().find(|n| n.id == node) else {
                continue;
            };
            let was = n.status.unstable;
            let (losses, unstable) = next_status(&n.status.lease_losses, was, Some(t), t, flap);
            n.status.lease_losses = losses;
            n.status.unstable = unstable;
            if let (None, Some(u)) = (was, unstable) {
                let e = HaSimEvent {
                    node: Some(self.name(node)),
                    secs: Some(u64::from(u.losses)),
                    ..ev(t, K::Unstable)
                };
                self.push(e);
            }
        }
        if flap.premigrate {
            self.premigrate(leases, now, b);
        }
    }

    /// 불안정 노드의 켜진 HA VM을 하나씩 라이브로 옮긴다(`flap::premigrate`와 같은 고르기).
    fn premigrate(&mut self, leases: &Leases, now: Instant, b: Instant) {
        let unstable: BTreeSet<Uuid> = self
            .w
            .inv
            .nodes
            .iter()
            .filter(|n| n.status.unstable.is_some())
            .map(|n| n.id)
            .collect();
        let loads = Loads::default();
        let scorer = Scorer {
            loads: &loads,
            policy: self.w.settings.placement().policy,
        };
        for node in &unstable {
            let inv = &self.w.inv;
            let mut vms: Vec<&Vm> = inv
                .vms
                .iter()
                .filter(|vm| {
                    runs_ha(vm, *node)
                        && self
                            .vms
                            .iter()
                            .any(|v| v.id == vm.id && v.on == Some(*node))
                })
                .collect();
            vms.sort_by(|a, b| a.name.cmp(&b.name));
            let Some(vm) = vms.first() else { continue };
            let eligible = |n: &orbivisor_types::node::Node| {
                n.id != *node && !unstable.contains(&n.id) && ready(now, b, leases, n)
            };
            let target = match pick_live(vm, inv, &Assign::default(), eligible, &scorer) {
                Pick::Node(t) | Pick::Violating(t, _) => t,
                _ => continue,
            };
            let id = vm.id;
            self.live_move(id, target);
            let name = self.vm_name(id);
            self.event(K::Premigrate, Some(*node), Some(target), vec![name]);
        }
    }

    /// 라이브 마이그레이션(멈춤 없이 노드만 바뀜)
    fn live_move(&mut self, id: Uuid, target: Uuid) {
        if let Some(v) = self.w.inv.vms.iter_mut().find(|v| v.id == id) {
            v.spec.node = Some(target);
            v.status.node = Some(target);
        }
        if let Some(v) = self.vms.iter_mut().find(|v| v.id == id) {
            v.on = Some(target);
            v.migrated = true;
        }
    }

    /// 노드 쪽 다시 켜기: 등록한(리스가 있는) 노드는 배정이 그대로인 꺼진 VM을 켠다. HA VM은 리스가 있어야 하고, HA 아닌 VM은
    /// 노드가 떠 있기만 하면 된다.
    fn local_restart(&mut self) {
        let t = self.t;
        let side = self.leader_side();
        let mut same: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
        for i in 0..self.vms.len() {
            let v = &self.vms[i];
            if v.on.is_some() || v.start.is_some() || v.degraded {
                continue;
            }
            let Some(vm) = self.w.inv.vms.iter().find(|x| x.id == v.id) else {
                continue;
            };
            let Some(node) = vm.spec.node else { continue };
            if vm.spec.power != PowerState::Running {
                continue;
            }
            let Some(n) = self.nodes.iter().find(|n| n.id == node) else {
                continue;
            };
            if !(n.power && n.daemon) {
                continue;
            }
            if vm.spec.ha_active() && (side != Some(n.side) || n.lost_at.is_some()) {
                continue;
            }
            // 리더가 이 노드를 복구 중이면(옮기는 중) 켜지 않는다 — 옮긴 VM은 spec 노드가 이미 다르다.
            let moved_here = v.first_node != node;
            if moved_here {
                continue; // 복구가 정한 시작(`start`)이 따로 있다
            }
            self.vms[i].start = Some((node, t + VM_START_SECS));
            same.entry(node).or_default().push(self.vms[i].name.clone());
        }
        for (node, names) in same {
            self.event(K::RestartSameNode, Some(node), None, names);
        }
    }

    /// 켜기로 한 VM이 켜진다.
    fn starts(&mut self) {
        let t = self.t;
        let mut started: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
        for i in 0..self.vms.len() {
            let Some((node, at)) = self.vms[i].start else {
                continue;
            };
            if at > t {
                continue;
            }
            let up = self
                .nodes
                .iter()
                .any(|n| n.id == node && n.power && n.daemon);
            if !up {
                continue;
            }
            let v = &mut self.vms[i];
            v.start = None;
            v.on = Some(node);
            if let Some(since) = v.down_since.take() {
                v.down_total += t.saturating_sub(since);
            }
            started.entry(node).or_default().push(v.name.clone());
            if let Some(vm) = self.w.inv.vms.iter_mut().find(|x| x.id == v.id) {
                vm.status.phase = VmPhase::Running;
                vm.status.node = Some(node);
            }
        }
        for (node, names) in started {
            self.event(K::Started, Some(node), None, names);
        }
    }
}

fn stays_stopped_id(inv: &Inventory, id: Uuid) -> bool {
    inv.vms
        .iter()
        .find(|v| v.id == id)
        .is_some_and(stays_stopped)
}

/// 요청을 확인하고 돌린다. 모르는 노드·나쁜 값은 `Err`(400 글).
pub(crate) fn simulate(mut w: World, req: &HaSimRequest) -> Result<HaSimResponse, String> {
    let horizon = req.horizon_secs.unwrap_or(DEFAULT_HORIZON);
    if !(MIN_HORIZON..=MAX_HORIZON).contains(&horizon) {
        return Err(format!("horizon_secs must be {MIN_HORIZON}-{MAX_HORIZON}"));
    }
    w.inv.nodes.sort_by(|a, b| a.name.cmp(&b.name));
    w.inv.vms.sort_by(|a, b| a.name.cmp(&b.name));
    let lookup = |name: &str| -> Result<Uuid, String> {
        w.inv
            .nodes
            .iter()
            .find(|n| n.name == name)
            .map(|n| n.id)
            .ok_or_else(|| format!("node {name:?} not found"))
    };
    let targets: Vec<Uuid> = req
        .scenario
        .nodes()
        .into_iter()
        .map(lookup)
        .collect::<Result<_, _>>()?;
    if targets.is_empty() {
        return Err("give at least one node".into());
    }
    let mut warnings = vec![WARNING.to_string()];
    // 바꿔 보기: 프로필
    if let Some(profile) = req.overrides.profile {
        let (fence_after, watchdog) = profile.times();
        for n in w.inv.nodes.iter_mut() {
            if let Some(ha) = n.status.ha {
                let wdmd = n.status.ha_profile.and_then(|p| p.wdmd);
                n.status.ha = Some(NodeHa::from_times(ha.fencing, fence_after, watchdog, wdmd));
                if n.status.ha_profile.is_none() {
                    warnings.push(format!(
                        "node {} does not report its wdmd times (older version); the profile is applied without them",
                        n.name
                    ));
                }
            }
        }
    }
    let mut fences = w.fences.clone();
    if let Some(on) = req.overrides.power_fencing {
        for t in &targets {
            if on {
                fences.insert(*t);
            } else {
                fences.remove(t);
            }
        }
    }
    let mut voters = w.voters.clone();
    let mut witnesses: BTreeSet<Uuid> = w
        .inv
        .nodes
        .iter()
        .filter(|n| n.spec.witness)
        .map(|n| n.id)
        .collect();
    match req.overrides.witness {
        Some(true) if !voters.iter().any(|v| witnesses.contains(v)) => {
            voters.push(VIRTUAL_WITNESS);
            witnesses.insert(VIRTUAL_WITNESS);
        }
        Some(false) => voters.retain(|v| !witnesses.contains(v)),
        _ => {}
    }
    let mut names: BTreeMap<Uuid, String> =
        w.inv.nodes.iter().map(|n| (n.id, n.name.clone())).collect();
    names.insert(VIRTUAL_WITNESS, VIRTUAL_WITNESS_NAME.into());
    let nodes: Vec<NodeSim> = w
        .inv
        .nodes
        .iter()
        .map(|n| NodeSim {
            id: n.id,
            name: n.name.clone(),
            witness: n.spec.witness,
            ha: n.status.ha.filter(|_| ha_capable(n)),
            power: n.status.online,
            daemon: n.status.online,
            side: 0,
            local_renew: 0,
            lost_at: None,
            fenced: false,
            known: n.status.online,
            boot_at: None,
            daemon_at: None,
            watchdog_at: None,
            fenced_off: false,
            wdmd: n.status.ha_profile.is_some_and(|p| p.wdmd.is_some()),
            cut_at: None,
        })
        .collect();
    let vms: Vec<VmSim> = w
        .inv
        .vms
        .iter()
        .filter(|vm| vm.spec.power == PowerState::Running && vm.status.phase == VmPhase::Running)
        .filter_map(|vm| {
            let node = vm.status.node.or(vm.spec.node)?;
            Some(VmSim {
                id: vm.id,
                name: vm.name.clone(),
                ha: vm.spec.ha_active(),
                first_node: node,
                on: Some(node),
                start: None,
                down_since: None,
                down_total: 0,
                migrated: false,
                degraded: false,
                waiting: false,
            })
        })
        .collect();
    let leader = w.leader.filter(|l| nodes.iter().any(|n| n.id == *l));
    let renewed = nodes
        .iter()
        .filter(|n| n.ha.is_some() && n.power)
        .map(|n| (n.id, 0))
        .collect();
    let mut sim = Sim {
        w,
        nodes,
        vms,
        voters: voters.clone(),
        witnesses: witnesses.clone(),
        fences: fences.clone(),
        leader,
        term: 1,
        term_start: 0,
        election_at: None,
        reelecting: None,
        no_quorum: false,
        renewed,
        attempts: BTreeMap::new(),
        confirmed_off: BTreeSet::new(),
        budget: 0,
        starting: Starting::default(),
        gaps: Gaps::default(),
        waiting_told: BTreeSet::new(),
        events: Vec::new(),
        base: Instant::now(),
        t: 0,
        names: &names,
    };
    let schedule = sim.schedule(&req.scenario, &targets, &mut warnings);
    let quorum_kept = {
        // 장애 동안의 과반수: 일정의 첫 동작들을 사본에 적용해 본다.
        let mut probe = sim.nodes.clone();
        for (at, a) in &schedule {
            if *at != 0 {
                continue;
            }
            match a {
                Act::Cut(id) => probe
                    .iter_mut()
                    .filter(|n| n.id == *id)
                    .for_each(|n| n.side = 1),
                Act::PowerOff(id) | Act::DaemonDie(id) => probe
                    .iter_mut()
                    .filter(|n| n.id == *id)
                    .for_each(|n| n.daemon = false),
                _ => {}
            }
        }
        let saved = std::mem::replace(&mut sim.nodes, probe);
        let kept = sim.majority_side().is_some();
        sim.nodes = saved;
        kept
    };
    sim.renew();
    for t in 0..=horizon {
        sim.t = t;
        let acts: Vec<Act> = schedule
            .iter()
            .filter(|(at, _)| *at == t)
            .map(|(_, a)| *a)
            .collect();
        sim.tick(&acts);
    }
    Ok(sim.response(req, horizon, quorum_kept, warnings))
}

impl Sim<'_> {
    /// 경우 → (때, 동작) 일정. 일정 밖에서 바로 하는 것(정상 종료·검사)은 여기서 상태를 고친다.
    fn schedule(
        &mut self,
        s: &HaScenario,
        targets: &[Uuid],
        warnings: &mut Vec<String>,
    ) -> Vec<(u64, Act)> {
        let node = targets[0];
        let mut out = Vec::new();
        let fault = |sim: &mut Sim, n: Uuid| {
            let e = HaSimEvent {
                node: Some(sim.name(n)),
                ..ev(0, K::Fault)
            };
            sim.push(e);
        };
        match s {
            HaScenario::PowerLoss {
                back_after_secs, ..
            } => {
                fault(self, node);
                out.push((0, Act::PowerOff(node)));
                if let Some(back) = back_after_secs {
                    out.push((*back, Act::PowerOn(node)));
                }
            }
            HaScenario::LinkCut {
                back_after_secs, ..
            } => {
                fault(self, node);
                out.push((0, Act::Cut(node)));
                if let Some(back) = back_after_secs {
                    out.push((*back, Act::Join(node)));
                }
            }
            HaScenario::Partition {
                back_after_secs, ..
            } => {
                for n in targets {
                    fault(self, *n);
                    out.push((0, Act::Cut(*n)));
                    if let Some(back) = back_after_secs {
                        out.push((*back, Act::Join(*n)));
                    }
                }
            }
            HaScenario::LinkOne { .. } => {
                fault(self, node);
                let links = self
                    .w
                    .inv
                    .nodes
                    .iter()
                    .find(|n| n.id == node)
                    .map_or(0, |n| n.status.cluster_addresses.len());
                if links >= 2 {
                    let e = HaSimEvent {
                        node: Some(self.name(node)),
                        reason: Some(format!(
                            "switched to another cluster link after {} ms",
                            orbivisor_cluster::LINK_DEAD_AFTER.as_millis()
                        )),
                        ..ev(0, K::LinkFailover)
                    };
                    self.push(e);
                } else {
                    warnings.push("the node has a single cluster link; losing it is the same as losing the management network".into());
                    out.push((0, Act::Cut(node)));
                }
            }
            HaScenario::Flap {
                cut_secs,
                gap_secs,
                times,
                ..
            } => {
                fault(self, node);
                let times = (*times).clamp(1, MAX_FLAPS);
                let period = cut_secs + gap_secs;
                for k in 0..u64::from(times) {
                    out.push((k * period, Act::Cut(node)));
                    out.push((k * period + cut_secs, Act::Join(node)));
                }
            }
            HaScenario::DaemonKill {
                back_after_secs, ..
            } => {
                fault(self, node);
                out.push((0, Act::DaemonDie(node)));
                let back = back_after_secs.unwrap_or(DAEMON_RESTART_SECS);
                if let Some(n) = self.node_mut(node) {
                    n.daemon_at = Some(back);
                }
            }
            HaScenario::Shutdown { reboot, .. } => {
                fault(self, node);
                self.shutdown(node, *reboot, &mut out);
            }
            HaScenario::StorageNet { .. } => {
                fault(self, node);
                self.network_check(node, HaCheckRole::Storage);
            }
            HaScenario::VmNet { .. } => {
                fault(self, node);
                self.network_check(node, HaCheckRole::Vm);
            }
        }
        out.sort_by_key(|(at, _)| *at);
        out
    }

    /// #7 호스트 정상 종료(설정 `shutdown_policy`): conditional = 재부팅 freeze, 끄기 failover. migrate는 비우기(라이브)부터.
    fn shutdown(&mut self, node: Uuid, reboot: bool, out: &mut Vec<(u64, Act)>) {
        let policy = match self.w.settings.shutdown_policy() {
            ShutdownPolicy::Conditional if reboot => ShutdownAction::Freeze,
            ShutdownPolicy::Conditional | ShutdownPolicy::Failover => ShutdownAction::Failover,
            ShutdownPolicy::Freeze => ShutdownAction::Freeze,
            ShutdownPolicy::Migrate => ShutdownAction::Migrate,
        };
        if policy == ShutdownAction::Migrate {
            let loads = Loads::default();
            let scorer = Scorer {
                loads: &loads,
                policy: self.w.settings.placement().policy,
            };
            let hypervisor = self
                .w
                .inv
                .nodes
                .iter()
                .find(|n| n.id == node)
                .map(|n| n.status.hypervisor.clone())
                .unwrap_or_default();
            let ids: Vec<Uuid> = self
                .vms
                .iter()
                .filter(|v| v.on == Some(node))
                .map(|v| v.id)
                .collect();
            for id in ids {
                let inv = &self.w.inv;
                let Some(vm) = inv.vms.iter().find(|v| v.id == id) else {
                    continue;
                };
                let moves = vec![disk_moves(&vm.spec, inv, None)];
                if let Ok(target) = crate::tasks::drain::target(
                    std::slice::from_ref(vm),
                    inv,
                    &moves,
                    &scorer,
                    node,
                    &hypervisor,
                ) {
                    self.live_move(id, target);
                    let name = self.vm_name(id);
                    self.event(K::Migrate, Some(node), Some(target), vec![name]);
                }
            }
        }
        if let Some(n) = self.w.inv.nodes.iter_mut().find(|n| n.id == node) {
            n.status.shutdown = Some(NodeShutdown {
                action: policy,
                maintenance: policy == ShutdownAction::Migrate,
                at: 0,
            });
        }
        let ha_on: Vec<String> = self
            .w
            .inv
            .vms
            .iter()
            .filter(|vm| {
                vm.spec.ha_active() && self.vms.iter().any(|v| v.id == vm.id && v.on == Some(node))
            })
            .map(|vm| vm.name.clone())
            .collect();
        let e = HaSimEvent {
            node: Some(self.name(node)),
            vms: ha_on,
            reason: Some(policy_name(policy).into()),
            ..ev(0, K::ShutdownPolicy)
        };
        self.push(e);
        out.push((ACPI_SECS, Act::PowerOff(node)));
        if reboot {
            out.push((ACPI_SECS, Act::PowerOn(node)));
        }
    }

    /// #10·#11 스토리지망·VM망만 끊김: 그 역할의 HA 상태 검사가 있으면 `grace` 뒤 그 대응, 없으면 영향받는 VM이 상한 채 돈다.
    fn network_check(&mut self, node: Uuid, role: HaCheckRole) {
        let Some(n) = self.w.inv.nodes.iter().find(|n| n.id == node).cloned() else {
            return;
        };
        let checks: Vec<(String, HaCheckSpec)> = self
            .w
            .checks
            .iter()
            .filter(|(_, c)| {
                c.enabled && !c.observe && c.role == role && c.target_for(&n.name).is_some()
            })
            .cloned()
            .collect();
        let affected_default: Vec<Uuid> = self
            .w
            .inv
            .vms
            .iter()
            .filter(|vm| self.vms.iter().any(|v| v.id == vm.id && v.on == Some(node)))
            .filter(|vm| match role {
                HaCheckRole::Storage => vm.spec.disks.iter().any(|d| {
                    let pool = self
                        .w
                        .inv
                        .volumes
                        .iter()
                        .find(|v| v.name == d.volume)
                        .map(|v| v.spec.pool.clone());
                    pool.and_then(|p| self.w.inv.pools.iter().find(|x| x.name == p))
                        .is_some_and(is_shared)
                }),
                _ => !vm.spec.nics.is_empty(),
            })
            .map(|vm| vm.id)
            .collect();
        let reason = match role {
            HaCheckRole::Storage => "disk I/O errors",
            _ => "cut off from the VM network",
        };
        let Some((name, check)) = checks.first() else {
            self.degrade(node, &affected_default, reason, 0);
            return;
        };
        let at = u64::from(check.grace_secs);
        let e = HaSimEvent {
            node: Some(self.name(node)),
            reason: Some(name.clone()),
            ..ev(at, K::CheckFailed)
        };
        self.push(e);
        let affected: Vec<Uuid> = crate::ha_health::affected(check, &n, &self.w.inv)
            .iter()
            .filter(|vm| vm.spec.ha_active())
            .map(|vm| vm.id)
            .collect();
        let rest: Vec<Uuid> = affected_default
            .iter()
            .copied()
            .filter(|id| !affected.contains(id))
            .collect();
        self.degrade(node, &rest, reason, 0);
        let loads = Loads::default();
        let scorer = Scorer {
            loads: &loads,
            policy: self.w.settings.placement().policy,
        };
        match check.action() {
            HaCheckAction::Warn => self.degrade(node, &affected, reason, 0),
            HaCheckAction::Migrate => {
                for id in affected {
                    let inv = &self.w.inv;
                    let Some(vm) = inv.vms.iter().find(|v| v.id == id) else {
                        continue;
                    };
                    let eligible =
                        |x: &orbivisor_types::node::Node| x.id != node && x.status.online;
                    if let Pick::Node(t) | Pick::Violating(t, _) =
                        pick_live(vm, inv, &Assign::default(), eligible, &scorer)
                    {
                        self.live_move(id, t);
                        let nm = self.vm_name(id);
                        let e = HaSimEvent {
                            node: Some(self.name(node)),
                            to: Some(self.name(t)),
                            vms: vec![nm],
                            ..ev(at, K::Migrate)
                        };
                        self.push(e);
                    }
                }
            }
            HaCheckAction::RestartElsewhere => {
                for id in affected {
                    let inv = &self.w.inv;
                    let Some(vm) = inv.vms.iter().find(|v| v.id == id) else {
                        continue;
                    };
                    let eligible =
                        |x: &orbivisor_types::node::Node| x.id != node && x.status.online;
                    let pick = crate::ha::pick(
                        vm,
                        inv,
                        &Assign::default(),
                        eligible,
                        &scorer,
                        false,
                        crate::scheduler::Admission::Normal,
                    );
                    if let Pick::Node(t) | Pick::Violating(t, _) = pick {
                        if let Some(v) = self.w.inv.vms.iter_mut().find(|v| v.id == id) {
                            v.spec.node = Some(t);
                        }
                        if let Some(v) = self.vms.iter_mut().find(|v| v.id == id) {
                            v.on = None;
                            v.down_since = Some(at);
                            v.start = Some((t, at + VM_START_SECS));
                        }
                        let nm = self.vm_name(id);
                        let e = HaSimEvent {
                            node: Some(self.name(node)),
                            to: Some(self.name(t)),
                            vms: vec![nm],
                            ..ev(at, K::Recover)
                        };
                        self.push(e);
                    }
                }
            }
            HaCheckAction::Fence => {
                if self.fences.contains(&node) {
                    let e = HaSimEvent {
                        node: Some(self.name(node)),
                        ..ev(at, K::PowerOffStart)
                    };
                    self.push(e);
                    self.attempts.insert(node, at);
                    self.budget += 1;
                } else {
                    self.degrade(node, &affected, reason, at);
                }
            }
        }
    }

    fn degrade(&mut self, node: Uuid, ids: &[Uuid], reason: &str, at: u64) {
        if ids.is_empty() {
            return;
        }
        let names: Vec<String> = ids.iter().map(|id| self.vm_name(*id)).collect();
        for id in ids {
            if let Some(v) = self.vms.iter_mut().find(|v| v.id == *id) {
                v.degraded = true;
            }
        }
        let e = HaSimEvent {
            node: Some(self.name(node)),
            vms: names,
            reason: Some(reason.into()),
            ..ev(at, K::Degraded)
        };
        self.push(e);
    }

    fn response(
        mut self,
        req: &HaSimRequest,
        horizon: u64,
        quorum_kept: bool,
        warnings: Vec<String>,
    ) -> HaSimResponse {
        // 사건은 시간 순(같은 시간이면 일어난 차례)
        self.events.sort_by_key(|e| e.at_secs);
        let vms = self
            .vms
            .iter()
            .map(|v| {
                let down = v.down_total + v.down_since.map_or(0, |s| horizon.saturating_sub(s));
                let end = self
                    .w
                    .inv
                    .vms
                    .iter()
                    .find(|x| x.id == v.id)
                    .and_then(|x| x.spec.node);
                let outcome = if v.degraded {
                    HaSimOutcome::Degraded
                } else if v.on.is_none() {
                    if v.waiting {
                        HaSimOutcome::Waiting
                    } else {
                        HaSimOutcome::Stopped
                    }
                } else if v.migrated && down == 0 {
                    HaSimOutcome::Migrated
                } else if down == 0 {
                    HaSimOutcome::Unaffected
                } else if v.on != Some(v.first_node) {
                    HaSimOutcome::Moved
                } else {
                    HaSimOutcome::Restarted
                };
                HaSimVm {
                    vm: v.id,
                    name: v.name.clone(),
                    ha: v.ha,
                    node: self.name(v.first_node),
                    outcome,
                    end_node: end.filter(|e| *e != v.first_node).map(|e| self.name(e)),
                    down_secs: down,
                }
            })
            .collect();
        let mut nodes: Vec<HaSimNode> = self
            .w
            .inv
            .nodes
            .iter()
            .map(|n| HaSimNode {
                name: n.name.clone(),
                witness: n.spec.witness,
                fencing: n.status.ha.map(|h| h.fencing),
                profile: req
                    .overrides
                    .profile
                    .or(n.status.ha_profile.map(|p| p.profile))
                    .filter(|_| n.status.ha.is_some()),
                fence_after_secs: n.status.ha.and_then(|h| h.fence_after_secs),
                recover_after_secs: n.status.ha.map(|h| h.recover_after_secs),
                power_fencing: self.fences.contains(&n.id),
                links: u32::try_from(n.status.cluster_addresses.len().max(1)).unwrap_or(1),
                leader: self.w.leader == Some(n.id),
            })
            .collect();
        if self.witnesses.contains(&VIRTUAL_WITNESS) {
            nodes.push(HaSimNode {
                name: VIRTUAL_WITNESS_NAME.into(),
                witness: true,
                fencing: None,
                profile: None,
                fence_after_secs: None,
                recover_after_secs: None,
                power_fencing: false,
                links: 1,
                leader: false,
            });
        }
        HaSimResponse {
            scenario: req.scenario.clone(),
            overrides: req.overrides.clone(),
            horizon_secs: horizon,
            voters: u32::try_from(self.voters.len()).unwrap_or(u32::MAX),
            majority: u32::try_from(self.voters.len() / 2 + 1).unwrap_or(u32::MAX),
            quorum_kept,
            nodes,
            events: self.events,
            vms,
            hidden_vms: 0,
            assumptions: HaSimAssumptions {
                election_secs: ELECTION_SECS,
                reelection_secs: REELECTION_SECS,
                power_off_secs: POWER_OFF_SECS,
                vm_start_secs: VM_START_SECS,
                node_boot_secs: NODE_BOOT_SECS,
                acpi_secs: ACPI_SECS,
                daemon_restart_secs: DAEMON_RESTART_SECS,
            },
            warnings,
        }
    }
}

fn policy_name(a: ShutdownAction) -> &'static str {
    match a {
        ShutdownAction::Freeze => "freeze",
        ShutdownAction::Failover => "failover",
        ShutdownAction::Migrate => "migrate",
    }
}

/// `POST /ha/simulate`(계획 117 §d): 장애 하나를 지금 클러스터에 넣으면 무슨 일이 언제 일어나는지 — 리더의 실제 판단
/// 함수를 모의 시계로 돌린 시간 줄과 VM마다의 결과. 읽기 전용(Raft 쓰기·Task 없음). 바꿔 보기(`overrides`)는 저장하지 않은
/// 프로필·전원 끄기 펜싱·위트니스로 다시 센다. 400: 모르는 노드, 볼 시간 30~1800 밖, 플랩 `times` 1~20 밖. 온라인 노드가 모두
/// `ha-flap`을 알아야 한다(409 `cluster_upgrading`). 동시에 둘이 돌면 429 `simulation_busy`. 볼 수 없는 VM은 이름 없이 수로만.
/// 루트 `cluster.read`.
#[utoipa::path(post, path = "/ha/simulate", tag = "placement", request_body = HaSimRequest,
    responses((status = 200, body = HaSimResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn simulate_ha(
    axum::extract::State(state): axum::extract::State<std::sync::Arc<crate::state::AppState>>,
    principal: crate::auth::Principal,
    crate::error::Json(req): crate::error::Json<HaSimRequest>,
) -> Result<crate::error::Json<HaSimResponse>, crate::error::ApiError> {
    use crate::error::ApiError;
    use orbivisor_types::fence::NodeFenceSpec;
    use orbivisor_types::node::{HA_FLAP, NodeSpec};
    let cluster = &state.cluster;
    let mut old: Vec<String> = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| n.status.online && !n.status.features.iter().any(|f| f == HA_FLAP))
        .map(|n| n.name)
        .collect();
    if !old.is_empty() {
        old.sort();
        return Err(ApiError::conflict(
            "cluster_upgrading",
            format!(
                "some nodes do not support the failure preview yet ({}); upgrade them first",
                old.join(", ")
            ),
        ));
    }
    if let HaScenario::Flap {
        times, cut_secs, ..
    } = &req.scenario
        && (!(1..=MAX_FLAPS).contains(times) || *cut_secs == 0)
    {
        return Err(ApiError::bad_request(format!(
            "flap needs times 1-{MAX_FLAPS} and cut_secs of at least 1"
        )));
    }
    let hidden = crate::simulate_api::hidden_vms(&state, &principal)?;
    let _permit = state.simulations.clone().try_acquire_owned().map_err(|_| {
        ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "simulation_busy",
            "simulations are already running on this node; try again shortly",
        )
    })?;
    let members = cluster.members();
    let world = World {
        inv: Inventory::load(cluster)?,
        voters: members.voters.keys().map(|id| id.0).collect(),
        leader: members.leader.map(|id| id.0),
        fences: cluster
            .list::<NodeFenceSpec>()?
            .1
            .into_iter()
            .map(|f| f.id)
            .collect(),
        settings: crate::settings::current(cluster)?.spec,
        checks: cluster
            .list::<HaCheckSpec>()?
            .1
            .into_iter()
            .map(|c| (c.name, c.spec))
            .collect(),
    };
    let mut out = tokio::task::spawn_blocking(move || simulate(world, &req))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::bad_request)?;
    hide(&hidden, &mut out);
    Ok(crate::error::Json(out))
}

/// 볼 수 없는 VM을 결과와 사건에서 빼고 수로만 남긴다.
fn hide(hidden: &crate::simulate_api::Hidden, out: &mut HaSimResponse) {
    let names: BTreeSet<String> = out
        .vms
        .iter()
        .filter(|v| hidden.contains(v.vm))
        .map(|v| v.name.clone())
        .collect();
    if names.is_empty() {
        return;
    }
    out.vms.retain(|v| !names.contains(&v.name));
    for e in &mut out.events {
        e.vms.retain(|n| !names.contains(n));
    }
    out.hidden_vms = u32::try_from(names.len()).unwrap_or(u32::MAX);
}

#[cfg(test)]
mod tests {
    use orbivisor_types::ha_sim::HaSimOverrides;
    use orbivisor_types::node::{HaProfile, Node};
    use serde_json::json;

    use super::*;
    use crate::simulate::tests::{node, vm};

    /// watchdog 펜싱 노드(fast: 10초에 자기 펜싱, 22초에 복구)
    fn wd(name: &str) -> Node {
        let mut n = node(name, 16384);
        n.status.ha = Some(NodeHa::from_times(Fencing::Watchdog, 10, 10, None));
        n
    }

    fn running(mut v: Vm, on: &Node) -> Vm {
        v.status.phase = VmPhase::Running;
        v.status.node = Some(on.id);
        v
    }

    /// 노드 셋(svc01 리더), 노드마다 HA VM 하나와 svc02에 HA 아닌 VM 하나
    fn world(nodes: usize) -> World {
        let ns: Vec<Node> = ["svc01", "svc02", "svc03"][..nodes]
            .iter()
            .map(|n| wd(n))
            .collect();
        let mut vms = Vec::new();
        for (i, n) in ns.iter().enumerate() {
            vms.push(running(
                vm(&format!("ha{}", i + 1), n, 1024, Some(json!({}))),
                n,
            ));
        }
        vms.push(running(vm("plain", &ns[1], 1024, None), &ns[1]));
        World {
            voters: ns.iter().map(|n| n.id).collect(),
            leader: Some(ns[0].id),
            fences: BTreeSet::new(),
            settings: SettingsSpec::default(),
            checks: Vec::new(),
            inv: Inventory {
                nodes: ns,
                vms,
                ..Inventory::default()
            },
        }
    }

    fn run(w: World, scenario: HaScenario, overrides: HaSimOverrides) -> HaSimResponse {
        simulate(
            w,
            &HaSimRequest {
                scenario,
                overrides,
                horizon_secs: Some(120),
            },
        )
        .unwrap()
    }

    fn at(r: &HaSimResponse, kind: K) -> Vec<u64> {
        r.events
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| e.at_secs)
            .collect()
    }

    fn outcome(r: &HaSimResponse, name: &str) -> (HaSimOutcome, u64, Option<String>) {
        let v = r.vms.iter().find(|v| v.name == name).unwrap();
        (v.outcome, v.down_secs, v.end_node.clone())
    }

    fn cut(back: Option<u64>) -> HaScenario {
        HaScenario::LinkCut {
            node: "svc02".into(),
            back_after_secs: back,
        }
    }

    /// #1: 전원이 뽑히면 리더가 `recover_after`(22초)에 HA VM을 다른 노드로 옮기고, HA 아닌 VM은 꺼진 채다. 같은 입력이면 같은 답.
    #[test]
    fn power_loss_recovers_after_recover_after() {
        let s = HaScenario::PowerLoss {
            node: "svc02".into(),
            back_after_secs: None,
        };
        let r = run(world(3), s.clone(), HaSimOverrides::default());
        let again = run(world(3), s.clone(), HaSimOverrides::default());
        assert_eq!(r.events, again.events, "deterministic");
        assert_eq!(at(&r, K::LeaseLost), vec![0]);
        assert!(r.quorum_kept);
        assert_eq!(at(&r, K::Recover), vec![22]);
        assert_eq!(
            at(&r, K::SelfFence),
            Vec::<u64>::new(),
            "a dead node does not fence itself"
        );
        let (o, down, to) = outcome(&r, "ha2");
        assert_eq!((o, down), (HaSimOutcome::Moved, 22 + VM_START_SECS));
        assert!(to.is_some());
        assert_eq!(outcome(&r, "plain").0, HaSimOutcome::Stopped);
        assert_eq!(outcome(&r, "ha1").0, HaSimOutcome::Unaffected);
        // 전원 끄기 펜싱이 있으면 fence_after(10초)에 끄고 확인 즉시 옮긴다.
        let r = run(
            world(3),
            s,
            HaSimOverrides {
                power_fencing: Some(true),
                ..Default::default()
            },
        );
        assert_eq!(at(&r, K::PowerOffStart), vec![10]);
        assert_eq!(at(&r, K::Recover), vec![10 + POWER_OFF_SECS]);
    }

    /// #3·#4·#5: 선을 뽑은 시간에 따라 — 문턱 아래면 아무 일 없고(끊김 기록만), 10~22초면 같은 노드에서 다시 켜고, 22초 넘으면
    /// 다른 노드에서 켜며 돌아온 노드는 켜지 않는다. #2: HA 아닌 VM은 그 노드에서 계속 돈다.
    #[test]
    fn link_cut_outcomes_follow_the_cut_length() {
        // 6초 끊김: 돌아온 svc02가 높은 임기로 다시 뽑기를 일으켜(2초) 리스는 8초에 돌아온다 — 아직 10초 안이다.
        let r = run(world(3), cut(Some(6)), HaSimOverrides::default());
        assert!(at(&r, K::SelfFence).is_empty() && at(&r, K::Recover).is_empty());
        assert_eq!(at(&r, K::Reelection), vec![6]);
        assert_eq!(at(&r, K::LeaderElected), vec![6 + REELECTION_SECS]);
        let back: Vec<_> = r
            .events
            .iter()
            .filter(|e| e.kind == K::LeaseBack)
            .map(|e| (e.node.clone().unwrap(), e.secs))
            .collect();
        assert_eq!(
            back,
            vec![("svc02".to_string(), Some(8))],
            "others do not count the pause"
        );
        assert_eq!(at(&r, K::LeaseLossRecorded), vec![8]);
        assert_eq!(
            at(&r, K::LeaseLost),
            vec![0],
            "the re-election pause is not a lease loss"
        );
        assert_eq!(outcome(&r, "ha2").0, HaSimOutcome::Unaffected);

        let r = run(world(3), cut(Some(15)), HaSimOverrides::default());
        assert_eq!(at(&r, K::SelfFence), vec![10]);
        assert_eq!(at(&r, K::RestartSameNode), vec![15 + REELECTION_SECS]);
        assert!(at(&r, K::Recover).is_empty());
        assert_eq!(
            outcome(&r, "ha2"),
            (
                HaSimOutcome::Restarted,
                5 + REELECTION_SECS + VM_START_SECS,
                None
            )
        );
        // 전원 끄기 펜싱이 있으면 10초에 꺼져 #2와 같아진다.
        let r = run(
            world(3),
            cut(Some(15)),
            HaSimOverrides {
                power_fencing: Some(true),
                ..Default::default()
            },
        );
        assert_eq!(at(&r, K::PowerOffStart), vec![10]);
        assert_eq!(outcome(&r, "ha2").0, HaSimOutcome::Moved);
        assert_eq!(outcome(&r, "plain").0, HaSimOutcome::Stopped);

        let r = run(world(3), cut(Some(30)), HaSimOverrides::default());
        assert_eq!(at(&r, K::Recover), vec![22]);
        assert!(at(&r, K::RestartSameNode).is_empty());
        assert_eq!(outcome(&r, "ha2").0, HaSimOutcome::Moved);
        assert_eq!(outcome(&r, "plain").0, HaSimOutcome::Unaffected);
    }

    /// #12: 노드 둘·위트니스 없음 — 과반수가 없어 두 노드 모두 HA VM을 끈다. 위트니스가 있다고 하면 남은 쪽이 과반수다.
    #[test]
    fn two_nodes_without_a_witness_fence_everything() {
        let r = run(world(2), cut(None), HaSimOverrides::default());
        assert!(!r.quorum_kept);
        assert_eq!(at(&r, K::NoQuorum), vec![0]);
        let fenced: Vec<_> = r
            .events
            .iter()
            .filter(|e| e.kind == K::SelfFence)
            .map(|e| e.node.clone().unwrap())
            .collect();
        assert_eq!(fenced, vec!["svc01".to_string(), "svc02".to_string()]);
        assert_eq!(outcome(&r, "ha1").0, HaSimOutcome::Stopped);
        let r = run(
            world(2),
            cut(None),
            HaSimOverrides {
                witness: Some(true),
                ..Default::default()
            },
        );
        assert!(r.quorum_kept && r.voters == 3);
        assert_eq!(at(&r, K::Recover), vec![22]);
        assert_eq!(outcome(&r, "ha1").0, HaSimOutcome::Unaffected);
    }

    /// #9: 리더가 죽으면 새 리더가 선출(5초) 뒤 임기 시작부터 다시 세어 5 + 22초에 옮긴다.
    #[test]
    fn a_leader_failure_adds_the_election() {
        let s = HaScenario::PowerLoss {
            node: "svc01".into(),
            back_after_secs: None,
        };
        let r = run(world(3), s, HaSimOverrides::default());
        assert_eq!(at(&r, K::LeaderElected), vec![ELECTION_SECS]);
        assert_eq!(at(&r, K::Recover), vec![ELECTION_SECS + 22]);
    }

    /// #6: 6초 끊김을 30초 간격으로 세 번 → 셋째에 불안정. 미리 옮기기를 켜면 HA VM을 라이브로 옮긴다.
    #[test]
    fn repeated_flaps_mark_the_node_unstable() {
        let s = HaScenario::Flap {
            node: "svc02".into(),
            cut_secs: 6,
            gap_secs: 30,
            times: 3,
        };
        let r = run(world(3), s.clone(), HaSimOverrides::default());
        assert_eq!(at(&r, K::LeaseLossRecorded), vec![8, 44, 80]);
        assert_eq!(at(&r, K::Unstable), vec![80]);
        assert!(at(&r, K::Premigrate).is_empty());
        let mut w = world(3);
        w.settings.ha_flap = Some(orbivisor_types::settings::HaFlap {
            premigrate: true,
            ..Default::default()
        });
        let r = run(w, s, HaSimOverrides::default());
        assert_eq!(at(&r, K::Premigrate), vec![80]);
        assert_eq!(outcome(&r, "ha2").0, HaSimOutcome::Migrated);
    }

    /// #8: 데몬이 7초 만에 돌아오면 아무 일 없다. watchdog 시간(10초)보다 오래 없으면 노드가 재시작된다.
    #[test]
    fn a_daemon_kill_is_harmless_when_it_comes_back_in_time() {
        let kill = |back| HaScenario::DaemonKill {
            node: "svc02".into(),
            back_after_secs: back,
        };
        let r = run(world(3), kill(None), HaSimOverrides::default());
        assert_eq!(at(&r, K::DaemonBack), vec![DAEMON_RESTART_SECS]);
        assert!(at(&r, K::Recover).is_empty() && at(&r, K::WatchdogReset).is_empty());
        assert_eq!(outcome(&r, "ha2").0, HaSimOutcome::Unaffected);
        let r = run(world(3), kill(Some(40)), HaSimOverrides::default());
        assert_eq!(at(&r, K::WatchdogReset), vec![10]);
        assert_eq!(at(&r, K::Recover), vec![22]);
    }

    /// #8, wdmd 노드: 죽은 orbivisord는 wdmd의 클라이언트 기한을 남기고(refcount), 다시 뜬 데몬은 새 클라이언트라 그 기한을
    /// 풀지 못한다 — HA VM이 돌던 노드는 데몬이 돌아와도 기한 + `fire_timeout` 안에 재시작된다(계획 117 실험실: 80초).
    #[test]
    fn a_daemon_kill_on_a_wdmd_node_resets_it() {
        let mut w = world(3);
        let times = orbivisor_types::node::WdmdTimes {
            test_interval_secs: 10,
            fire_timeout_secs: 60,
        };
        let n = &mut w.inv.nodes[1];
        n.status.ha = Some(NodeHa::from_times(Fencing::Watchdog, 10, 10, Some(times)));
        n.status.ha_profile = Some(orbivisor_types::node::NodeHaProfile {
            profile: orbivisor_types::node::HaProfile::Fast,
            default: false,
            overridden: false,
            wdmd: Some(times),
        });
        let r = simulate(
            w,
            &HaSimRequest {
                scenario: HaScenario::DaemonKill {
                    node: "svc02".into(),
                    back_after_secs: None,
                },
                overrides: HaSimOverrides::default(),
                horizon_secs: Some(300),
            },
        )
        .unwrap();
        assert_eq!(at(&r, K::DaemonBack), vec![DAEMON_RESTART_SECS]);
        // 기한 20초(검사 간격의 두 배) + fire_timeout 60초
        assert_eq!(at(&r, K::WatchdogReset), vec![80]);
        assert_eq!(outcome(&r, "ha2").0, HaSimOutcome::Restarted);
    }

    /// #7: 기본 conditional — 재부팅은 freeze(HA VM을 옮기지 않고 돌아오면 그 노드에서 켬), 끄기는 failover.
    #[test]
    fn graceful_shutdown_follows_the_policy() {
        let s = |reboot| HaScenario::Shutdown {
            node: "svc02".into(),
            reboot,
        };
        let r = run(world(3), s(true), HaSimOverrides::default());
        assert_eq!(
            r.events
                .iter()
                .find(|e| e.kind == K::ShutdownPolicy)
                .unwrap()
                .reason
                .as_deref(),
            Some("freeze")
        );
        assert!(at(&r, K::Recover).is_empty());
        assert_eq!(at(&r, K::NodeBack), vec![ACPI_SECS + NODE_BOOT_SECS]);
        assert_eq!(outcome(&r, "ha2").0, HaSimOutcome::Restarted);
        // 끄기(failover): 노드는 게스트 종료 뒤 꺼지고 그때 갱신이 멈추므로 리더는 마지막 갱신 + 22초에 옮긴다.
        let r = run(world(3), s(false), HaSimOverrides::default());
        assert_eq!(at(&r, K::Recover), vec![ACPI_SECS - 1 + 22]);
    }

    /// 바꿔 보기 프로필 safe: 노드 등록과 같은 셈으로 30·30초 → 62초에 옮긴다.
    #[test]
    fn the_profile_override_changes_the_times() {
        let r = run(
            world(3),
            cut(None),
            HaSimOverrides {
                profile: Some(HaProfile::Safe),
                ..Default::default()
            },
        );
        assert_eq!(at(&r, K::SelfFence), vec![30]);
        assert_eq!(at(&r, K::Recover), vec![62]);
        assert!(r.nodes.iter().all(|n| n.recover_after_secs == Some(62)));
    }

    /// #14: 링크가 둘이면 하나가 끊겨도 아무 일 없다. 하나뿐이면 #2.
    #[test]
    fn losing_one_of_two_links_changes_nothing() {
        let mut w = world(3);
        w.inv.nodes[1].status.cluster_addresses =
            vec!["10.1.0.2:8007".into(), "10.2.0.2:8007".into()];
        let r = run(
            w,
            HaScenario::LinkOne {
                node: "svc02".into(),
            },
            HaSimOverrides::default(),
        );
        assert_eq!(at(&r, K::LinkFailover), vec![0]);
        assert!(at(&r, K::LeaseLost).is_empty());
        let r = run(
            world(3),
            HaScenario::LinkOne {
                node: "svc02".into(),
            },
            HaSimOverrides::default(),
        );
        assert_eq!(at(&r, K::Recover), vec![22]);
    }

    /// 모르는 노드·볼 시간은 400 글
    #[test]
    fn bad_requests_are_refused() {
        let req = HaSimRequest {
            scenario: HaScenario::LinkCut {
                node: "nope".into(),
                back_after_secs: None,
            },
            overrides: HaSimOverrides::default(),
            horizon_secs: None,
        };
        assert!(simulate(world(3), &req).unwrap_err().contains("not found"));
        let req = HaSimRequest {
            scenario: cut(None),
            horizon_secs: Some(5),
            ..req
        };
        assert!(simulate(world(3), &req).is_err());
    }
}
