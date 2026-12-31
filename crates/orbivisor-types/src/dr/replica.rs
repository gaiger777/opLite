//! 클러스터 사이 연속 복제(계획 196): 계획의 복제 규칙([`ReplicationPolicy`]), VM마다의 복제(`VmReplica`)와 그 시점, 그리고 에이전트가
//! 쓰는 순수 판단 — 언제 다시 도나([`due`]), 어느 시점을 지우나([`expired`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{DrPlanError, range};
use crate::backup::{Backup, BackupOrigin, BackupPhase, BackupSpec, BackupStatus};
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::snapshot::Consistency;
use crate::vm::VmSpec;

pub type VmReplica = Resource<VmReplicaSpec, VmReplicaStatus>;

/// 운영 쪽 백업 API에서 복제가 쓰는 사슬의 머리. 뒤에 복구 클러스터와 계획의 해시가 붙는다: 한 VM을 두 계획이나 두 클러스터가 복제해도
/// 서로의 기준을 지우지 않는다.
pub const REPLICA_CHAIN: &str = "dr-";
/// 회차의 간격(초)
pub const MIN_INTERVAL_SECS: u64 = 60;
pub const MAX_INTERVAL_SECS: u64 = 86_400;
pub const DEFAULT_INTERVAL_SECS: u64 = 300;
/// 잇달아 이만큼 실패하면 알린다(경보 `dr_replica_failed`).
pub const FAILED_ROUNDS: u32 = 3;
/// 실패한 회차를 다시 할 때까지의 처음과 가장 긴 쉼(초)
const RETRY_FIRST_SECS: u64 = 30;
const RETRY_MAX_SECS: u64 = 600;
/// 장애 조치한 VM에 스냅샷으로 남기는 더 오래된 시점의 수
const KEEP_OLDER: usize = 5;

/// 복제 규칙. 계획의 VM 모두에 쓴다(VM마다 `replicate: false`로 뺀다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplicationPolicy {
    /// 회차의 간격(초). 한 회차가 이보다 길면 끝나는 대로 다음을 시작한다.
    #[serde(default = "default_interval")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 300, minimum = 60, maximum = 86400)
    )]
    pub interval_secs: u64,
    #[serde(default)]
    pub keep: KeepPoints,
    /// 회차 하나가 운영 쪽에서 읽는 속도의 상한(MiB/s). 없으면 막지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, minimum = 1, maximum = 100000)
    )]
    pub bandwidth_mib: Option<u32>,
    /// 시점을 잡을 때 게스트 파일 시스템을 얼린다(게스트 에이전트가 있는 VM만).
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub quiesce: bool,
}

fn default_interval() -> u64 {
    DEFAULT_INTERVAL_SECS
}

fn yes() -> bool {
    true
}

impl ReplicationPolicy {
    pub fn validate(&self) -> Result<(), DrPlanError> {
        range(
            "replication.interval_secs",
            self.interval_secs,
            MIN_INTERVAL_SECS,
            MAX_INTERVAL_SECS,
        )?;
        range("replication.keep.last", self.keep.last.into(), 1, 24)?;
        range("replication.keep.hourly", self.keep.hourly.into(), 0, 24)?;
        range("replication.keep.daily", self.keep.daily.into(), 0, 12)?;
        if let Some(mib) = self.bandwidth_mib {
            range("replication.bandwidth_mib", mib.into(), 1, 100_000)?;
        }
        Ok(())
    }
}

/// 남기는 시점의 수. 새것 `last`개, 그 앞은 시간마다 마지막 것 `hourly`개, 그 앞은 날마다 마지막 것 `daily`개다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields, default)]
pub struct KeepPoints {
    #[cfg_attr(feature = "openapi", schema(default = 6, minimum = 1, maximum = 24))]
    pub last: u32,
    #[cfg_attr(feature = "openapi", schema(default = 24, maximum = 24))]
    pub hourly: u32,
    #[cfg_attr(feature = "openapi", schema(default = 0, maximum = 12))]
    pub daily: u32,
}

impl Default for KeepPoints {
    fn default() -> Self {
        Self {
            last: 6,
            hourly: 24,
            daily: 0,
        }
    }
}

/// 계획의 VM 하나를 복제하는 것(복구 쪽 리소스). 계획을 보고 리더가 만들고 지운다. `node`의 에이전트가 회차를 돈다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VmReplicaSpec {
    /// 복구 계획 id
    pub plan: Uuid,
    /// 운영 쪽 VM 이름
    pub vm: String,
    /// 회차를 도는 노드
    pub node: Uuid,
    pub pool: String,
    /// 머리 볼륨. 첫 회차가 만든다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub volumes: Vec<ReplicaDisk>,
    /// 첫 회차가 그 디스크를 머리로 넘겨받을, 이 클러스터에 남은 옛 VM(되돌리기). 넘겨받으면서 그 VM을 지우고 이 칸을 비운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reuse: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub paused: bool,
}

impl ResourceSpec for VmReplicaSpec {
    const KIND: Kind = Kind::VmReplica;
    type Status = VmReplicaStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplicaDisk {
    /// 운영 쪽 볼륨 id. 없으면 디스크가 아니라 펌웨어 상태(UEFI 변수, TPM)를 담는 볼륨이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source: Option<Uuid>,
    /// 이 클러스터의 볼륨 id
    pub volume: Uuid,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct VmReplicaStatus {
    pub phase: ReplicaPhase,
    /// 처음 이은 운영 쪽 VM의 id. 이름이 같아도 id가 다르면 다른 VM이므로 복제하지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source_vm: Option<Uuid>,
    /// 시점들이 온 클러스터([`RemoteSpec::identity`](crate::remote::RemoteSpec::identity)). 원격이 다른 클러스터를 가리키게
    /// 바뀌면 이 시점들을 그 클러스터의 것으로 보지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source_ca: Option<String>,
    /// 다음 증분의 기준(운영 쪽에서 commit한 세션)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub checkpoint: Option<Uuid>,
    /// 머리에는 다 썼으나 commit의 답을 확인하지 못한 세션. 다음 회차가 먼저 기준으로 써 본다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pending: Option<Uuid>,
    /// 복구 지점(오래된 것부터)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub points: Vec<ReplicaPoint>,
    /// 시점들의 VM 설정. 설정은 거의 바뀌지 않으므로 다른 것만 한 번씩 둔다(열쇠는 [`ReplicaPoint::settings`]).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = BTreeMap<String, Object>, default))]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// 마지막 회차가 실패한 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 성공했지만 사람이 알아야 할 것(풀이 거의 참, 얼리지 못함)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub warning: Option<String>,
    /// 잇달아 실패한 회차 수
    pub failures: u32,
    /// 마지막 회차를 시작한 때(유닉스 초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_try: Option<u64>,
    /// 마지막으로 성공한 회차가 걸린 시간(초)과 받은 바이트
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_bytes: Option<u64>,
    /// 장애 조치가 머리를 되돌리기 전에 적는다. 있으면 머리가 마지막 시점과 다를 수 있으므로 다음 회차는 디스크를 모두 견준다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub failover: Option<ReplicaFailover>,
    /// 마지막 회차가 증분이 되지 않은 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub full_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ReplicaPhase {
    /// 첫 시점을 만드는 중(아직 장애 조치할 수 없다)
    #[default]
    Seeding,
    Ready,
    /// 사람이 손대야 이어 간다(운영 쪽에 그 VM이 없음, 권한 없음)
    Failed,
    /// 장애 조치해 머리를 VM에 넘겼다. 다시 돌리면 처음부터 받는다.
    Recovered,
}

/// 장애 조치가 머리를 되돌린 시점과 그 머리를 디스크로 받는 VM
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplicaFailover {
    pub vm: Uuid,
    pub point: Uuid,
}

/// 복구 지점 하나. 디스크마다 태그 [`point_tag`]의 스냅샷이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplicaPoint {
    /// 이 클러스터가 정한 id. 장애 조치하면 되살린 VM의 스냅샷이 이 id를 쓴다.
    pub id: Uuid,
    /// 운영 쪽에서 시점을 잡은 때(유닉스 초)
    pub at: u64,
    /// 켜진 VM의 디스크를 잡은 시점의 일관성. 꺼진 VM이었으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub consistency: Option<Consistency>,
    /// 회차를 시작할 때 운영 쪽 VM이 이미 꺼져 있었다: 끄기 전의 쓰기가 모두 들어 있다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub source_stopped: bool,
    /// 이 회차에 바뀐 바이트
    pub changed_bytes: u64,
    /// VM 설정의 열쇠([`VmReplicaStatus::settings`])
    pub settings: String,
    /// 한 번에 너무 많이 바뀌었다(랜섬웨어 의심)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub suspicious: bool,
    /// 이때까지 보관 규칙이 지우지 않는다(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub keep_until: Option<u64>,
}

/// 시점 `id`의 스냅샷 태그. VM 스냅샷의 태그와 같은 모양이라, 장애 조치한 VM은 옛 시점을 스냅샷 기록만 만들어 이어 쓴다.
pub fn point_tag(id: Uuid) -> String {
    id.to_string()
}

/// 태그가 시점의 것이면 그 id
pub fn parse_point_tag(tag: &str) -> Option<Uuid> {
    tag.parse().ok().filter(|id| point_tag(*id) == tag)
}

/// 복제의 시점들을 백업 사본의 모양으로 낸다(새것부터 `limit`개). DR 엔진은 사본과 시점을 한 목록에서 고른다. 풀도 저장소도 없는
/// 것이 시점이고([`super::PointKind::of`]), 저장하지 않는다. `source_ca`가 시점들이 온 클러스터가 아니면 없다. 이 클러스터가 VM
/// 설정을 읽지 못하는 시점은 뺀다([`unreadable`]).
pub fn recovery_copies(replica: &VmReplica, source_ca: &str, limit: usize) -> Vec<Backup> {
    let status = &replica.status;
    if status.source_ca.as_deref() != Some(source_ca) {
        return Vec::new();
    }
    let specs: BTreeMap<&String, VmSpec> = status
        .settings
        .iter()
        .filter_map(|(key, s)| Some((key, VmSpec::deserialize(s).ok()?)))
        .collect();
    let copy = |p: &ReplicaPoint| {
        let vm_spec = specs.get(&p.settings)?.clone();
        let at = jiff::Timestamp::from_second(i64::try_from(p.at).ok()?).ok()?;
        let mut copy: Backup = Resource::new(
            format!("{}@{at}", replica.spec.vm),
            BackupSpec {
                vm: status.source_vm.unwrap_or_default(),
                vm_name: replica.spec.vm.clone(),
                pool: String::new(),
                store: None,
                source: None,
                vm_spec,
                job: None,
                origin: Some(BackupOrigin {
                    cluster: String::new(),
                    ca_fingerprint: source_ca.into(),
                    backup: p.id,
                    job: None,
                }),
                incremental: false,
                max_chain: None,
            },
        );
        copy.id = p.id;
        copy.status = BackupStatus {
            phase: BackupPhase::Ready,
            created_at: Some(p.at),
            consistency: p.consistency,
            ..Default::default()
        };
        Some(copy)
    };
    let newest_first = status.points.iter().rev();
    newest_first.filter_map(copy).take(limit).collect()
}

impl VmReplicaStatus {
    /// 되살릴 수 있는 시점이 있는지. 장애 조치한 복제에 남은 시점은 무엇으로 되살렸는지의 기록일 뿐이다.
    pub fn holds_points(&self) -> bool {
        self.phase != ReplicaPhase::Recovered && !self.points.is_empty()
    }
}

impl VmReplica {
    /// 도는 복제가 잇달아 실패하거나 사람이 손대야 하는지
    pub fn is_failing(&self) -> bool {
        !self.spec.paused
            && self.status.phase != ReplicaPhase::Recovered
            && (self.status.phase == ReplicaPhase::Failed || self.status.failures >= FAILED_ROUNDS)
    }
}

/// watch 사건의 `status`에서 시점들의 VM 설정을 뺀다. 운영 쪽 VM의 cloud-init 등이 들어 있고, 장애 조치만 쓴다.
pub fn redact_status_json(status: &mut serde_json::Value) {
    if let Some(s) = status.as_object_mut() {
        s.remove("settings");
        for p in s
            .get_mut("points")
            .and_then(|p| p.as_array_mut())
            .into_iter()
            .flatten()
        {
            p["settings"] = "".into();
        }
    }
}

/// 시점 `point`로 장애 조치할 때 남기는 시점(오래된 것부터, 끝이 `point`): 그 앞의 새것 [`KEEP_OLDER`]개와 [`protect_last`]가 지킨
/// 것, 볼륨이 같은 것만. 되살린 VM의 스냅샷이 된다. `point`가 없으면 비어 있다.
pub fn kept_points(status: &VmReplicaStatus, point: Uuid) -> Vec<ReplicaPoint> {
    let Some(at) = status.points.iter().position(|p| p.id == point) else {
        return Vec::new();
    };
    let disks = |p: &ReplicaPoint| -> Option<Vec<&str>> {
        let disks = status.settings.get(&p.settings)?.get("disks")?.as_array()?;
        disks.iter().map(|d| d.get("volume")?.as_str()).collect()
    };
    let chosen = disks(&status.points[at]);
    let older = status.points[..at].iter().rev();
    let mut kept: Vec<ReplicaPoint> = older
        .filter(|p| disks(p) == chosen)
        .enumerate()
        .filter(|(i, p)| *i < KEEP_OLDER || p.keep_until.is_some())
        .map(|(_, p)| p.clone())
        .collect();
    kept.reverse();
    kept.push(status.points[at].clone());
    kept
}

/// 한 번에 많이 바뀐 회차(`now`)의 바로 앞 시점을 보관 규칙이 `secs`초 동안 지우지 않게 한다. 그 시점도 많이 바뀐 것이면 지킬 까닭이
/// 없고, 회차마다 많이 바뀌는 VM의 시점이 끝없이 쌓이지 않게 한 시간에 하나만 지킨다.
pub fn protect_last(points: &mut [ReplicaPoint], now: u64, secs: u64) {
    let until = now + secs;
    let lately = |p: &ReplicaPoint| p.keep_until.is_some_and(|t| t + 3600 > until);
    if points.iter().any(lately) {
        return;
    }
    if let Some(last) = points.last_mut().filter(|p| !p.suspicious) {
        last.keep_until = Some(until);
    }
}

/// 운영 쪽에 랜섬웨어 사건이 열려 있다(계획 203): `after`나 그 앞의 가장 새 시점을 보관 규칙이 `until`까지 지우지 않게 한다. 회차마다
/// 불러 사건이 열려 있는 동안 늘어난다.
pub fn protect_before(points: &mut [ReplicaPoint], after: u64, until: u64) {
    let clean = points.iter_mut().rev().find(|p| p.at <= after);
    if let Some(p) = clean {
        p.keep_until = p.keep_until.max(Some(until));
    }
}

/// 가장 새 시점의 VM 설정을 이 클러스터가 읽지 못하는지(운영 쪽이 더 새 버전이라 모르는 칸이 있다)
pub fn unreadable(replica: &VmReplica) -> bool {
    let status = &replica.status;
    status.points.last().is_some_and(|p| {
        status
            .settings
            .get(&p.settings)
            .is_none_or(|s| VmSpec::deserialize(s).is_err())
    })
}

/// 회차를 돌 때인지. 실패가 이어지면 30초부터 두 배씩 물러서되 간격과 10분을 넘지 않는다.
pub fn due(status: &VmReplicaStatus, interval_secs: u64, now: u64) -> bool {
    let wait = match status.failures {
        0 => interval_secs,
        n => (RETRY_FIRST_SECS << (n - 1).min(10))
            .min(interval_secs)
            .min(RETRY_MAX_SECS),
    };
    status
        .last_try
        .is_none_or(|t| now.saturating_sub(t) >= wait)
}

/// 보관 규칙 `keep`이 지울 시점들. `pinned`(시험이나 장애 조치가 쓰는 것)와 `keep_until`이 지나지 않은 것은 남기고 수에도 넣지
/// 않는다. 시간·날마다 그때의 마지막 시점 하나를 남기며, 이미 남긴 시점이 있는 시간·날은 다시 세지 않는다.
pub fn expired(points: &[ReplicaPoint], keep: &KeepPoints, pinned: &[Uuid], now: u64) -> Vec<Uuid> {
    let mut left: Vec<&ReplicaPoint> = points
        .iter()
        .filter(|p| !pinned.contains(&p.id) && p.keep_until.is_none_or(|t| t <= now))
        .collect();
    left.sort_by_key(|p| std::cmp::Reverse((p.at, p.id)));
    let last = left.len().min(keep.last as usize);
    let mut kept: Vec<&ReplicaPoint> = left.drain(..last).collect();
    for (unit, count) in [(3600, keep.hourly), (86_400, keep.daily)] {
        let mut seen: BTreeSet<u64> = kept.iter().map(|p| p.at / unit).collect();
        let mut taken = 0;
        left.retain(|p| {
            let take = taken < count && seen.insert(p.at / unit);
            if take {
                taken += 1;
                kept.push(p);
            }
            !take
        });
    }
    left.iter().map(|p| p.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3600;

    /// 정각에서 시작해 `every`초마다의 시점 `count`개
    fn points(count: u64, every: u64) -> Vec<ReplicaPoint> {
        (0..count)
            .map(|i| ReplicaPoint {
                id: Uuid::from_u128(u128::from(i) + 1),
                at: 1000 * 86_400 + i * every,
                consistency: None,
                source_stopped: false,
                changed_bytes: 0,
                settings: "a".into(),
                suspicious: false,
                keep_until: None,
            })
            .collect()
    }

    fn kept(points: &[ReplicaPoint], keep: KeepPoints, pinned: &[Uuid], now: u64) -> Vec<u64> {
        let gone = expired(points, &keep, pinned, now);
        let first = points[0].at;
        points
            .iter()
            .filter(|p| !gone.contains(&p.id))
            .map(|p| p.at - first)
            .collect()
    }

    #[test]
    fn retention_keeps_the_newest_of_each_hour() {
        // 5분마다 48시간. 마지막은 47시 55분
        let all = points(48 * 12, 300);
        let now = all.last().unwrap().at;
        let got = kept(&all, KeepPoints::default(), &[], now);
        let mut want: Vec<u64> = (23..47).map(|h| h * HOUR + 55 * 60).collect();
        want.extend((0..6).map(|i| 47 * HOUR + (30 + i * 5) * 60));
        assert_eq!(got, want);
    }

    /// 고른 시점과 그 앞의 다섯이 남는다. 더 새것과 디스크가 다른 것은 VM의 스냅샷이 될 수 없다.
    #[test]
    fn a_failover_keeps_the_point_and_five_older_ones() {
        let mut status = VmReplicaStatus {
            points: points(10, 300),
            ..Default::default()
        };
        let disks = |names: &[&str]| {
            let of = |n: &&str| serde_json::json!({ "volume": n });
            serde_json::json!({ "disks": names.iter().map(of).collect::<Vec<_>>(), "memory_mib": names.len() })
        };
        status.settings = [("a", disks(&["x"])), ("b", disks(&["x", "y"]))]
            .map(|(k, v)| (k.to_string(), v))
            .into();
        let id = |i: u128| Uuid::from_u128(i);
        let kept = |s: &VmReplicaStatus, point| -> Vec<Uuid> {
            kept_points(s, point).iter().map(|p| p.id).collect()
        };
        assert_eq!(kept(&status, id(8)), (3..=8).map(id).collect::<Vec<_>>());
        assert_eq!(kept(&status, id(2)), [id(1), id(2)]);
        status.points[5].settings = "b".into();
        assert_eq!(kept(&status, id(8)), [2, 3, 4, 5, 7, 8].map(id));
        assert_eq!(kept(&status, id(6)), [id(6)]);
        assert!(kept(&status, id(99)).is_empty());
        // 볼륨이 같으면 디스크의 다른 설정이 바뀌었어도 되돌릴 수 있다.
        status.settings.insert(
            "b".into(),
            serde_json::json!({ "disks": [{ "volume": "x", "cache": "none" }] }),
        );
        assert_eq!(kept(&status, id(8)), (3..=8).map(id).collect::<Vec<_>>());
        // 많이 바뀌기 앞이라 지키는 시점은 다섯보다 오래됐어도 남는다.
        status.points[0].keep_until = Some(1);
        let want: Vec<Uuid> = [1].into_iter().chain(3..=8).map(id).collect();
        assert_eq!(kept(&status, id(8)), want);
    }

    /// 많이 바뀐 시점의 바로 앞을 지키되, 그 앞도 많이 바뀐 것이거나 한 시간 안에 지킨 것이 있으면 더하지 않는다.
    #[test]
    fn protected_points_do_not_pile_up() {
        let week = 7 * 86_400;
        let mut left: Vec<ReplicaPoint> = Vec::new();
        for (i, mut p) in points(2 * 7 * 24 * 60, 60).into_iter().enumerate() {
            let now = p.at;
            p.suspicious = i % 3 != 0;
            if p.suspicious {
                protect_last(&mut left, now, week);
            }
            left.push(p);
            let gone = expired(&left, &KeepPoints::default(), &[], now);
            left.retain(|p| !gone.contains(&p.id));
        }
        let safe = |p: &&ReplicaPoint| p.keep_until.is_some();
        assert!(left.iter().filter(safe).all(|p| !p.suspicious));
        let count = left.iter().filter(safe).count();
        assert!((150..=170).contains(&count), "{count}");
    }

    #[test]
    fn retention_run_after_every_round_leaves_the_same_points() {
        let keep = KeepPoints {
            last: 3,
            hourly: 4,
            daily: 2,
        };
        let all = points(72 * 12, 300);
        let mut left: Vec<ReplicaPoint> = Vec::new();
        for p in &all {
            left.push(p.clone());
            let gone = expired(&left, &keep, &[], p.at);
            left.retain(|p| !gone.contains(&p.id));
            assert!(left.len() <= 9, "{}", left.len());
        }
        let first = all[0].at;
        let got: Vec<u64> = left.iter().map(|p| p.at - first).collect();
        let mut want = vec![23 * HOUR + 3300, 47 * HOUR + 3300];
        want.extend((67..71).map(|h| h * HOUR + 3300));
        want.extend((0..3).map(|i| 71 * HOUR + (45 + i * 5) * 60));
        assert_eq!(got, want);
    }

    #[test]
    fn retention_never_removes_the_only_point() {
        let one = points(1, 300);
        let keep = KeepPoints {
            last: 1,
            hourly: 0,
            daily: 0,
        };
        assert!(expired(&one, &keep, &[], u64::MAX).is_empty());
    }

    #[test]
    fn a_pinned_or_protected_point_stays() {
        let mut all = points(10, 300);
        let now = all[9].at;
        all[0].keep_until = Some(now + 1);
        all[1].keep_until = Some(now);
        let keep = KeepPoints {
            last: 1,
            hourly: 0,
            daily: 0,
        };
        let pinned = [all[3].id];
        assert_eq!(kept(&all, keep, &pinned, now), [0, 900, 2700]);
    }

    #[test]
    fn retries_back_off_to_the_interval() {
        let wait = |failures, interval| {
            let status = VmReplicaStatus {
                failures,
                last_try: Some(1000),
                ..Default::default()
            };
            (0..)
                .find(|s| due(&status, interval, 1000 + s))
                .expect("due at some time")
        };
        assert_eq!(
            [0, 1, 2, 3, 10].map(|n| wait(n, 300)),
            [300, 30, 60, 120, 300]
        );
        assert_eq!(wait(1, 60), 30);
        assert_eq!(wait(40, 86_400), 600);
        assert!(due(&VmReplicaStatus::default(), 300, 0));
    }

    #[test]
    fn a_policy_out_of_range_is_refused() {
        let good: ReplicationPolicy = serde_json::from_str("{}").unwrap();
        assert_eq!(good.interval_secs, 300);
        assert!(good.quiesce);
        good.validate().unwrap();
        for bad in [
            r#"{"interval_secs":59}"#,
            r#"{"interval_secs":86401}"#,
            r#"{"keep":{"last":0}}"#,
            r#"{"keep":{"hourly":25}}"#,
            r#"{"keep":{"daily":13}}"#,
            r#"{"bandwidth_mib":0}"#,
        ] {
            let p: ReplicationPolicy = serde_json::from_str(bad).unwrap();
            p.validate().expect_err(bad);
        }
    }

    #[test]
    fn point_tags_are_the_ids_of_the_points() {
        let id = Uuid::from_u128(7);
        let tag = point_tag(id);
        assert_eq!(parse_point_tag(&tag), Some(id));
        assert_eq!(parse_point_tag(&id.simple().to_string()), None);
        assert_eq!(crate::backup_api::parse_checkpoint(&tag), None);
    }
}
