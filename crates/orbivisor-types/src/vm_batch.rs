//! 여러 VM 한꺼번에 만들기(계획 124): 묶음 본문의 고정 주소 범위, 이름 틀 펼치기, 볼륨 이름의 `{name}` 채우기, LAN 고정 주소
//! 나누기, 미리 보기 답. API(`vm_batches.rs`)와 CLI가 같은 규칙을 쓴다(웹은 같은 규칙의 TS — `vmBuilder/model/batch.ts`).

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::resource::validate_name;
use crate::vm_check::VmCheckProblem;

/// 한 묶음의 VM 수 상한
pub const MAX_BATCH: usize = 100;
/// 한 대의 새 볼륨 수 상한(미리 확인 `MAX_PLANNED_VOLUMES`와 같다)
pub const MAX_BATCH_VOLUMES: usize = 16;
/// 클러스터에서 끝나지 않은 묶음 Task 수 상한(넘으면 409 `too_many_batches`)
pub const MAX_RUNNING: usize = 3;
/// 고정 범위에서 시작 주소부터 훑는 주소 수 상한
pub const MAX_SCAN: u32 = 4096;
/// 볼륨 이름·디스크 볼륨에서 그 대의 VM 이름으로 바뀌는 자리
pub const NAME_SLOT: &str = "{name}";
/// 이름 틀에서 번호로 바뀌는 자리
pub const NUMBER_SLOT: &str = "{n}";

/// LAN NIC 하나의 고정 IPv4 범위: `start`부터 차례로 다음 빈 주소를 대마다 cloud-init 고정 주소로 준다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct StaticRange {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ip", example = "192.168.0.150"))]
    pub start: IpAddr,
    /// 접두 길이(8~30)
    pub prefix: u8,
    /// 기본 게이트웨이(서브넷 안, 건너뜀). 없으면 게이트웨이를 주지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ip", nullable = false, default))]
    pub gateway: Option<IpAddr>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BatchError {
    #[error("name pattern {0:?} must contain {{n}} exactly once")]
    Pattern(String),
    #[error("count must be 1 to {MAX_BATCH}")]
    Count,
    #[error("pad must be 0 to 6")]
    Pad,
    #[error(
        "name {0:?} made from the pattern is not a valid VM name: use 1-63 lowercase letters, digits and '-'"
    )]
    Name(String),
    #[error("a static range is IPv4 only")]
    NotIpv4,
    #[error("prefix /{0} is out of range: use /8 to /30")]
    Prefix(u8),
    #[error("start {0} is the network or broadcast address of /{1}")]
    Edge(Ipv4Addr, u8),
    #[error("gateway {0} is not in {1}/{2}")]
    Gateway(IpAddr, Ipv4Addr, u8),
    #[error(
        "only {found} of {wanted} free addresses from {start} on (free means not known to the cluster)"
    )]
    Exhausted {
        start: Ipv4Addr,
        wanted: usize,
        found: usize,
    },
}

/// 이름 틀 `pattern`(`{n}` 한 번)을 `first`부터 `count`개로 펼친다. 번호는 `pad`자리로 0을 채운다(0이면 채우지 않음).
pub fn expand_names(
    pattern: &str,
    first: u32,
    pad: usize,
    count: usize,
) -> Result<Vec<String>, BatchError> {
    if pattern.matches(NUMBER_SLOT).count() != 1 {
        return Err(BatchError::Pattern(pattern.into()));
    }
    if !(1..=MAX_BATCH).contains(&count) {
        return Err(BatchError::Count);
    }
    if pad > 6 {
        return Err(BatchError::Pad);
    }
    (0..count)
        .map(|i| {
            let n = u64::from(first) + i as u64;
            let name = pattern.replace(NUMBER_SLOT, &format!("{n:0pad$}"));
            validate_name(&name)
                .map(|()| name.clone())
                .map_err(|_| BatchError::Name(name))
        })
        .collect()
}

/// 묶음 하나의 기본 자릿수: 마지막 번호의 자릿수(`web-01`…`web-10`)
pub fn default_pad(first: u32, count: usize) -> usize {
    let last = u64::from(first) + count.saturating_sub(1) as u64;
    last.to_string().len()
}

/// `{name}` 자리를 VM 이름으로 채운다.
pub fn fill(template: &str, name: &str) -> String {
    template.replace(NAME_SLOT, name)
}

/// 고정 범위의 서브넷(망 주소, 접두)과 검사된 시작 주소
fn subnet(range: &StaticRange) -> Result<(Ipv4Addr, u32, u32), BatchError> {
    let IpAddr::V4(start) = range.start.to_canonical() else {
        return Err(BatchError::NotIpv4);
    };
    if !(8..=30).contains(&range.prefix) {
        return Err(BatchError::Prefix(range.prefix));
    }
    let mask = u32::MAX << (32 - u32::from(range.prefix));
    let net = u32::from(start) & mask;
    let broadcast = net | !mask;
    let s = u32::from(start);
    if s == net || s == broadcast {
        return Err(BatchError::Edge(start, range.prefix));
    }
    if let Some(gw) = range.gateway {
        let inside = matches!(gw.to_canonical(), IpAddr::V4(g) if u32::from(g) & mask == net);
        if !inside {
            return Err(BatchError::Gateway(gw, Ipv4Addr::from(net), range.prefix));
        }
    }
    Ok((Ipv4Addr::from(net), mask, broadcast))
}

/// `range`를 검사한다(IPv4, 접두 8~30, 시작이 망 주소·브로드캐스트가 아님, 게이트웨이가 서브넷 안).
pub fn check_range(range: &StaticRange) -> Result<(), BatchError> {
    subnet(range).map(drop)
}

/// `range`의 시작부터 차례로 `count`개의 빈 주소: 쓴 주소(`used`)·게이트웨이·브로드캐스트를 건너뛰고, 시작에서
/// [`MAX_SCAN`]개 안·서브넷 안에서 고른다. 모자라면 오류(찾은 수와 함께).
pub fn static_addresses(
    range: &StaticRange,
    count: usize,
    used: &BTreeSet<IpAddr>,
) -> Result<Vec<Ipv4Addr>, BatchError> {
    let (_, _, broadcast) = subnet(range)?;
    let IpAddr::V4(start) = range.start.to_canonical() else {
        return Err(BatchError::NotIpv4);
    };
    let gateway = range.gateway.map(|g| g.to_canonical());
    let mut out = Vec::with_capacity(count);
    let first = u32::from(start);
    let last = broadcast
        .saturating_sub(1)
        .min(first.saturating_add(MAX_SCAN - 1));
    let mut a = first;
    while out.len() < count && a <= last {
        let ip = Ipv4Addr::from(a);
        let as_ip = IpAddr::V4(ip);
        if Some(as_ip) != gateway && !used.contains(&as_ip) {
            out.push(ip);
        }
        a += 1;
    }
    if out.len() < count {
        return Err(BatchError::Exhausted {
            start,
            wanted: count,
            found: out.len(),
        });
    }
    Ok(out)
}

/// 묶음 미리 보기의 한 대
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmBatchRow {
    pub name: String,
    /// 이 대에 오류가 없다
    pub ok: bool,
    /// 자리는 `POST /vm-checks`와 같다(`nics.0`·`disks.1`…).
    pub problems: Vec<VmCheckProblem>,
    /// 켜진 채 만들 때 놓일 노드(볼 수 있을 때만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// 꺼진 채 만들 때: 켜면 놓일 노드(예상)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub start_node: Option<String>,
    /// NIC마다 주소(IPAM 예상 또는 고정 범위). DHCP NIC는 빈 목록
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<Vec<String>>))]
    pub ips: Vec<Vec<IpAddr>>,
    /// 이 대가 만들 볼륨 이름
    pub volumes: Vec<String>,
}

/// 묶음 미리 보기의 답(`POST /vm-batch-checks`, 409 `vm_batch_invalid`의 `details`). 문제가 있어도 200이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmBatchCheck {
    /// 묶음 문제에도 대마다의 문제에도 오류가 없다
    pub ok: bool,
    /// 묶음 전체의 문제(자리 `names`·`quota`·`static_ips.N`·`spread`)
    pub problems: Vec<VmCheckProblem>,
    pub rows: Vec<VmBatchRow>,
    /// 만들 때 남길 나누기 규칙 이름(남기지 않으면 없음 — 만들 때만 나눔)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub spread_rule: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(start: &str, prefix: u8, gw: Option<&str>) -> StaticRange {
        StaticRange {
            start: start.parse().unwrap(),
            prefix,
            gateway: gw.map(|g| g.parse().unwrap()),
        }
    }

    #[test]
    fn names_expand_with_padding_and_start() {
        assert_eq!(
            expand_names("web-{n}", 9, 2, 3).unwrap(),
            ["web-09", "web-10", "web-11"]
        );
        assert_eq!(expand_names("{n}-db", 1, 0, 2).unwrap(), ["1-db", "2-db"]);
        assert_eq!(default_pad(1, 10), 2);
        assert_eq!(default_pad(1, 9), 1);
        assert_eq!(default_pad(95, 10), 3);
    }

    #[test]
    fn bad_patterns_are_refused() {
        assert_eq!(
            expand_names("web", 1, 0, 2),
            Err(BatchError::Pattern("web".into()))
        );
        assert!(matches!(
            expand_names("{n}-{n}", 1, 0, 2),
            Err(BatchError::Pattern(_))
        ));
        assert_eq!(expand_names("w-{n}", 1, 0, 0), Err(BatchError::Count));
        assert_eq!(expand_names("w-{n}", 1, 0, 101), Err(BatchError::Count));
        assert_eq!(expand_names("w-{n}", 1, 7, 2), Err(BatchError::Pad));
        // 틀이 이름 규칙을 깨면(대문자·`/`·끝의 `-`) 그 이름으로 거절
        assert!(matches!(
            expand_names("Web-{n}", 1, 0, 1),
            Err(BatchError::Name(_))
        ));
        assert!(matches!(
            expand_names("a/../{n}", 1, 0, 1),
            Err(BatchError::Name(_))
        ));
        assert!(matches!(
            expand_names("{n}-", 1, 0, 1),
            Err(BatchError::Name(_))
        ));
    }

    #[test]
    fn name_slots_fill() {
        assert_eq!(fill("{name}-disk0", "web-01"), "web-01-disk0");
        assert_eq!(fill("plain", "web-01"), "plain");
    }

    #[test]
    fn static_addresses_skip_used_gateway_and_broadcast() {
        let used: BTreeSet<IpAddr> = ["192.168.0.151".parse().unwrap()].into();
        let got =
            static_addresses(&range("192.168.0.150", 24, Some("192.168.0.152")), 3, &used).unwrap();
        assert_eq!(
            got,
            [
                Ipv4Addr::new(192, 168, 0, 150),
                Ipv4Addr::new(192, 168, 0, 153),
                Ipv4Addr::new(192, 168, 0, 154)
            ]
        );
        // 브로드캐스트 앞에서 멈춘다
        assert_eq!(
            static_addresses(&range("192.168.0.253", 24, None), 3, &BTreeSet::new()),
            Err(BatchError::Exhausted {
                start: Ipv4Addr::new(192, 168, 0, 253),
                wanted: 3,
                found: 2
            })
        );
    }

    #[test]
    fn static_ranges_are_checked() {
        let none = BTreeSet::new();
        assert_eq!(
            static_addresses(&range("10.0.0.0", 24, None), 1, &none),
            Err(BatchError::Edge(Ipv4Addr::new(10, 0, 0, 0), 24))
        );
        assert_eq!(
            check_range(&range("10.0.0.255", 24, None)),
            Err(BatchError::Edge(Ipv4Addr::new(10, 0, 0, 255), 24))
        );
        assert_eq!(
            check_range(&range("10.0.0.5", 31, None)),
            Err(BatchError::Prefix(31))
        );
        assert_eq!(
            check_range(&range("10.0.0.5", 7, None)),
            Err(BatchError::Prefix(7))
        );
        assert_eq!(
            check_range(&range("2001:db8::5", 64, None)),
            Err(BatchError::NotIpv4)
        );
        assert!(matches!(
            check_range(&range("10.0.0.5", 24, Some("10.0.1.1"))),
            Err(BatchError::Gateway(..))
        ));
        assert!(check_range(&range("10.0.0.5", 24, Some("10.0.0.1"))).is_ok());
    }

    #[test]
    fn scanning_is_bounded() {
        // /8에서 쓴 주소가 많아도 시작에서 4096개까지만 본다
        let used: BTreeSet<IpAddr> = (0..MAX_SCAN)
            .map(|i| IpAddr::V4(Ipv4Addr::from(u32::from(Ipv4Addr::new(10, 0, 0, 1)) + i)))
            .collect();
        assert!(matches!(
            static_addresses(&range("10.0.0.1", 8, None), 1, &used),
            Err(BatchError::Exhausted { found: 0, .. })
        ));
    }
}
