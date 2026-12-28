//! 흐름 관측 범위(계획 89 §5, 기능 `flow-observe`): Kind `FlowWatch`는 "이 범위의 VM NIC에서 새 연결을 언제까지 기록한다"를
//! Raft에 둔다. 범위는 켤 때가 아니라 **늘 다시 셈**한다(폴더에 새로 든 VM도 관측). NIC 하나라도 덮는 관측이 있으면 그 NIC는
//! 관측 NIC다([`observed_nics`]). 수집(단순 NIC nftables·SDN NIC OVN)은 노드 방화벽 에이전트·리더 `OvnSync`가 이 셈을 따른다
//! (89-3·89-4).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::folder::Folder;
use crate::network::{Network, USER_NETWORK};
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::security_group::SecurityGroup;
use crate::vm::{NicSpec, Vm};

/// 관측 수 상한(끝나지 않은 것)
pub const MAX_FLOW_WATCHES: usize = 64;
/// 남겨 둔 끝난 관측까지 센 관측 수 상한(만들기만 — 끝난 관측은 7일 남으므로 짧은 관측을 되풀이해 쌓지 못하게)
pub const MAX_STORED_FLOW_WATCHES: usize = 4 * MAX_FLOW_WATCHES;
/// 끝나지 않은 관측이 덮는 NIC 합(겹치면 하나)의 상한
pub const MAX_OBSERVED_NICS: usize = 5_000;
/// `until`을 주지 않았을 때의 관측 기간(7일 — 설계 §18 물음 2)
pub const DEFAULT_WATCH_SECS: u64 = 7 * 86_400;
/// 관측 기간 상한(만들거나 늘리는 때부터 30일)
pub const MAX_WATCH_SECS: u64 = 30 * 86_400;
/// 끝난 관측을 지우기 전에 남겨 두는 시간(리더 정리)
pub const EXPIRED_KEEP_SECS: u64 = 7 * 86_400;
/// 범위 `vms`의 VM 수 상한
pub const MAX_SCOPE_VMS: usize = 1_000;
/// 범위 `labels`의 쌍 수 상한
pub const MAX_SCOPE_LABELS: usize = 8;
/// 메모 글자 수 상한
pub const MAX_NOTE_CHARS: usize = 256;

/// 흐름 관측 하나(계획 89 §5.1)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FlowWatchSpec {
    /// 무엇을 관측하나(칸 하나만)
    pub scope: FlowWatchScope,
    /// 이 시각(유닉스 초)까지 관측한다. 만들거나 늘리는 때부터 30일 안.
    pub until: u64,
    /// 무엇을 기록하나(기본: 허용·막힘 둘 다)
    #[serde(default)]
    pub log: LogPolicy,
    /// 사람이 남기는 메모
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub note: Option<String>,
}

impl ResourceSpec for FlowWatchSpec {
    const KIND: Kind = Kind::FlowWatch;
    type Status = FlowWatchStatus;
}

pub type FlowWatch = Resource<FlowWatchSpec, FlowWatchStatus>;

/// 관측 범위: 아래 칸 중 **하나만** 준다. `vms`는 VM id, `folder`는 VM(또는 공간) 폴더 id(`recursive`면 하위 폴더도 —
/// 기본), `network`는 네트워크 id(그 네트워크에 붙은 NIC만), `security_group`은 그룹 id(그 그룹을 건 NIC만), `labels`는
/// 레이블이 모두 맞는 VM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FlowWatchScope {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vms: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<Uuid>,
    /// `folder`의 하위 폴더도(기본 참). `folder`가 없으면 쓰지 않는다.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub recursive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub network: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub security_group: Option<Uuid>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

/// 범위의 뜻(칸 하나)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeRef<'a> {
    Vms(&'a [Uuid]),
    Folder { id: Uuid, recursive: bool },
    Network(Uuid),
    SecurityGroup(Uuid),
    Labels(&'a BTreeMap<String, String>),
}

impl FlowWatchScope {
    /// 준 칸 하나(없거나 둘 이상이면 오류)
    pub fn kind(&self) -> Result<ScopeRef<'_>, FlowWatchError> {
        let mut found = vec![];
        if !self.vms.is_empty() {
            found.push(ScopeRef::Vms(&self.vms));
        }
        if let Some(id) = self.folder {
            found.push(ScopeRef::Folder {
                id,
                recursive: self.recursive,
            });
        }
        if let Some(id) = self.network {
            found.push(ScopeRef::Network(id));
        }
        if let Some(id) = self.security_group {
            found.push(ScopeRef::SecurityGroup(id));
        }
        if !self.labels.is_empty() {
            found.push(ScopeRef::Labels(&self.labels));
        }
        match found.as_slice() {
            [one] => Ok(*one),
            _ => Err(FlowWatchError::Scope),
        }
    }
}

/// 무엇을 기록하나. 허용만 끄면 막힌 것만(적용 뒤 지켜보기 — 계획 89 §9.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LogPolicy {
    /// 허용된 새 연결
    #[serde(default = "yes")]
    pub allowed: bool,
    /// 막힌(그리고 기록만 그룹에서 막힐 뻔한) 새 연결
    #[serde(default = "yes")]
    pub denied: bool,
}

impl Default for LogPolicy {
    fn default() -> Self {
        Self {
            allowed: true,
            denied: true,
        }
    }
}

impl LogPolicy {
    /// 둘을 합친다(NIC 하나를 여러 관측이 덮을 때)
    pub fn union(self, other: LogPolicy) -> LogPolicy {
        LogPolicy {
            allowed: self.allowed || other.allowed,
            denied: self.denied || other.denied,
        }
    }
}

/// 리더가 60초에 한 번(바뀔 때만) 쓰는 관측 상태
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct FlowWatchStatus {
    /// 지금 덮는 NIC 수
    pub nics: u32,
    /// 그 NIC의 VM이 있는 노드마다(노드 id 순)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<FlowWatchNode>,
    /// `until`이 지났다(기록하지 않는다 — 7일 뒤 지운다)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub expired: bool,
}

/// 관측 NIC가 있는 노드 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct FlowWatchNode {
    pub node: Uuid,
    pub nics: u32,
    /// 그 노드 수집기의 마지막 기록 시각(유닉스 밀리초 — 수집기가 생기면, 계획 89-3)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_record_ms: Option<u64>,
    /// 상한에 걸려 기록하지 못한 새 연결의 몫(백분율 — 수집기가 생기면, 계획 89-3)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sampled_pct: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FlowWatchError {
    #[error("give exactly one scope: vms, folder, network, security_group or labels")]
    Scope,
    #[error("scope.vms has more than {MAX_SCOPE_VMS} VMs")]
    TooManyVms,
    #[error("scope.vms lists VM {0} twice")]
    DuplicateVm(Uuid),
    #[error("scope.labels has more than {MAX_SCOPE_LABELS} labels")]
    TooManyLabels,
    #[error("scope.labels has an empty key")]
    EmptyLabel,
    #[error("log must record allowed or denied connections (or both)")]
    LogNothing,
    #[error("note is longer than {MAX_NOTE_CHARS} characters")]
    LongNote,
    #[error("until must be in the future")]
    UntilPast,
    #[error("until is more than 30 days away")]
    UntilTooFar,
}

impl FlowWatchScope {
    /// 모양 검사: 칸 하나만, VM·레이블 수 상한
    pub fn validate(&self) -> Result<(), FlowWatchError> {
        match self.kind()? {
            ScopeRef::Vms(vms) => {
                if vms.len() > MAX_SCOPE_VMS {
                    return Err(FlowWatchError::TooManyVms);
                }
                let mut seen = BTreeSet::new();
                if let Some(dup) = vms.iter().find(|id| !seen.insert(**id)) {
                    return Err(FlowWatchError::DuplicateVm(*dup));
                }
            }
            ScopeRef::Labels(labels) => {
                if labels.len() > MAX_SCOPE_LABELS {
                    return Err(FlowWatchError::TooManyLabels);
                }
                if labels.keys().any(|k| k.is_empty()) {
                    return Err(FlowWatchError::EmptyLabel);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl FlowWatchSpec {
    /// 모양 검사(시각과 무관한 것). `until`은 [`check_until`]이 만들기·늘리기 때 본다.
    pub fn validate(&self) -> Result<(), FlowWatchError> {
        self.scope.validate()?;
        if !self.log.allowed && !self.log.denied {
            return Err(FlowWatchError::LogNothing);
        }
        if self
            .note
            .as_ref()
            .is_some_and(|n| n.chars().count() > MAX_NOTE_CHARS)
        {
            return Err(FlowWatchError::LongNote);
        }
        Ok(())
    }

    /// `now`(유닉스 초)에 끝났나
    pub fn expired(&self, now: u64) -> bool {
        now >= self.until
    }
}

/// 만들기·늘리기의 `until`: `now` 뒤이고 `now`부터 30일 안
pub fn check_until(until: u64, now: u64) -> Result<(), FlowWatchError> {
    if until <= now {
        Err(FlowWatchError::UntilPast)
    } else if until > now + MAX_WATCH_SECS {
        Err(FlowWatchError::UntilTooFar)
    } else {
        Ok(())
    }
}

/// VM NIC 하나: VM id와 스펙의 NIC 순번(tap 이름 `tap_name(vm, index)`의 순번과 같다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NicRef {
    pub vm: Uuid,
    pub index: u32,
}

/// 범위를 셈하는 데 쓰는 클러스터 상태
#[derive(Debug, Clone, Copy)]
pub struct World<'a> {
    pub vms: &'a [Vm],
    pub folders: &'a [Folder],
    pub networks: &'a [Network],
    pub groups: &'a [SecurityGroup],
}

/// 폴더 `folder`가 `target`이거나(`recursive`면) 그 아래인지. 부모 고리가 꼬였으면(있을 수 없지만) 거기서 멈춘다.
fn within(
    parents: &HashMap<Uuid, Option<Uuid>>,
    folder: Option<Uuid>,
    target: Uuid,
    recursive: bool,
) -> bool {
    let mut at = folder;
    for _ in 0..=parents.len() {
        match at {
            Some(f) if f == target => return true,
            Some(f) if recursive => at = parents.get(&f).copied().flatten(),
            _ => return false,
        }
    }
    false
}

/// 범위 하나를 셈하는 데 미리 찾아 둔 것
struct Matcher<'a> {
    scope: ScopeRef<'a>,
    parents: HashMap<Uuid, Option<Uuid>>,
    /// 범위 `network`의 네트워크 이름
    network: Option<&'a str>,
    /// 범위 `security_group`의 그룹 이름
    group: Option<&'a str>,
}

impl<'a> Matcher<'a> {
    /// 범위가 가리키는 네트워크·그룹이 지워졌으면 없음(아무것도 덮지 않음)
    fn new(scope: &'a FlowWatchScope, world: &World<'a>) -> Option<Self> {
        let scope = scope.kind().ok()?;
        let parents = match scope {
            ScopeRef::Folder { .. } => world
                .folders
                .iter()
                .map(|f| (f.id, f.spec.parent))
                .collect(),
            _ => HashMap::new(),
        };
        let network = match scope {
            ScopeRef::Network(id) => {
                Some(world.networks.iter().find(|n| n.id == id)?.name.as_str())
            }
            _ => None,
        };
        let group = match scope {
            ScopeRef::SecurityGroup(id) => {
                Some(world.groups.iter().find(|g| g.id == id)?.name.as_str())
            }
            _ => None,
        };
        Some(Self {
            scope,
            parents,
            network,
            group,
        })
    }

    /// VM이 범위에 드나(네트워크·그룹 범위는 NIC가 정한다)
    fn vm(&self, vm: &Vm) -> bool {
        match self.scope {
            ScopeRef::Vms(ids) => ids.contains(&vm.id),
            ScopeRef::Folder { id, recursive } => {
                within(&self.parents, vm.spec.folder, id, recursive)
            }
            ScopeRef::Labels(labels) => labels.iter().all(|(k, v)| vm.labels.get(k) == Some(v)),
            ScopeRef::Network(_) | ScopeRef::SecurityGroup(_) => true,
        }
    }

    /// 범위에 든 VM의 NIC가 덮이나
    fn nic(&self, nic: &NicSpec) -> bool {
        nic.network != USER_NETWORK
            && self.network.is_none_or(|n| nic.network == n)
            && self
                .group
                .is_none_or(|g| nic.security_groups.iter().any(|s| s == g))
    }
}

/// 관측 하나가 지금 덮는 NIC(템플릿과 사용자 모드 NAT NIC는 뺀다 — 켤 수 없거나 브리지를 타지 않는다).
/// 범위가 가리키는 폴더·네트워크·그룹이 지워졌으면 비어 있다.
pub fn watch_nics(spec: &FlowWatchSpec, world: &World<'_>) -> BTreeSet<NicRef> {
    scope_nics(&spec.scope, world)
}

/// 범위 하나가 지금 덮는 NIC([`watch_nics`] — 포트 미러링의 출발도 같은 셈을 쓴다)
pub fn scope_nics(scope: &FlowWatchScope, world: &World<'_>) -> BTreeSet<NicRef> {
    let Some(m) = Matcher::new(scope, world) else {
        return BTreeSet::new();
    };
    let mut out = BTreeSet::new();
    for vm in world.vms.iter().filter(|vm| !vm.spec.template && m.vm(vm)) {
        for (index, nic) in vm.spec.nics.iter().enumerate() {
            if m.nic(nic) {
                out.insert(NicRef {
                    vm: vm.id,
                    index: index as u32,
                });
            }
        }
    }
    out
}

/// 지금(`now`, 유닉스 초) 관측 NIC와 그 기록 정책: 끝나지 않은 관측이 덮는 NIC(여럿이면 정책을 합침)와, 기록만(audit)
/// 그룹을 건 NIC(막힐 뻔한 것을 저절로 기록 — `denied`). `audit`은 그룹이 기록만 모드인지(계획 89-1
/// `SecurityGroupSpec.mode`)다. 집행 평면 둘(노드 nftables·리더 OVN)이 같은 답을 쓰므로 어떤 NIC가 언제 관측되는지가
/// Raft 상태 하나로 정해진다.
pub fn observed_nics(
    watches: &[FlowWatch],
    world: &World<'_>,
    audit: &dyn Fn(&SecurityGroup) -> bool,
    now: u64,
) -> BTreeMap<NicRef, LogPolicy> {
    let mut out: BTreeMap<NicRef, LogPolicy> = BTreeMap::new();
    for w in watches.iter().filter(|w| !w.spec.expired(now)) {
        for nic in watch_nics(&w.spec, world) {
            out.entry(nic)
                .and_modify(|p| *p = p.union(w.spec.log))
                .or_insert(w.spec.log);
        }
    }
    let audited: BTreeSet<&str> = world
        .groups
        .iter()
        .filter(|g| audit(g))
        .map(|g| g.name.as_str())
        .collect();
    if audited.is_empty() {
        return out;
    }
    let denied = LogPolicy {
        allowed: false,
        denied: true,
    };
    for vm in world.vms.iter().filter(|vm| !vm.spec.template) {
        for (index, nic) in vm.spec.nics.iter().enumerate() {
            if nic.network == USER_NETWORK
                || !nic
                    .security_groups
                    .iter()
                    .any(|g| audited.contains(g.as_str()))
            {
                continue;
            }
            out.entry(NicRef {
                vm: vm.id,
                index: index as u32,
            })
            .and_modify(|p| *p = p.union(denied))
            .or_insert(denied);
        }
    }
    out
}

/// 관측 하나의 상태(리더가 쓴다): 덮는 NIC 수, 노드마다 NIC 수(VM이 도는 노드, 없으면 배치된 노드 — 둘 다 없으면 노드
/// 줄에 넣지 않는다), 끝났나. 수집기 칸(`last_record_ms`·`sampled_pct`)은 `prev`의 같은 노드 값을 잇는다.
pub fn watch_status(
    spec: &FlowWatchSpec,
    world: &World<'_>,
    prev: &FlowWatchStatus,
    now: u64,
) -> FlowWatchStatus {
    let nics = watch_nics(spec, world);
    let place: HashMap<Uuid, Option<Uuid>> = world
        .vms
        .iter()
        .map(|vm| (vm.id, vm.status.node.or(vm.spec.node)))
        .collect();
    let mut per_node: BTreeMap<Uuid, u32> = BTreeMap::new();
    for nic in &nics {
        if let Some(node) = place.get(&nic.vm).copied().flatten() {
            *per_node.entry(node).or_default() += 1;
        }
    }
    FlowWatchStatus {
        nics: nics.len() as u32,
        nodes: per_node
            .into_iter()
            .map(|(node, nics)| {
                let old = prev.nodes.iter().find(|n| n.node == node);
                FlowWatchNode {
                    node,
                    nics,
                    last_record_ms: old.and_then(|n| n.last_record_ms),
                    sampled_pct: old.and_then(|n| n.sampled_pct),
                }
            })
            .collect(),
        expired: spec.expired(now),
    }
}

/// 노드 수집기 상태(노드 status `flows` — 계획 89-3)를 관측 상태의 노드 줄에 옮긴다. 수집기 상태가 없는 노드는 앞 값을
/// 그대로 둔다. 값은 노드 단위다(그 노드의 모든 관측 NIC에 걸친 마지막 기록·놓친 몫).
pub fn fill_collector(
    status: &mut FlowWatchStatus,
    nodes: &BTreeMap<Uuid, crate::flow::NodeFlows>,
) {
    for n in &mut status.nodes {
        if let Some(flows) = nodes.get(&n.node) {
            n.last_record_ms = flows.last_record_ms;
            n.sampled_pct = flows.sampled_pct;
        }
    }
}

/// 관측이 지금 덮는 VM(권한 확인용): VM 범위(`vms`·`folder`·`labels`)는 NIC가 없어도 그 VM(템플릿 포함 — 나중에 배포로
/// 켜질 수 있다), 네트워크·그룹 범위는 덮인 NIC가 있는 VM
pub fn watch_vms(spec: &FlowWatchSpec, world: &World<'_>) -> BTreeSet<Uuid> {
    let Some(m) = Matcher::new(&spec.scope, world) else {
        return BTreeSet::new();
    };
    let by_nic = matches!(m.scope, ScopeRef::Network(_) | ScopeRef::SecurityGroup(_));
    world
        .vms
        .iter()
        .filter(|vm| m.vm(vm) && (!by_nic || vm.spec.nics.iter().any(|n| m.nic(n))))
        .map(|vm| vm.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::folder::FolderSpec;
    use crate::network::NetworkSpec;
    use crate::security_group::SecurityGroupSpec;
    use crate::vm::VmSpec;

    const NOW: u64 = 1_000_000;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    /// VM 하나: NIC는 (네트워크, 그룹들)
    fn vm(n: u128, folder: Option<Uuid>, labels: &[(&str, &str)], nics: &[(&str, &[&str])]) -> Vm {
        let nics: Vec<_> = nics
            .iter()
            .map(|(net, groups)| json!({ "network": net, "model": "virtio", "security_groups": groups }))
            .collect();
        let spec: VmSpec = serde_json::from_value(json!({
            "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "nics": nics, "folder": folder,
        }))
        .unwrap();
        let mut vm = Resource::new(format!("vm-{n}"), spec);
        vm.id = id(n);
        vm.labels = labels
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        vm
    }

    fn folder(n: u128, parent: Option<u128>) -> Folder {
        let spec: FolderSpec = serde_json::from_value(
            json!({ "name": format!("f{n}"), "kind": "vm", "parent": parent.map(id) }),
        )
        .unwrap();
        let mut f = Resource::new(format!("f{n}"), spec);
        f.id = id(n);
        f
    }

    fn network(n: u128, name: &str) -> Network {
        let spec: NetworkSpec = serde_json::from_value(json!({ "bridge": "vmbr0" })).unwrap();
        let mut net = Resource::new(name, spec);
        net.id = id(n);
        net
    }

    fn group(n: u128, name: &str) -> SecurityGroup {
        let spec: SecurityGroupSpec = serde_json::from_value(json!({})).unwrap();
        let mut g = Resource::new(name, spec);
        g.id = id(n);
        g
    }

    fn watch(scope: serde_json::Value, until: u64, log: (bool, bool)) -> FlowWatch {
        let spec: FlowWatchSpec = serde_json::from_value(json!({
            "scope": scope, "until": until, "log": { "allowed": log.0, "denied": log.1 },
        }))
        .unwrap();
        Resource::new("w", spec)
    }

    fn nic(vm: u128, index: u32) -> NicRef {
        NicRef { vm: id(vm), index }
    }

    /// 세상: 폴더 100(/prod) ⊃ 101(/prod/web), 102(/dev). 네트워크 200 lan·201 db, 그룹 300 web·301 audit.
    /// VM 1(/prod, tier=web, lan[web]·db[]), 2(/prod/web, tier=db, db[audit]), 3(/dev, tier=web, lan[]·user),
    /// 4(루트, 템플릿, lan[web])
    struct Fixture {
        vms: Vec<Vm>,
        folders: Vec<Folder>,
        networks: Vec<Network>,
        groups: Vec<SecurityGroup>,
    }

    impl Fixture {
        fn new() -> Self {
            let mut template = vm(4, None, &[], &[("lan", &["web"])]);
            template.spec.template = true;
            Self {
                vms: vec![
                    vm(
                        1,
                        Some(id(100)),
                        &[("tier", "web")],
                        &[("lan", &["web"]), ("db", &[])],
                    ),
                    vm(2, Some(id(101)), &[("tier", "db")], &[("db", &["audit"])]),
                    vm(
                        3,
                        Some(id(102)),
                        &[("tier", "web")],
                        &[("lan", &[]), ("user", &[])],
                    ),
                    template,
                ],
                folders: vec![folder(100, None), folder(101, Some(100)), folder(102, None)],
                networks: vec![network(200, "lan"), network(201, "db")],
                groups: vec![group(300, "web"), group(301, "audit")],
            }
        }

        fn world(&self) -> World<'_> {
            World {
                vms: &self.vms,
                folders: &self.folders,
                networks: &self.networks,
                groups: &self.groups,
            }
        }
    }

    fn no_audit(_: &SecurityGroup) -> bool {
        false
    }

    fn audit_named(g: &SecurityGroup) -> bool {
        g.name == "audit"
    }

    /// 범위 다섯 × 그룹 있음/없음/기록만: 덮는 NIC(템플릿·사용자 NAT는 빠짐), 기록만 그룹의 NIC는 관측이 없어도 막힘만
    /// 기록, 관측이 겹치면 정책을 합친다.
    #[test]
    fn observed_nics_table() {
        let fx = Fixture::new();
        let w = fx.world();
        let all = (true, true);
        let cases: Vec<(serde_json::Value, Vec<NicRef>)> = vec![
            (
                json!({ "vms": [id(1), id(3)] }),
                vec![nic(1, 0), nic(1, 1), nic(3, 0)],
            ),
            (
                json!({ "folder": id(100) }),
                vec![nic(1, 0), nic(1, 1), nic(2, 0)],
            ),
            (
                json!({ "folder": id(100), "recursive": false }),
                vec![nic(1, 0), nic(1, 1)],
            ),
            (json!({ "network": id(200) }), vec![nic(1, 0), nic(3, 0)]),
            (json!({ "network": id(201) }), vec![nic(1, 1), nic(2, 0)]),
            (json!({ "security_group": id(300) }), vec![nic(1, 0)]),
            (json!({ "security_group": id(301) }), vec![nic(2, 0)]),
            (
                json!({ "labels": { "tier": "web" } }),
                vec![nic(1, 0), nic(1, 1), nic(3, 0)],
            ),
            // 없는 폴더·네트워크·그룹은 아무것도 덮지 않는다.
            (json!({ "folder": id(999) }), vec![]),
            (json!({ "network": id(999) }), vec![]),
            (json!({ "security_group": id(999) }), vec![]),
        ];
        for (scope, want) in cases {
            let watches = [watch(scope.clone(), NOW + 10, all)];
            let got = observed_nics(&watches, &w, &no_audit, NOW);
            assert_eq!(got.keys().copied().collect::<Vec<_>>(), want, "{scope}");
            assert!(got.values().all(|p| *p == LogPolicy::default()), "{scope}");
            let status = watch_status(&watches[0].spec, &w, &FlowWatchStatus::default(), NOW);
            assert_eq!(status.nics as usize, want.len(), "{scope}");
        }

        // 기록만 그룹(301)을 건 NIC는 관측 없이도 막힘만 기록한다.
        let got = observed_nics(&[], &w, &audit_named, NOW);
        assert_eq!(
            got,
            BTreeMap::from([(
                nic(2, 0),
                LogPolicy {
                    allowed: false,
                    denied: true
                }
            )])
        );
        // 막힘만 관측 + 기록만 그룹 + 둘 다 관측: 정책을 합친다.
        let watches = [
            watch(json!({ "folder": id(101) }), NOW + 10, (false, true)),
            watch(json!({ "vms": [id(1)] }), NOW + 10, (false, true)),
            watch(json!({ "network": id(200) }), NOW + 10, (true, false)),
        ];
        let got = observed_nics(&watches, &w, &audit_named, NOW);
        assert_eq!(
            got[&nic(2, 0)],
            LogPolicy {
                allowed: false,
                denied: true
            }
        );
        assert_eq!(got[&nic(1, 0)], LogPolicy::default());
        assert_eq!(
            got[&nic(1, 1)],
            LogPolicy {
                allowed: false,
                denied: true
            }
        );
        assert_eq!(
            got[&nic(3, 0)],
            LogPolicy {
                allowed: true,
                denied: false
            }
        );
        assert_eq!(got.len(), 4);
    }

    /// 범위는 켤 때가 아니라 늘 다시 셈한다: 폴더에 새로 든 VM도 덮고, 끝난 관측은 덮지 않는다.
    #[test]
    fn scope_follows_the_cluster_and_expires() {
        let mut fx = Fixture::new();
        let watches = [watch(json!({ "folder": id(100) }), NOW + 10, (true, true))];
        assert_eq!(
            observed_nics(&watches, &fx.world(), &no_audit, NOW).len(),
            3
        );
        // VM 3이 /dev에서 /prod/web으로 옮겨 온다.
        fx.vms[2].spec.folder = Some(id(101));
        let got = observed_nics(&watches, &fx.world(), &no_audit, NOW);
        assert!(got.contains_key(&nic(3, 0)) && got.len() == 4, "{got:?}");
        // 끝난 관측
        assert!(observed_nics(&watches, &fx.world(), &no_audit, NOW + 10).is_empty());
        let status = watch_status(
            &watches[0].spec,
            &fx.world(),
            &FlowWatchStatus::default(),
            NOW + 10,
        );
        assert!(status.expired);
        assert!(!watch_status(&watches[0].spec, &fx.world(), &status, NOW).expired);
    }

    /// 노드마다 NIC 수(도는 노드, 없으면 배치 노드), 수집기 칸은 앞 값을 잇는다. 권한 확인용 VM 목록은 VM 범위면 NIC가
    /// 없어도 든다.
    #[test]
    fn status_counts_nodes_and_vms() {
        let mut fx = Fixture::new();
        fx.vms[0].status.node = Some(id(900));
        fx.vms[1].spec.node = Some(id(901));
        fx.vms[1].status.node = Some(id(900));
        fx.vms[2].spec.node = Some(id(901));
        let spec = watch(
            json!({ "labels": { "tier": "web" } }),
            NOW + 1,
            (true, true),
        )
        .spec;
        let prev = FlowWatchStatus {
            nics: 0,
            nodes: vec![FlowWatchNode {
                node: id(900),
                nics: 9,
                last_record_ms: Some(5),
                sampled_pct: Some(3),
            }],
            expired: false,
        };
        let status = watch_status(&spec, &fx.world(), &prev, NOW);
        assert_eq!(status.nics, 3);
        assert_eq!(
            status.nodes,
            vec![
                FlowWatchNode {
                    node: id(900),
                    nics: 2,
                    last_record_ms: Some(5),
                    sampled_pct: Some(3)
                },
                FlowWatchNode {
                    node: id(901),
                    nics: 1,
                    ..Default::default()
                },
            ]
        );
        // 계획 89-3: 노드 수집기 상태가 있는 노드만 그 값으로 바꾼다.
        let mut filled = status.clone();
        let flows = BTreeMap::from([(
            id(901),
            crate::flow::NodeFlows {
                last_record_ms: Some(77),
                sampled_pct: Some(0),
                ..Default::default()
            },
        )]);
        fill_collector(&mut filled, &flows);
        assert_eq!(filled.nodes[0], status.nodes[0]);
        assert_eq!(
            (filled.nodes[1].last_record_ms, filled.nodes[1].sampled_pct),
            (Some(77), Some(0))
        );
        let spec = watch(json!({ "vms": [id(4), id(2)] }), NOW + 1, (true, true)).spec;
        assert_eq!(
            watch_vms(&spec, &fx.world()),
            BTreeSet::from([id(2), id(4)])
        );
        let spec = watch(json!({ "security_group": id(300) }), NOW + 1, (true, true)).spec;
        assert_eq!(
            watch_vms(&spec, &fx.world()),
            BTreeSet::from([id(1), id(4)])
        );
    }

    /// 모양 검사: 범위는 칸 하나, 기록은 하나 이상, 기간은 앞으로 30일 안. JSON 왕복과 기본값.
    #[test]
    fn validation_and_json() {
        let ok = watch(json!({ "vms": [id(1)] }), NOW + 1, (true, true)).spec;
        assert!(ok.validate().is_ok());
        let bad = |scope: serde_json::Value| FlowWatchSpec {
            scope: serde_json::from_value(scope).unwrap(),
            ..ok.clone()
        };
        assert_eq!(bad(json!({})).validate(), Err(FlowWatchError::Scope));
        assert_eq!(
            bad(json!({ "vms": [id(1)], "folder": id(2) })).validate(),
            Err(FlowWatchError::Scope)
        );
        assert_eq!(
            bad(json!({ "vms": [id(1), id(1)] })).validate(),
            Err(FlowWatchError::DuplicateVm(id(1)))
        );
        assert_eq!(
            bad(json!({ "labels": { "": "x" } })).validate(),
            Err(FlowWatchError::EmptyLabel)
        );
        let nothing = FlowWatchSpec {
            log: LogPolicy {
                allowed: false,
                denied: false,
            },
            ..ok.clone()
        };
        assert_eq!(nothing.validate(), Err(FlowWatchError::LogNothing));
        let long = FlowWatchSpec {
            note: Some("가".repeat(MAX_NOTE_CHARS + 1)),
            ..ok.clone()
        };
        assert_eq!(long.validate(), Err(FlowWatchError::LongNote));
        assert_eq!(check_until(NOW, NOW), Err(FlowWatchError::UntilPast));
        assert_eq!(check_until(NOW + MAX_WATCH_SECS, NOW), Ok(()));
        assert_eq!(
            check_until(NOW + MAX_WATCH_SECS + 1, NOW),
            Err(FlowWatchError::UntilTooFar)
        );

        // 기본값: 하위 폴더 포함, 허용·막힘 둘 다. 기본값은 쓰지 않는다.
        let spec: FlowWatchSpec =
            serde_json::from_value(json!({ "scope": { "folder": id(7) }, "until": 9 })).unwrap();
        assert_eq!(
            spec.scope.kind(),
            Ok(ScopeRef::Folder {
                id: id(7),
                recursive: true
            })
        );
        assert_eq!(spec.log, LogPolicy::default());
        assert_eq!(
            serde_json::to_value(&spec).unwrap(),
            json!({ "scope": { "folder": id(7) }, "until": 9, "log": { "allowed": true, "denied": true } })
        );
        assert!(
            serde_json::from_value::<FlowWatchSpec>(json!({ "scope": {}, "until": 1, "x": 1 }))
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(FlowWatchStatus::default()).unwrap(),
            json!({ "nics": 0 })
        );
    }
}
