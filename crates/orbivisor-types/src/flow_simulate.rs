//! 돌려 보기(계획 89 §9.1, 89-7) — 순수 함수 [`simulate`]: "이 바뀜(그룹 만들기·바꾸기, NIC 그룹 목록)으로 기록된 흐름이
//! 어떻게 판정되나". 기록 하나는 **그 NIC 쪽** 판정만 셈한다(`in`이면 받는 NIC의 들어오기, `out`이면 보낸 NIC의 나가기) —
//! A→B 흐름은 A의 `out` 기록과 B의 `in` 기록이 따로 있으므로 양쪽이 각자 셈해진다.
//!
//! - **바꾸기 전**(`now`)도 지금 그룹으로 다시 셈한다(기록 때 판정이 아니라 — 그 사이 그룹이 바뀌었을 수 있다). 그룹이 없는
//!   NIC는 거르지 않는다(`observe`).
//! - 바뀜이 닿는 NIC([`affected_nics`] — 펼친 규칙·기록만 표시·가리키는 원격 그룹의 구성원 주소가 달라지는 NIC)의 기록만 본다.
//!   그 가운데 기간에 허용 연결까지 관측되지 않은 NIC는 "모름"(`unobserved`)으로 센다.
//! - **막힐 것**(`would_block`): 지금 지나가는데(`allow`·`observe`) 바뀐 뒤 막히거나 막힐 뻔한(`deny`·`would_deny`) 흐름,
//!   **풀릴 것**(`newly_allowed`): 그 반대. 판정을 정한 그룹(규칙의 그룹, 기본 판정이면 NIC의 첫 그룹)마다 모은다.
//! - 규칙으로 나타낼 수 없는 프로토콜과 상대 주소가 다 접힌 칸은 판정할 수 없어 `unknown`으로 센다.
//!
//! 제안([`SuggestOutput`])을 바뀜으로 옮기는 [`suggestion_change`]는 돌려 보기·적용·선언형 내보내기가 함께 쓴다.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::flow::{FlowDir, FlowNic, FlowRecord, RuleRef, Verdict};
use crate::flow_suggest::{FixKind, ObservedSpan, SuggestOutput, SuggestedFix};
use crate::flow_watch::{NicRef, World};
use crate::resource::{Resource, validate_name};
use crate::security_group::{
    Direction, GroupMembers, NicPolicy, Protocol, Rule, RuleOrigin, SecurityGroup,
    SecurityGroupMode, SecurityGroupSpec, group_members, nic_policy,
};
use crate::vm::Vm;

/// 묶음마다 보이는 막힐 흐름 수(수 큰 것부터 — 셈은 모두)
pub const MAX_SHOWN_FLOWS: usize = 100;
/// 보이는 관측 안 된 NIC 수(셈은 모두)
pub const MAX_SHOWN_NICS: usize = 100;
/// 바뀜 하나의 그룹·NIC 수 상한(요청 크기)
pub const MAX_CHANGE_GROUPS: usize = 64;
pub const MAX_CHANGE_NICS: usize = 5_000;

// ---------------------------------------------------------------------------------------------------------------------
// 바뀜

/// 돌려 볼 바뀜: 그룹(이름으로 — 있으면 스펙을 바꾸고 없으면 새로)과 NIC의 그룹 목록(통째)
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PolicyChange {
    #[serde(default)]
    pub groups: Vec<GroupChange>,
    #[serde(default)]
    pub nics: Vec<NicChange>,
}

/// 그룹 하나를 이 스펙으로(없는 이름이면 새 그룹)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GroupChange {
    pub name: String,
    pub spec: SecurityGroupSpec,
}

/// VM NIC 하나의 그룹 목록을 이것으로
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NicChange {
    pub vm: Uuid,
    /// NIC 순번(0부터)
    pub nic: u16,
    pub security_groups: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChangeError {
    #[error("VM {0} not found")]
    UnknownVm(Uuid),
    #[error("VM {0} has no NIC {1}")]
    UnknownNic(Uuid, u16),
    #[error("security group {0:?}: {1}")]
    Group(String, String),
    #[error("security group {0:?} is given twice")]
    Twice(String),
    #[error("NIC {1} of VM {0} is given twice")]
    NicTwice(Uuid, u16),
    #[error("NIC {1} of VM {0}: security group {2:?} does not exist")]
    MissingGroup(Uuid, u16, String),
    #[error("at most {MAX_CHANGE_GROUPS} groups and {MAX_CHANGE_NICS} NICs at once")]
    TooLarge,
}

/// 바뀐 뒤의 VM·그룹(바뀌지 않은 폴더·네트워크는 앞 세계의 것)
#[derive(Debug, Clone)]
pub struct Changed {
    pub vms: Vec<Vm>,
    pub groups: Vec<SecurityGroup>,
}

impl Changed {
    pub fn world<'a>(&'a self, base: &World<'a>) -> World<'a> {
        World {
            vms: &self.vms,
            folders: base.folders,
            networks: base.networks,
            groups: &self.groups,
        }
    }
}

/// 바뀜을 세계에 얹는다(검사: 그룹 이름·스펙, 있는 VM·NIC, NIC가 거는 그룹이 바뀐 뒤 있음, 겹침 없음). 새 그룹은 이 세계
/// 안에서만 쓰는 id(`00…01`부터)를 받는다.
pub fn apply_change(world: &World<'_>, change: &PolicyChange) -> Result<Changed, ChangeError> {
    if change.groups.len() > MAX_CHANGE_GROUPS || change.nics.len() > MAX_CHANGE_NICS {
        return Err(ChangeError::TooLarge);
    }
    let mut groups = world.groups.to_vec();
    let mut seen = BTreeSet::new();
    for (i, g) in change.groups.iter().enumerate() {
        validate_name(&g.name).map_err(|e| ChangeError::Group(g.name.clone(), e.to_string()))?;
        g.spec
            .validate()
            .map_err(|e| ChangeError::Group(g.name.clone(), e.to_string()))?;
        if !seen.insert(g.name.as_str()) {
            return Err(ChangeError::Twice(g.name.clone()));
        }
        match groups.iter_mut().find(|x| x.name == g.name) {
            Some(x) => x.spec = g.spec.clone(),
            None => {
                let mut new: SecurityGroup = Resource::new(g.name.clone(), g.spec.clone());
                new.id = Uuid::from_u128(i as u128 + 1);
                groups.push(new);
            }
        }
    }
    // 원격 그룹은 바뀐 뒤 세계에 있어야 한다(자기 그룹도 된다).
    for g in &change.groups {
        for (i, r) in g.spec.rules.iter().enumerate() {
            if let Some(remote) = &r.remote_group
                && !groups.iter().any(|x| &x.name == remote)
            {
                return Err(ChangeError::Group(
                    g.name.clone(),
                    format!("rule {}: remote group {remote:?} does not exist", i + 1),
                ));
            }
        }
    }
    let mut vms = world.vms.to_vec();
    let mut nics_seen = BTreeSet::new();
    for c in &change.nics {
        if !nics_seen.insert((c.vm, c.nic)) {
            return Err(ChangeError::NicTwice(c.vm, c.nic));
        }
        let vm = vms
            .iter_mut()
            .find(|v| v.id == c.vm)
            .ok_or(ChangeError::UnknownVm(c.vm))?;
        let nic = vm
            .spec
            .nics
            .get_mut(usize::from(c.nic))
            .ok_or(ChangeError::UnknownNic(c.vm, c.nic))?;
        if let Some(g) = c
            .security_groups
            .iter()
            .find(|g| !groups.iter().any(|x| &x.name == *g))
        {
            return Err(ChangeError::MissingGroup(c.vm, c.nic, g.clone()));
        }
        nic.security_groups = c.security_groups.clone();
    }
    Ok(Changed { vms, groups })
}

// ---------------------------------------------------------------------------------------------------------------------
// 닿는 NIC

/// 세계 한쪽의 NIC 정책 셈(구성원 주소를 한 번만 모은다)
struct Side<'a> {
    world: World<'a>,
    members: GroupMembers,
}

impl<'a> Side<'a> {
    fn new(world: World<'a>) -> Self {
        Self {
            members: group_members(world.vms, world.networks),
            world,
        }
    }

    fn vm(&self, id: Uuid) -> Option<&'a Vm> {
        self.world.vms.iter().find(|v| v.id == id)
    }

    /// NIC의 그룹 이름(없는 VM·NIC면 비어 있음)
    fn groups_of(&self, vm: Option<&'a Vm>, index: usize) -> &'a [String] {
        vm.and_then(|v| v.spec.nics.get(index))
            .map_or(&[], |n| n.security_groups.as_slice())
    }

    /// 그룹이 있는 NIC의 펼친 정책(그룹이 없으면 거르지 않음 — 없음)
    fn policy(&self, groups: &[String]) -> Option<NicPolicy> {
        (!groups.is_empty()).then(|| nic_policy(groups, self.world.groups))
    }

    fn group_name(&self, id: Uuid) -> Option<&'a str> {
        self.world
            .groups
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.name.as_str())
    }
}

/// 정책의 뜻: 펼친 규칙과 기록만 표시, 기본 들어오기의 기록만
fn meaning(p: &NicPolicy) -> (Vec<(&Rule, bool)>, bool) {
    (
        p.rules
            .iter()
            .enumerate()
            .map(|(i, r)| (r, p.would_deny(i)))
            .collect(),
        p.audit_default_in,
    )
}

fn same_policy(b: &Side<'_>, pb: &Option<NicPolicy>, a: &Side<'_>, pa: &Option<NicPolicy>) -> bool {
    match (pb, pa) {
        (None, None) => true,
        (Some(pb), Some(pa)) => {
            meaning(pb) == meaning(pa)
                && pa
                    .remote_groups()
                    .iter()
                    .all(|g| b.members.addrs.get(*g) == a.members.addrs.get(*g))
        }
        _ => false,
    }
}

/// 바뀜이 닿는 NIC: 앞뒤의 펼친 정책(규칙·기록만 표시·기본 들어오기)이 다르거나, 가리키는 원격 그룹의 구성원 주소가 달라지는
/// NIC. 템플릿은 돌지 않으므로 빼고, 사용자 모드 NAT NIC도 거르지 않으므로 뺀다(그룹을 걸 수 없음).
pub fn affected_nics(before: &World<'_>, after: &World<'_>) -> BTreeSet<NicRef> {
    let (b, a) = (Side::new(*before), Side::new(*after));
    let mut out = BTreeSet::new();
    for vm in after.vms.iter().filter(|v| !v.spec.template) {
        let old = b.vm(vm.id);
        for index in 0..vm.spec.nics.len() {
            let pa = a.policy(a.groups_of(Some(vm), index));
            let pb = b.policy(b.groups_of(old, index));
            if !same_policy(&b, &pb, &a, &pa) {
                out.insert(NicRef {
                    vm: vm.id,
                    index: index as u32,
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// 돌려 보기

/// 돌려 보기 입력
#[derive(Debug, Clone, Copy)]
pub struct SimulateInput<'a> {
    pub before: World<'a>,
    pub after: World<'a>,
    /// 바뀜이 닿는 NIC([`affected_nics`])
    pub affected: &'a BTreeSet<NicRef>,
    /// 기간에 허용 연결까지 관측된 NIC([`observed_spans`](crate::flow_suggest::observed_spans))
    pub observed: &'a BTreeMap<NicRef, ObservedSpan>,
    /// 기간의 흐름 기록(닿는 NIC의 VM 것 — 다른 NIC의 줄은 건너뜀)
    pub rows: &'a [FlowRecord],
}

/// 판정이 바뀌는 흐름 하나: 기록(기록 때의 판정·규칙 그대로)과 지금·바뀐 뒤 판정
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimulatedFlow {
    #[serde(flatten)]
    pub record: FlowRecord,
    /// 지금 그룹으로 셈한 판정
    pub now: Verdict,
    /// 바뀐 뒤 판정
    pub then: Verdict,
    /// 바뀐 뒤 판정한 규칙(꼬리표 꼴 — 새 그룹은 돌려 보기 안의 id라 그룹 칸은 `group`을 본다)
    #[cfg_attr(feature = "openapi", schema(value_type = String, example = "default-in"))]
    pub then_rule: RuleRef,
}

/// 그룹 하나의 돌려 보기 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimulatedGroup {
    /// 판정을 정한 보안 그룹 이름(규칙의 그룹, 기본 판정이면 NIC의 첫 그룹)
    pub group: String,
    /// 막힐 흐름(수 큰 것부터 100줄)
    pub would_block: Vec<SimulatedFlow>,
    /// 막힐 흐름 줄 수·연결 수(모두)
    pub would_block_flows: u64,
    pub would_block_connections: u64,
    /// 풀릴 흐름 줄 수·연결 수
    pub newly_allowed_flows: u64,
    pub newly_allowed_connections: u64,
}

/// 돌려 보기 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Simulation {
    /// 바뀜이 닿는 NIC 수와 그 가운데 기간에 관측되지 않은 NIC 수(그 흐름은 모름)
    pub nics: u32,
    pub unobserved_nics: u32,
    /// 관측되지 않은 NIC(100개까지)
    pub unobserved: Vec<FlowNic>,
    /// 판정한 흐름 줄 수·연결 수(닿는 NIC의 것)
    pub flows: u64,
    pub connections: u64,
    /// 판정하지 못한 줄 수(규칙으로 나타낼 수 없는 프로토콜, 상대가 다 접힌 칸)
    pub unknown: u64,
    /// 막힐 흐름·풀릴 흐름 줄 수 합
    pub would_block: u64,
    pub newly_allowed: u64,
    /// 판정이 바뀌는 흐름이 있는 그룹(이름 차례)
    pub groups: Vec<SimulatedGroup>,
}

fn protocol_of(proto: u8) -> Option<Protocol> {
    Some(match proto {
        6 => Protocol::Tcp,
        17 => Protocol::Udp,
        1 => Protocol::Icmp,
        58 => Protocol::Icmpv6,
        _ => return None,
    })
}

fn passes(v: Verdict) -> bool {
    matches!(v, Verdict::Allow | Verdict::Observe)
}

/// 닿는 NIC 하나의 앞뒤 정책
struct Entry<'a> {
    before: Option<NicPolicy>,
    after: Option<NicPolicy>,
    before_groups: &'a [String],
    after_groups: &'a [String],
}

/// 한 쪽 판정: (판정, 판정한 규칙, 판정한 그룹 이름)
fn judge<'a>(
    side: &Side<'a>,
    policy: &Option<NicPolicy>,
    groups: &'a [String],
    dir: Direction,
    proto: Protocol,
    port: u16,
    peer: IpAddr,
) -> (Verdict, RuleRef, Option<&'a str>) {
    let Some(p) = policy else {
        return (Verdict::Observe, RuleRef::Observe, None);
    };
    let (tag, index) = p.decide(dir, proto, port, peer, &side.members);
    let group = match index.and_then(|i| p.origins.get(i)) {
        Some(RuleOrigin::Group { id, .. }) => side.group_name(*id),
        _ => groups.first().map(String::as_str),
    };
    (tag.verdict, tag.rule, group)
}

/// 기록된 흐름을 바뀌기 전·뒤 정책으로 판정한다(모듈 설명). 같은 입력은 같은 답(줄 차례와 상관없이 — 보이는 흐름은 수 큰
/// 것 → 열쇠 차례).
pub fn simulate(input: &SimulateInput<'_>) -> Simulation {
    let (b, a) = (Side::new(input.before), Side::new(input.after));
    let mut entries: HashMap<(Uuid, u16), Entry<'_>> = HashMap::new();
    let mut out = Simulation {
        nics: input.affected.len() as u32,
        ..Simulation::default()
    };
    for nic in input.affected {
        let Ok(index) = u16::try_from(nic.index) else {
            continue;
        };
        let (before_groups, after_groups) = (
            b.groups_of(b.vm(nic.vm), index.into()),
            a.groups_of(a.vm(nic.vm), index.into()),
        );
        entries.insert(
            (nic.vm, index),
            Entry {
                before: b.policy(before_groups),
                after: a.policy(after_groups),
                before_groups,
                after_groups,
            },
        );
        if !input.observed.contains_key(nic) {
            out.unobserved_nics += 1;
            if out.unobserved.len() < MAX_SHOWN_NICS {
                out.unobserved.push(FlowNic {
                    vm: nic.vm,
                    nic: index,
                });
            }
        }
    }
    let mut groups: BTreeMap<String, SimulatedGroup> = BTreeMap::new();
    for r in input.rows {
        let k = &r.key;
        let Some(e) = entries.get(&(k.vm, k.nic)) else {
            continue;
        };
        // 관측되지 않은 NIC의 줄(막힘만 기록한 관측 등)은 허용을 모르므로 셈하지 않는다(그 NIC는 모름).
        if !input.observed.contains_key(&NicRef {
            vm: k.vm,
            index: k.nic.into(),
        }) {
            continue;
        }
        let (Some(proto), Some(peer)) = (protocol_of(k.proto), k.peer) else {
            out.unknown += 1;
            continue;
        };
        let dir = match k.dir {
            FlowDir::In => Direction::In,
            FlowDir::Out => Direction::Out,
        };
        let (now, _, now_group) = judge(
            &b,
            &e.before,
            e.before_groups,
            dir,
            proto,
            k.port,
            peer.addr,
        );
        let (then, then_rule, then_group) =
            judge(&a, &e.after, e.after_groups, dir, proto, k.port, peer.addr);
        out.flows += 1;
        out.connections += r.count;
        let blocks = passes(now) && !passes(then);
        let frees = !passes(now) && passes(then);
        if !blocks && !frees {
            continue;
        }
        let name = then_group.or(now_group).unwrap_or_default();
        let g = groups
            .entry(name.to_string())
            .or_insert_with(|| SimulatedGroup {
                group: name.to_string(),
                ..SimulatedGroup::default()
            });
        if blocks {
            out.would_block += 1;
            g.would_block_flows += 1;
            g.would_block_connections += r.count;
            g.would_block.push(SimulatedFlow {
                record: r.clone(),
                now,
                then,
                then_rule,
            });
        } else {
            out.newly_allowed += 1;
            g.newly_allowed_flows += 1;
            g.newly_allowed_connections += r.count;
        }
    }
    for g in groups.values_mut() {
        g.would_block.sort_by(|x, y| {
            y.record
                .count
                .cmp(&x.record.count)
                .then_with(|| x.record.key.cmp(&y.record.key))
        });
        g.would_block.truncate(MAX_SHOWN_FLOWS);
    }
    out.groups = groups.into_values().collect();
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// 제안 → 바뀜

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SelectError {
    #[error("the suggestion has no group {0:?}")]
    UnknownGroup(String),
    #[error("the suggestion has no fix {0:?}")]
    UnknownFix(String),
    #[error(
        "group {0:?} has a rule whose remote group {1:?} is another suggested group that is not selected; select both"
    )]
    RemoteUnselected(String, String),
    #[error("security group {0:?} changed since the suggestion was computed; recompute it")]
    FixOutdated(String),
    #[error("nothing to apply: no group and no fix selected")]
    Nothing,
}

impl SelectError {
    /// API 오류 코드
    pub fn code(&self) -> &'static str {
        match self {
            SelectError::UnknownGroup(_) | SelectError::UnknownFix(_) => "bad_request",
            SelectError::RemoteUnselected(..) => "remote_group_unselected",
            SelectError::FixOutdated(_) => "suggestion_stale",
            SelectError::Nothing => "nothing_to_apply",
        }
    }
}

/// 제안에서 무엇을 쓸지(적용·돌려 보기 요청): 묶음 이름(`groups` — 없으면 모두)과 고치기 열쇠(`fixes` — 없으면 모두)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selection<'a> {
    pub groups: Option<&'a [String]>,
    pub fixes: Option<&'a [String]>,
    /// 새 그룹의 모드
    pub mode: SecurityGroupMode,
}

/// 고른 제안의 내용(적용 단계가 이 차례로 쓴다)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selected {
    /// 새 그룹(이름, 스펙 — 규칙 포함)
    pub groups: Vec<(String, SecurityGroupSpec)>,
    /// 고칠 기존 그룹(id, 이름, 고친 뒤 규칙, 고친 열쇠)
    pub fixes: Vec<FixedGroup>,
    /// 새 그룹을 걸 NIC(VM, NIC, 그룹 이름) — 그룹 없던 NIC만
    pub nics: Vec<(Uuid, u16, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedGroup {
    pub id: Uuid,
    pub name: String,
    /// 지금 규칙(고치기 전 — 되돌림)
    pub before: Vec<Rule>,
    pub rules: Vec<Rule>,
    pub keys: Vec<String>,
}

impl Selected {
    /// 돌려 보기 바뀜
    pub fn change(&self, world: &World<'_>) -> PolicyChange {
        let mut groups: Vec<GroupChange> = self
            .groups
            .iter()
            .map(|(name, spec)| GroupChange {
                name: name.clone(),
                spec: spec.clone(),
            })
            .collect();
        for f in &self.fixes {
            if let Some(g) = world.groups.iter().find(|g| g.id == f.id) {
                groups.push(GroupChange {
                    name: g.name.clone(),
                    spec: SecurityGroupSpec {
                        rules: f.rules.clone(),
                        ..g.spec.clone()
                    },
                });
            }
        }
        PolicyChange {
            groups,
            nics: self
                .nics
                .iter()
                .map(|(vm, nic, g)| NicChange {
                    vm: *vm,
                    nic: *nic,
                    security_groups: vec![g.clone()],
                })
                .collect(),
        }
    }
}

/// 기존 그룹 규칙에 고치기를 얹는다(뒤 순번부터 — 앞 순번이 밀리지 않게). 규칙이 셈할 때와 다르면 [`SelectError::FixOutdated`].
fn fixed_rules(group: &SecurityGroup, fixes: &[&SuggestedFix]) -> Result<Vec<Rule>, SelectError> {
    let mut rules = group.spec.rules.clone();
    let mut sorted: Vec<&&SuggestedFix> = fixes.iter().collect();
    sorted.sort_by_key(|f| std::cmp::Reverse(f.index));
    let mut last = None;
    for f in sorted {
        let i = f.index as usize;
        if rules.get(i) != Some(&f.rule) || last == Some(i) {
            return Err(SelectError::FixOutdated(group.name.clone()));
        }
        last = Some(i);
        match f.kind {
            FixKind::Narrow => {
                rules.splice(i..=i, f.replacement.iter().cloned());
            }
            FixKind::Remove => {
                rules.remove(i);
            }
        }
    }
    Ok(rules)
}

/// 제안에서 고른 것을 적용할 내용으로(새 그룹 스펙·고친 규칙·걸 NIC). 고른 묶음의 규칙이 고르지 않은 새 그룹을 원격
/// 그룹으로 가리키면 거절한다(만들 수 없음).
pub fn suggestion_change(
    out: &SuggestOutput,
    world: &World<'_>,
    sel: &Selection<'_>,
) -> Result<Selected, SelectError> {
    if let Some(names) = sel.groups
        && let Some(n) = names
            .iter()
            .find(|n| !out.groups.iter().any(|g| &g.name == *n))
    {
        return Err(SelectError::UnknownGroup(n.clone()));
    }
    if let Some(keys) = sel.fixes
        && let Some(k) = keys
            .iter()
            .find(|k| !out.fixes.iter().any(|f| &f.key == *k))
    {
        return Err(SelectError::UnknownFix(k.clone()));
    }
    let chosen: Vec<_> = out
        .groups
        .iter()
        .filter(|g| sel.groups.is_none_or(|n| n.contains(&g.name)))
        .collect();
    let new_names: BTreeSet<&str> = out
        .groups
        .iter()
        .map(|g| g.security_group.as_str())
        .collect();
    let chosen_names: BTreeSet<&str> = chosen.iter().map(|g| g.security_group.as_str()).collect();
    let mut selected = Selected::default();
    for (name, mut spec) in crate::flow_suggest::group_specs(out) {
        if !chosen_names.contains(name.as_str()) {
            continue;
        }
        if let Some(r) = spec.rules.iter().find_map(|r| {
            r.remote_group
                .as_deref()
                .filter(|g| new_names.contains(g) && !chosen_names.contains(g))
        }) {
            return Err(SelectError::RemoteUnselected(name, r.to_string()));
        }
        spec.mode = sel.mode;
        selected.groups.push((name, spec));
    }
    for g in &chosen {
        for m in &g.members {
            for nic in &m.nics {
                selected.nics.push((m.vm, *nic, g.security_group.clone()));
            }
        }
    }
    let mut by_group: BTreeMap<Uuid, Vec<&SuggestedFix>> = BTreeMap::new();
    for f in out
        .fixes
        .iter()
        .filter(|f| sel.fixes.is_none_or(|k| k.contains(&f.key)))
    {
        by_group.entry(f.group_id).or_default().push(f);
    }
    for (id, fixes) in by_group {
        let group = world
            .groups
            .iter()
            .find(|g| g.id == id)
            .ok_or_else(|| SelectError::FixOutdated(fixes[0].group.clone()))?;
        selected.fixes.push(FixedGroup {
            id,
            name: group.name.clone(),
            before: group.spec.rules.clone(),
            rules: fixed_rules(group, &fixes)?,
            keys: fixes.iter().map(|f| f.key.clone()).collect(),
        });
    }
    if selected.groups.is_empty() && selected.fixes.is_empty() {
        return Err(SelectError::Nothing);
    }
    Ok(selected)
}

mod path;
pub use path::{PathCheck, PathEnd, PathError, PathResult, PathSide, check_path};

#[cfg(test)]
mod tests;
