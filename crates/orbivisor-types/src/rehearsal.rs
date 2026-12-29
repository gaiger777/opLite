//! 변경 예행(계획 180) — `POST /rehearsals`의 몸과 답, 기록을 줄로 모으고 결론을 내는 순수 함수.
//!
//! 한 연결은 보낸 NIC의 `out`과 받은 NIC의 `in`에 따로 기록될 수 있다. [`Lines`]가 (보낸 주소, 받은 주소, 프로토콜, 포트)로
//! 모으며 두 쪽의 수는 더하지 않고 큰 쪽을 쓴다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::floating_ip::FloatingIpSpec;
use crate::flow::{FlowDir, FlowRecord, PeerKind, PeerRef};
use crate::flow_simulate::PolicyChange;
use crate::flow_suggest::Window;
use crate::load_balancer::LoadBalancerSpec;
use crate::net_path::CutReason;
use crate::router::RouterSpec;
use crate::security_group::Cidr;
use crate::simulate::{HaReadiness, SimRefused};

/// 한 요청의 바뀜 수 상한
pub const MAX_CHANGES: usize = 16;
/// 목록마다 보이는 줄 수(수 큰 것부터 — 나머지는 `more`)
pub const MAX_LINES: usize = 200;

/// `POST /rehearsals`의 몸
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RehearsalRequest {
    /// 차례대로 쌓는 바뀜(1~16)
    pub changes: Vec<Change>,
    /// 볼 흐름의 기간(유닉스 초). 없으면 지금까지 7일.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub window: Option<Window>,
}

/// 바뀜 하나. 저장할 스펙 전체를 주고, 스펙이 없으면 지우기다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = RehearsalChange))]
#[serde(rename_all = "snake_case")]
pub enum Change {
    NodeOff(NodeOff),
    SecurityGroups(PolicyChange),
    Router(RouterChange),
    FloatingIp(FloatingIpChange),
    LoadBalancer(LoadBalancerChange),
}

/// 노드를 비우고 끈다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodeOff {
    /// 노드 이름이나 id
    pub node: String,
    /// 클러스터에서 뺀다(돌아오지 않는다).
    #[serde(default)]
    pub remove: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RouterChange {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<RouterSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FloatingIpChange {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<FloatingIpSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LoadBalancerChange {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<LoadBalancerSpec>,
}

/// 노드를 끌 때 VM 하나에 생기는 일
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// 켜진 채 옮겨진다.
    Moves,
    /// 옮기지 못해 멈춘다.
    Stops,
    /// 꺼진 채 빼는 노드에 남는다.
    LeftBehind,
    /// 돌지만 이중화를 잃는다.
    Unprotected,
    /// 돌지만(또는 옮겨지지만) 그 노드에 꽂힌 USB 장치를 잃는다(계획 187).
    LosesUsb,
}

impl Effect {
    pub fn harms(self) -> bool {
        self != Effect::Moves
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmEffect {
    pub vm: Uuid,
    pub vm_name: String,
    pub effect: Effect,
    /// 가는 노드
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub to: Option<String>,
    /// 옮기지 못하는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<SimRefused>,
}

/// 통신의 한쪽 끝
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowEnd {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default, value_type = String, example = "10.0.0.5/32"))]
    pub address: Option<Cidr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub peer: Option<PeerRef>,
    /// 볼 수 있는 VM·라우터·LB의 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub name: Option<String>,
}

/// 통신 한 줄(새 연결을 건 쪽 → 받은 쪽)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowLine {
    pub from: FlowEnd,
    pub to: FlowEnd,
    /// IP 프로토콜 번호
    pub proto: u8,
    /// tcp·udp는 목적지 포트, icmp는 형
    pub port: u16,
    /// 기간의 새 연결 수
    pub count: u64,
    /// 마지막 기록(유닉스 밀리초)
    pub last_ms: i64,
    /// 끊기는 까닭(`cut`에만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<CutReason>,
}

/// 지금 저장하면 거절될 까닭
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Refusal {
    /// `changes`의 순번(0부터)
    pub change: u32,
    pub code: String,
    pub message: String,
}

/// 알 수 없는 것
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Unknowns {
    /// 바뀜이 닿지만 기간에 관측되지 않은 NIC
    pub unobserved_nics: u64,
    /// 바뀜이 닿지만 기간의 일부만 관측된 NIC(그 전의 통신은 모름)
    pub partly_observed_nics: u64,
    /// 바뀜이 닿지만 흐름을 볼 권한이 없는 VM의 NIC(셈하지 않음)
    pub hidden_nics: u64,
    /// 바뀐 LB 가운데 관측할 수 없는 구성원(VM NIC가 아닌 주소)이 있는 것
    pub unrecorded_lbs: u64,
    /// 길을 정할 수 없는 흐름 줄
    pub flows: u64,
    /// 답하지 않은 노드
    pub incomplete_nodes: Vec<String>,
    /// 기록 일부가 상한으로 빠졌거나 기간의 앞이 보존 기간을 넘음
    pub truncated: bool,
}

impl Unknowns {
    pub fn any(&self) -> bool {
        *self != Unknowns::default()
    }
}

/// 결론
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RehearsalVerdict {
    /// 끊기거나 멈추는 것이 없고 모르는 것도 없다.
    Clear,
    /// 끊기는 것은 보지 못했으나 모르는 것이 있다.
    Partial,
    /// 끊김·다시 맺기·멈춤·이중화 잃음·저장 거절이 있다.
    Impact,
}

/// `POST /rehearsals`의 답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Rehearsal {
    /// 셈한 상태의 리비전
    pub revision: u64,
    pub window: Window,
    pub verdict: RehearsalVerdict,
    pub refused: Vec<Refusal>,
    /// 끊길 통신
    pub cut: Vec<FlowLine>,
    /// 이어지지만 지금의 연결은 다시 맺어야 하는 통신
    pub changed: Vec<FlowLine>,
    /// 상한을 넘어 `cut`·`changed`에서 뺀 줄 수
    pub more: u64,
    /// 새로 열리는 흐름 줄 수(보안 그룹)
    pub opened: u64,
    pub vms: Vec<VmEffect>,
    /// 볼 수 없는 VM이라 `vms`에서 뺀 수
    pub hidden_vms: u32,
    /// 그 가운데 멈추거나 남거나 이중화를 잃는 수
    pub hidden_harmed: u32,
    /// 끝 상태의 N+1 판정(노드를 끌 때, 루트 `cluster.read`가 있을 때만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub readiness: Option<HaReadiness>,
    pub unknown: Unknowns,
}

impl Rehearsal {
    /// 다른 칸으로 결론을 낸다.
    pub fn judge(&self) -> RehearsalVerdict {
        if !self.refused.is_empty()
            || !self.cut.is_empty()
            || !self.changed.is_empty()
            || self.more > 0
            || self.vms.iter().any(|v| v.effect.harms())
            || self.hidden_harmed > 0
        {
            RehearsalVerdict::Impact
        } else if self.unknown.any() || self.hidden_vms > 0 {
            RehearsalVerdict::Partial
        } else {
            RehearsalVerdict::Clear
        }
    }
}

/// 기록을 줄로 모은다.
#[derive(Default)]
pub struct Lines {
    lines: BTreeMap<LineKey, (FlowLine, [u64; 2])>,
}

type LineKey = (String, String, u8, u16);

impl Lines {
    /// 기록 `r`을 더한다. `own`은 기록한 NIC의 끝이다.
    pub fn add(&mut self, r: &FlowRecord, own: FlowEnd, reason: Option<CutReason>) {
        let peer = FlowEnd {
            address: r.key.peer,
            peer: r.peer_ref.clone(),
            name: None,
        };
        let (from, to, side) = match r.key.dir {
            FlowDir::Out => (own, peer, 0),
            FlowDir::In => (peer, own, 1),
        };
        let key = |e: &FlowEnd| match (&e.address, &e.peer) {
            (Some(a), _) => a.to_string(),
            (None, Some(p)) => format!("{:?}/{:?}", p.id, p.nic),
            (None, None) => String::new(),
        };
        let (line, sides) = self
            .lines
            .entry((key(&from), key(&to), r.key.proto, r.key.port))
            .or_insert_with(|| {
                let line = FlowLine {
                    from: from.clone(),
                    to: to.clone(),
                    proto: r.key.proto,
                    port: r.key.port,
                    count: 0,
                    last_ms: r.last_ms,
                    reason,
                };
                (line, [0, 0])
            });
        // 기록한 쪽이 자기를 더 잘 안다(상대로는 못 푼 VM도 자기 기록에는 있다).
        let better = |have: &mut FlowEnd, new: FlowEnd| {
            if have.peer.as_ref().is_none_or(|p| p.kind != PeerKind::Vm) && new.peer.is_some() {
                *have = new;
            }
        };
        better(&mut line.from, from);
        better(&mut line.to, to);
        sides[side] += r.count;
        line.count = sides[0].max(sides[1]);
        line.last_ms = line.last_ms.max(r.last_ms);
    }

    /// 수 큰 것부터 `MAX_LINES`줄과 나머지 수
    pub fn finish(self) -> (Vec<FlowLine>, u64) {
        let mut lines: Vec<FlowLine> = self.lines.into_values().map(|(l, _)| l).collect();
        lines.sort_by_key(|l| (std::cmp::Reverse(l.count), std::cmp::Reverse(l.last_ms)));
        let more = lines.len().saturating_sub(MAX_LINES);
        lines.truncate(MAX_LINES);
        (lines, more as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{FlowKey, RuleRef, Verdict};

    fn record(dir: FlowDir, peer: &str, count: u64) -> FlowRecord {
        FlowRecord {
            key: FlowKey {
                vm: Uuid::from_u128(1),
                nic: 0,
                dir,
                peer: Some(peer.parse().unwrap()),
                proto: 6,
                port: 5432,
                verdict: Verdict::Allow,
                rule: RuleRef::DefaultIn,
            },
            count,
            first_ms: 1,
            last_ms: count as i64,
            peer_ref: None,
            sampled: false,
            folded: false,
        }
    }

    fn own(address: &str, id: u128) -> FlowEnd {
        FlowEnd {
            address: Some(address.parse().unwrap()),
            peer: Some(PeerRef {
                kind: PeerKind::Vm,
                id: Some(Uuid::from_u128(id)),
                nic: Some(0),
            }),
            name: None,
        }
    }

    #[test]
    fn lines_merge_both_sides() {
        let mut l = Lines::default();
        let (a, b) = ("10.0.0.1/32", "10.0.0.2/32");
        let cut = Some(CutReason::NoRoute);
        l.add(&record(FlowDir::Out, b, 4), own(a, 1), cut);
        l.add(&record(FlowDir::Out, b, 3), own(a, 1), cut);
        l.add(&record(FlowDir::In, a, 5), own(b, 2), cut);
        l.add(&record(FlowDir::Out, "10.0.0.3/32", 1), own(a, 1), cut);
        let (lines, more) = l.finish();
        assert_eq!((lines.len(), more), (2, 0));
        assert_eq!((lines[0].count, lines[0].last_ms), (7, 5));
        assert_eq!(lines[0].from, own(a, 1));
        assert_eq!(lines[0].to, own(b, 2));
        assert_eq!(lines[0].reason, cut);
    }

    #[test]
    fn verdict_needs_everything_known() {
        let mut r = Rehearsal {
            revision: 1,
            window: Window { from: 0, to: 1 },
            verdict: RehearsalVerdict::Clear,
            refused: vec![],
            cut: vec![],
            changed: vec![],
            more: 0,
            opened: 0,
            vms: vec![],
            hidden_vms: 0,
            hidden_harmed: 0,
            readiness: None,
            unknown: Unknowns::default(),
        };
        assert_eq!(r.judge(), RehearsalVerdict::Clear);
        r.unknown.hidden_nics = 1;
        assert_eq!(r.judge(), RehearsalVerdict::Partial);
        r.unknown = Unknowns::default();
        r.hidden_vms = 1;
        assert_eq!(r.judge(), RehearsalVerdict::Partial);
        r.hidden_harmed = 1;
        assert_eq!(r.judge(), RehearsalVerdict::Impact);
        r.hidden_harmed = 0;
        let mut l = Lines::default();
        l.add(
            &record(FlowDir::Out, "10.0.0.2/32", 1),
            own("10.0.0.1/32", 1),
            None,
        );
        r.changed = l.finish().0;
        assert_eq!(r.judge(), RehearsalVerdict::Impact);
    }
}
