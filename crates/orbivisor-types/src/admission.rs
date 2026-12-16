//! 라이브 마이그레이션 입장 제어(계획 118 — 설계 2026-12-17 §4 "동시 라이브 마이그레이션과 속도 보장").
//!
//! 이동망 링크(노드마다)를 보내기 칸 `send`개와 받기 칸 `receive`개로 나눈다: 칸 하나 = 링크 속도 × 사용 비율 ÷ 칸 수. 이동
//! 하나는 원본의 보내기 칸과 대상의 받기 칸을 잡는다 — 보통 하나씩, VM의 더러워지는 속도(dirty rate) × 1.5가 칸 하나보다 크면
//! 그만큼 여럿. 잡은 칸의 합이 그 이동의 몫이고 대역폭 상한이다. 그래서 링크마다 몫의 합이 링크 × 비율을 넘지 않고, 시작한
//! 이동은 늘 제 몫을 받는다("시작하면 끝날 수 있는 것만 시작"). 몫이 링크 전부로도 모자란 VM은 양쪽의 칸을 모두 잡고 혼자
//! 간다(auto-converge, 허용하면 post-copy). 줄 순서는 HA 우선순위 높은 VM, 메모리 작은 VM, 먼저 낸 Task.
//!
//! [`grant`]는 순수 함수다. 모든 노드가 같은 Raft 상태로 같은 답을 얻으므로 원본 노드의 Task가 스스로 자기 차례를 안다.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 노드당 동시 보내기 수의 기본값
pub const DEFAULT_SEND: u8 = 2;
/// 노드당 동시 받기 수의 기본값
pub const DEFAULT_RECEIVE: u8 = 2;
/// 이동망 대역폭 사용 비율(%)의 기본값
pub const DEFAULT_BANDWIDTH_PCT: u8 = 80;
/// 노드가 링크 속도를 알리지 않았을 때 어림하는 속도(Mb/s)
pub const ASSUMED_LINK_MBPS: u32 = 1000;
/// 노드당 동시 보내기·받기 수의 최댓값
pub const MAX_PER_NODE: u8 = 16;
/// 클러스터 전체 동시 수의 최댓값
pub const MAX_CLUSTER: u16 = 256;
/// 몫이 dirty rate의 이만큼(분수 3/2)은 돼야 시작한다.
pub const DIRTY_MARGIN: (u64, u64) = (3, 2);
/// 메모리를 다 보낸 뒤 마무리(스위치오버·확정)에 드는 어림 시간(초)
pub const FINISH_SECS: u64 = 2;

/// 라이브 마이그레이션 설정(클러스터 설정 `migration`). 모든 칸이 기본값이면 쓰지 않는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MigrationSettings {
    /// 이동망: 클러스터 링크 가운데 이 CIDR(`10.0.1.0/24`) 안의 주소로 보낸다. 없으면 지금 쓰는 클러스터 링크다. 노드 인증서에
    /// 이름이 있는 클러스터 링크만 쓸 수 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub network: Option<String>,
    /// 이동망 링크 속도(Mb/s, 100~400000). 없으면 노드가 알린 인터페이스 속도, 모르면 1000으로 어림한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 100, maximum = 400000)
    )]
    pub link_mbps: Option<u32>,
    /// 노드당 동시 보내기 수(1~16, 기본 2)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default = 2, minimum = 1, maximum = 16)
    )]
    pub send: Option<u8>,
    /// 노드당 동시 받기 수(1~16, 기본 2)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default = 2, minimum = 1, maximum = 16)
    )]
    pub receive: Option<u8>,
    /// 클러스터 전체 동시 수(1~256). 없으면 노드 수다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 1, maximum = 256)
    )]
    pub cluster: Option<u16>,
    /// 이동망 대역폭 가운데 이동이 쓰는 비율(%, 10~100, 기본 80)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default = 80, minimum = 10, maximum = 100)
    )]
    pub bandwidth_pct: Option<u8>,
    /// 몫이 링크 전부로도 모자란 VM(auto-converge로도 수렴하지 않음)을 post-copy로 마무리한다. 디스크를 복사하지 않는 이동만,
    /// 받는 노드도 이 기능을 알 때만이다. post-copy 중 링크가 끊기면 VM을 잃을 수 있어 기본은 끔이다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub post_copy: bool,
}

/// 설정 검증 오류
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MigrationSettingsError {
    #[error("migration.network must be an IPv4 or IPv6 CIDR such as 10.0.1.0/24")]
    Network,
    #[error("migration.link_mbps must be 100-400000")]
    Link,
    #[error("migration.send and migration.receive must be 1-16")]
    PerNode,
    #[error("migration.cluster must be 1-256")]
    Cluster,
    #[error("migration.bandwidth_pct must be 10-100")]
    Pct,
}

impl MigrationSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), MigrationSettingsError> {
        if let Some(n) = &self.network
            && parse_cidr(n).is_none()
        {
            return Err(MigrationSettingsError::Network);
        }
        if self
            .link_mbps
            .is_some_and(|m| !(100..=400_000).contains(&m))
        {
            return Err(MigrationSettingsError::Link);
        }
        let per_node = |v: Option<u8>| v.is_some_and(|v| !(1..=MAX_PER_NODE).contains(&v));
        if per_node(self.send) || per_node(self.receive) {
            return Err(MigrationSettingsError::PerNode);
        }
        if self
            .cluster
            .is_some_and(|c| !(1..=MAX_CLUSTER).contains(&c))
        {
            return Err(MigrationSettingsError::Cluster);
        }
        if self.bandwidth_pct.is_some_and(|p| !(10..=100).contains(&p)) {
            return Err(MigrationSettingsError::Pct);
        }
        Ok(())
    }

    /// 쓰는 한도. `nodes`는 위트니스가 아닌 노드 수(클러스터 동시 수의 기본값)다. 범위 밖 값은 기본값으로 본다.
    pub fn limits(&self, nodes: usize) -> Limits {
        let per_node = |v: Option<u8>, d: u8| {
            u32::from(v.filter(|v| (1..=MAX_PER_NODE).contains(v)).unwrap_or(d))
        };
        Limits {
            send: per_node(self.send, DEFAULT_SEND),
            receive: per_node(self.receive, DEFAULT_RECEIVE),
            cluster: self
                .cluster
                .filter(|c| (1..=MAX_CLUSTER).contains(c))
                .map_or(nodes.max(1) as u32, u32::from),
            pct: u32::from(
                self.bandwidth_pct
                    .filter(|p| (10..=100).contains(p))
                    .unwrap_or(DEFAULT_BANDWIDTH_PCT),
            ),
        }
    }
}

/// CIDR(`a.b.c.d/n`, `x::/n`)을 (주소, 접두 길이)로. 틀리면 None
pub fn parse_cidr(s: &str) -> Option<(std::net::IpAddr, u8)> {
    let (ip, len) = s.split_once('/')?;
    let ip: std::net::IpAddr = ip.parse().ok()?;
    let len: u8 = len.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    (len <= max).then_some((ip, len))
}

/// `ip`가 CIDR `(net, len)` 안인지(주소 종류가 다르면 아님)
pub fn in_cidr(ip: std::net::IpAddr, (net, len): (std::net::IpAddr, u8)) -> bool {
    use std::net::IpAddr;
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = if len == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(len))
            };
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = if len == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(len))
            };
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

/// 쓰는 한도([`MigrationSettings::limits`])
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Limits {
    /// 노드당 보내기 칸 수
    pub send: u32,
    /// 노드당 받기 칸 수
    pub receive: u32,
    /// 클러스터 전체 동시 이동 수
    pub cluster: u32,
    /// 이동망 사용 비율(%)
    pub pct: u32,
}

/// Mb/s → 바이트/초
pub fn link_bytes(mbps: u32) -> u64 {
    u64::from(mbps) * 1_000_000 / 8
}

/// 칸 하나의 몫(바이트/초): 링크 × 비율 ÷ 칸 수
pub fn slot_bps(link_bps: u64, pct: u32, slots: u32) -> u64 {
    link_bps * u64::from(pct) / 100 / u64::from(slots.max(1))
}

/// 시작하려면 필요한 몫: dirty rate × 1.5(바이트/초)
pub fn needed_bps(dirty_bps: u64) -> u64 {
    dirty_bps.saturating_mul(DIRTY_MARGIN.0) / DIRTY_MARGIN.1
}

/// 이동 하나가 잡는 칸(원본 보내기, 대상 받기)과 몫
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Slots {
    /// 원본 노드의 보내기 칸 수
    pub send: u32,
    /// 대상 노드의 받기 칸 수
    pub receive: u32,
    /// 몫(바이트/초) — 대역폭 상한
    pub share_bps: u64,
    /// 링크 전부로도 몫이 dirty rate × 1.5에 못 미쳐 양쪽 칸을 모두 잡고 혼자 간다(auto-converge·post-copy).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub alone: bool,
}

/// dirty rate `dirty_bps`인 VM이 링크 `src_bps`→`dst_bps`에서 잡을 칸
pub fn slots_for(dirty_bps: u64, src_bps: u64, dst_bps: u64, l: &Limits) -> Slots {
    let need = needed_bps(dirty_bps);
    let s = slot_bps(src_bps, l.pct, l.send).max(1);
    let r = slot_bps(dst_bps, l.pct, l.receive).max(1);
    let ks = need.div_ceil(s).max(1);
    let kr = need.div_ceil(r).max(1);
    if ks > u64::from(l.send) || kr > u64::from(l.receive) {
        return Slots {
            send: l.send,
            receive: l.receive,
            share_bps: (s * u64::from(l.send)).min(r * u64::from(l.receive)),
            alone: true,
        };
    }
    Slots {
        send: ks as u32,
        receive: kr as u32,
        share_bps: (s * ks).min(r * kr),
        alone: false,
    }
}

/// 도는 이동 하나(Raft의 `status.migration` — 진행률에 잡은 칸이 없으면(옛 노드·잡기 전) 칸 하나씩으로 센다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Active {
    pub task: Uuid,
    pub source: Uuid,
    pub target: Uuid,
    pub slots: Option<Slots>,
}

/// 줄에 선 이동 하나(시작 전 `queued` 진행률의 `vm-migrate` Task)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub task: Uuid,
    pub vm: Uuid,
    pub source: Uuid,
    pub target: Uuid,
    /// 잰 dirty rate(바이트/초). 아직 재지 않았으면 None — 줄에 세지 않는다.
    pub dirty_bps: Option<u64>,
    /// HA VM의 우선순위(0~100), HA가 아니면 0
    pub ha_priority: u8,
    pub memory_mib: u64,
}

/// 줄 순서: HA 우선순위 높은 것, 메모리 작은 것, 먼저 낸 Task(UUIDv7 — 시각 순)
pub fn queue_order(a: &Waiting, b: &Waiting) -> Ordering {
    b.ha_priority
        .cmp(&a.ha_priority)
        .then(a.memory_mib.cmp(&b.memory_mib))
        .then(a.task.cmp(&b.task))
}

/// 기다리는 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WaitReason {
    /// 아직 dirty rate를 재지 않았다.
    Measuring,
    /// 원본 노드의 보내기 칸이 모자라다.
    SourceBusy,
    /// 대상 노드의 받기 칸이 모자라다.
    TargetBusy,
    /// 클러스터 전체 동시 수가 찼다.
    ClusterBusy,
    /// 앞 줄의 큰 이동(칸 여럿·혼자)이 그 노드의 칸을 기다린다(굶지 않게 뒤를 들이지 않음).
    Reserved,
}

impl WaitReason {
    pub fn as_str(self) -> &'static str {
        match self {
            WaitReason::Measuring => "measuring",
            WaitReason::SourceBusy => "source_busy",
            WaitReason::TargetBusy => "target_busy",
            WaitReason::ClusterBusy => "cluster_busy",
            WaitReason::Reserved => "reserved",
        }
    }
}

/// [`grant`]의 답 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Start(Slots),
    Wait(WaitReason),
}

/// 도는 이동 `active`와 줄 `waiting`을 보고 줄의 Task마다 지금 시작할지(잡을 칸) 기다릴지(까닭)를 정한다. `link_bps`는 노드의
/// 이동망 링크 속도(바이트/초)다. 줄은 [`queue_order`]로 앞에서부터 본다: 칸이 나면 잡고, 못 잡은 큰 이동(칸 여럿·혼자)은 그
/// 두 노드를 묶어 뒤의 이동이 칸을 가로채지 못하게 한다.
pub fn grant(
    active: &[Active],
    waiting: &[Waiting],
    link_bps: impl Fn(Uuid) -> u64,
    l: &Limits,
) -> BTreeMap<Uuid, Decision> {
    let mut send: BTreeMap<Uuid, u32> = BTreeMap::new();
    let mut receive: BTreeMap<Uuid, u32> = BTreeMap::new();
    let mut total = 0u32;
    for a in active {
        let (s, r) = a.slots.map_or((1, 1), |s| (s.send, s.receive));
        *send.entry(a.source).or_default() += s;
        *receive.entry(a.target).or_default() += r;
        total += 1;
    }
    let mut order: Vec<&Waiting> = waiting.iter().collect();
    order.sort_by(|a, b| queue_order(a, b));
    let mut reserved: BTreeSet<Uuid> = BTreeSet::new();
    let mut out = BTreeMap::new();
    for w in order {
        let Some(dirty) = w.dirty_bps else {
            out.insert(w.task, Decision::Wait(WaitReason::Measuring));
            continue;
        };
        let slots = slots_for(dirty, link_bps(w.source), link_bps(w.target), l);
        let big = slots.alone || slots.send > 1 || slots.receive > 1;
        let reason = if reserved.contains(&w.source) || reserved.contains(&w.target) {
            Some(WaitReason::Reserved)
        } else if send.get(&w.source).copied().unwrap_or(0) + slots.send > l.send {
            Some(WaitReason::SourceBusy)
        } else if receive.get(&w.target).copied().unwrap_or(0) + slots.receive > l.receive {
            Some(WaitReason::TargetBusy)
        } else if total >= l.cluster {
            Some(WaitReason::ClusterBusy)
        } else {
            None
        };
        match reason {
            None => {
                *send.entry(w.source).or_default() += slots.send;
                *receive.entry(w.target).or_default() += slots.receive;
                total += 1;
                out.insert(w.task, Decision::Start(slots));
            }
            Some(reason) => {
                if big && reason != WaitReason::ClusterBusy {
                    reserved.insert(w.source);
                    reserved.insert(w.target);
                }
                out.insert(w.task, Decision::Wait(reason));
            }
        }
    }
    out
}

/// 이동 하나의 예상 시간(초): 메모리 ÷ (몫 − dirty rate) + 디스크 ÷ 몫 + 마무리. 몫이 dirty rate 이하면(혼자 가는 VM)
/// auto-converge가 게스트를 늦춘다고 보고 메모리 ÷ 몫의 두 배로 어림한다. 몫이 0이면 None.
pub fn eta_secs(memory_bytes: u64, disk_bytes: u64, share_bps: u64, dirty_bps: u64) -> Option<u64> {
    if share_bps == 0 {
        return None;
    }
    let memory = if share_bps > dirty_bps {
        memory_bytes.div_ceil(share_bps - dirty_bps)
    } else {
        memory_bytes.div_ceil(share_bps) * 2
    };
    Some(memory + disk_bytes.div_ceil(share_bps) + FINISH_SECS)
}

/// 한 원본에서 나가는 이동들(예상 시간·잡는 보내기 칸)을 보내기 칸 `send`개로 줄 순서대로 돌릴 때 끝나는 시간(초). 칸 여럿을
/// 잡는 이동은 그만큼 칸이 빌 때까지 기다린다(목록 스케줄링 — 받는 쪽 칸은 대상이 여럿이라 보지 않는다).
pub fn makespan_secs(moves: &[(u64, u32)], send: u32) -> u64 {
    let lanes = send.max(1) as usize;
    let mut free_at = vec![0u64; lanes];
    let mut end = 0;
    for &(eta, k) in moves {
        let k = (k.max(1) as usize).min(lanes);
        free_at.sort_unstable();
        // 가장 일찍 비는 칸 k개가 모두 빌 때 시작한다.
        let start = free_at[k - 1];
        for slot in free_at.iter_mut().take(k) {
            *slot = start + eta;
        }
        end = end.max(start + eta);
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000 / 8; // 1 Gb/s의 바이트/초

    fn limits() -> Limits {
        MigrationSettings::default().limits(3)
    }

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn waiting(task: u128, source: u128, target: u128, dirty: u64, prio: u8, mem: u64) -> Waiting {
        Waiting {
            task: id(task),
            vm: id(task + 1000),
            source: id(source),
            target: id(target),
            dirty_bps: Some(dirty),
            ha_priority: prio,
            memory_mib: mem,
        }
    }

    #[test]
    fn defaults_and_validation() {
        let l = limits();
        assert_eq!((l.send, l.receive, l.cluster, l.pct), (2, 2, 3, 80));
        let s = MigrationSettings {
            send: Some(4),
            cluster: Some(1),
            bandwidth_pct: Some(50),
            ..Default::default()
        };
        assert_eq!(
            s.limits(3),
            Limits {
                send: 4,
                receive: 2,
                cluster: 1,
                pct: 50
            }
        );
        assert!(s.validate().is_ok());
        for (bad, err) in [
            (
                MigrationSettings {
                    send: Some(0),
                    ..Default::default()
                },
                MigrationSettingsError::PerNode,
            ),
            (
                MigrationSettings {
                    receive: Some(17),
                    ..Default::default()
                },
                MigrationSettingsError::PerNode,
            ),
            (
                MigrationSettings {
                    cluster: Some(0),
                    ..Default::default()
                },
                MigrationSettingsError::Cluster,
            ),
            (
                MigrationSettings {
                    bandwidth_pct: Some(5),
                    ..Default::default()
                },
                MigrationSettingsError::Pct,
            ),
            (
                MigrationSettings {
                    link_mbps: Some(10),
                    ..Default::default()
                },
                MigrationSettingsError::Link,
            ),
            (
                MigrationSettings {
                    network: Some("10.0.0.0".into()),
                    ..Default::default()
                },
                MigrationSettingsError::Network,
            ),
            (
                MigrationSettings {
                    network: Some("10.0.0.0/33".into()),
                    ..Default::default()
                },
                MigrationSettingsError::Network,
            ),
        ] {
            assert_eq!(bad.validate(), Err(err), "{bad:?}");
        }
        assert!(MigrationSettings::default().is_default());
        // 기본값이면 JSON에 칸이 없다.
        assert_eq!(
            serde_json::to_value(MigrationSettings::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn cidr_matching() {
        let net = parse_cidr("10.0.1.0/24").unwrap();
        assert!(in_cidr("10.0.1.7".parse().unwrap(), net));
        assert!(!in_cidr("10.0.2.7".parse().unwrap(), net));
        assert!(!in_cidr("::1".parse().unwrap(), net));
        assert!(in_cidr(
            "fd00::5".parse().unwrap(),
            parse_cidr("fd00::/64").unwrap()
        ));
        assert!(in_cidr(
            "1.2.3.4".parse().unwrap(),
            parse_cidr("0.0.0.0/0").unwrap()
        ));
    }

    /// 10 Gb/s 링크, 비율 80 %, 칸 둘: 칸 하나 = 500 MB/s. dirty × 1.5가 칸 하나 안이면 칸 하나, 둘 안이면 둘, 넘으면 혼자.
    #[test]
    fn slots_follow_the_dirty_rate() {
        let l = limits();
        let link = 10 * GB;
        assert_eq!(slot_bps(link, 80, 2), 500_000_000);
        let one = slots_for(100_000_000, link, link, &l);
        assert_eq!(
            (one.send, one.receive, one.share_bps, one.alone),
            (1, 1, 500_000_000, false)
        );
        // 400 MB/s × 1.5 = 600 MB/s → 칸 둘(1 GB/s)
        let two = slots_for(400_000_000, link, link, &l);
        assert_eq!(
            (two.send, two.receive, two.share_bps, two.alone),
            (2, 2, 1_000_000_000, false)
        );
        // 700 MB/s × 1.5 = 1.05 GB/s > 링크 × 80 % → 혼자, 몫은 링크 × 80 %
        let alone = slots_for(700_000_000, link, link, &l);
        assert_eq!(
            (alone.send, alone.receive, alone.share_bps, alone.alone),
            (2, 2, 1_000_000_000, true)
        );
        // 대상 링크가 느리면 몫은 느린 쪽이다.
        let slow = slots_for(0, link, GB, &l);
        assert_eq!(slow.share_bps, slot_bps(GB, 80, 2));
    }

    #[test]
    fn queue_order_prefers_ha_priority_then_small_memory() {
        let mut q = [
            waiting(1, 1, 2, 0, 0, 4096),
            waiting(2, 1, 2, 0, 80, 8192),
            waiting(3, 1, 2, 0, 0, 1024),
            waiting(4, 1, 2, 0, 80, 2048),
            waiting(5, 1, 2, 0, 0, 1024),
        ];
        q.sort_by(queue_order);
        let order: Vec<u128> = q.iter().map(|w| w.task.as_u128()).collect();
        assert_eq!(order, [4, 2, 3, 5, 1]);
    }

    #[test]
    fn grant_fills_slots_in_queue_order() {
        let l = limits();
        let link = |_| 10 * GB;
        // 원본 1에서 셋: 칸 둘이므로 앞의 둘만(우선순위 높은 3, 메모리 작은 1)
        let q = [
            waiting(1, 1, 2, 0, 0, 1024),
            waiting(2, 1, 3, 0, 0, 2048),
            waiting(3, 1, 3, 0, 90, 8192),
        ];
        let d = grant(&[], &q, link, &l);
        assert!(matches!(d[&id(3)], Decision::Start(_)));
        assert!(matches!(d[&id(1)], Decision::Start(_)));
        assert_eq!(d[&id(2)], Decision::Wait(WaitReason::SourceBusy));
        // 도는 이동이 대상 3의 받기 칸 둘을 잡았으면 3으로 가는 것은 기다린다.
        let active = [
            Active {
                task: id(90),
                source: id(4),
                target: id(3),
                slots: None,
            },
            Active {
                task: id(91),
                source: id(5),
                target: id(3),
                slots: None,
            },
        ];
        let d = grant(&active, &q, link, &l);
        assert_eq!(d[&id(3)], Decision::Wait(WaitReason::TargetBusy));
        assert!(matches!(d[&id(1)], Decision::Start(_)));
        assert_eq!(d[&id(2)], Decision::Wait(WaitReason::TargetBusy));
        // 클러스터 동시 수 1
        let one = Limits { cluster: 1, ..l };
        let d = grant(&[], &q, link, &one);
        assert!(matches!(d[&id(3)], Decision::Start(_)));
        assert_eq!(d[&id(1)], Decision::Wait(WaitReason::ClusterBusy));
        // 재지 않은 것은 줄에 세지 않는다.
        let mut unmeasured = waiting(7, 1, 2, 0, 100, 1);
        unmeasured.dirty_bps = None;
        let d = grant(&[], &[unmeasured], link, &l);
        assert_eq!(d[&id(7)], Decision::Wait(WaitReason::Measuring));
    }

    /// 혼자 가야 하는 VM은 두 노드의 칸이 모두 빌 때까지 뒤의 이동이 그 노드를 쓰지 못한다(굶지 않음). 다 비면 혼자 간다.
    #[test]
    fn a_big_mover_is_not_starved() {
        let l = limits();
        let link = |_| GB; // 칸 하나 50 MB/s
        let big = waiting(1, 1, 2, 200_000_000, 100, 1024); // 300 MB/s 필요 > 100 MB/s
        let small = waiting(2, 1, 3, 1_000_000, 0, 512);
        let other = waiting(3, 4, 5, 1_000_000, 0, 512);
        let busy = [Active {
            task: id(90),
            source: id(1),
            target: id(6),
            slots: None,
        }];
        let d = grant(
            &busy,
            &[big.clone(), small.clone(), other.clone()],
            link,
            &l,
        );
        assert_eq!(d[&id(1)], Decision::Wait(WaitReason::SourceBusy));
        assert_eq!(d[&id(2)], Decision::Wait(WaitReason::Reserved));
        assert!(
            matches!(d[&id(3)], Decision::Start(_)),
            "other nodes still move"
        );
        let d = grant(&[], &[big, small], link, &l);
        match d[&id(1)] {
            Decision::Start(s) => assert!(s.alone && s.send == 2 && s.receive == 2),
            other => panic!("{other:?}"),
        }
        assert_eq!(d[&id(2)], Decision::Wait(WaitReason::SourceBusy));
        // 도는 이동이 칸 둘을 잡았다고 적었으면 그만큼 센다.
        let wide = [Active {
            task: id(90),
            source: id(1),
            target: id(6),
            slots: Some(Slots {
                send: 2,
                receive: 2,
                share_bps: 1,
                alone: false,
            }),
        }];
        let d = grant(&wide, &[waiting(5, 1, 3, 0, 0, 1)], link, &l);
        assert_eq!(d[&id(5)], Decision::Wait(WaitReason::SourceBusy));
    }

    #[test]
    fn eta_and_makespan() {
        // 4 GiB, 몫 500 MB/s, dirty 100 MB/s → 4 GiB / 400 MB/s ≈ 11 s + 2
        assert_eq!(eta_secs(4 << 30, 0, 500_000_000, 100_000_000), Some(11 + 2));
        // 디스크 10 GB를 더함
        assert_eq!(eta_secs(0, 10_000_000_000, 500_000_000, 0), Some(20 + 2));
        // 몫이 dirty 이하면 두 배로 어림
        assert_eq!(
            eta_secs(1_000_000_000, 0, 100_000_000, 200_000_000),
            Some(20 + 2)
        );
        assert_eq!(eta_secs(1, 0, 0, 0), None);
        // 칸 둘에 10·10·10초 → 20초, 칸 둘을 잡는 이동은 둘 다 빌 때
        assert_eq!(makespan_secs(&[(10, 1), (10, 1), (10, 1)], 2), 20);
        assert_eq!(makespan_secs(&[(10, 1), (5, 2)], 2), 15);
        assert_eq!(makespan_secs(&[], 2), 0);
    }
}
