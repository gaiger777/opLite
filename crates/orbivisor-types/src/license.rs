//! 라이선스 상태 계산(계획 119). 클러스터의 키 목록, 노드, 지금 시각으로 권리·사용·유예·업데이트 권리를 읽을 때마다
//! 계산한다(저장하는 상태 없음).
//!
//! - 권리 = 지금 유효한 키 수량의 합. 키는 `starts_at`부터 `expires_at` 전까지(영구형은 끝 없음) 센다.
//! - 대체: 새 키의 `replaces`에 든 옛 키는 새 키가 시작하는 때부터 세지 않는다.
//! - 기준: 클러스터는 한 기준만 쓴다 — 목록에서 처음 유효한 키의 기준. 다른 기준의 키는 세지 않는다.
//! - 유예: 사용이 권리를 넘은(만료 포함) 때부터 30일 동안은 경고만, 그 뒤에는 노드 더하기와 enterprise 업데이트만 막는다.
//!   VM과 VM 조작은 어떤 경우에도 막지 않는다. 키가 하나도 없으면 아무것도 막지 않는다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::numa::NodeTopology;
use crate::subscription::{
    self, KeyError, Level, License, Metric, PublicKey, SubscriptionInfo, SubscriptionState, Term,
};

/// 초과·만료 뒤 막기 전까지의 유예
pub const GRACE_SECS: u64 = 30 * 86_400;
/// 코어 기준에서 CPU 소켓 하나를 세는 최소 코어 수
pub const MIN_CORES_PER_SOCKET: u32 = 16;
/// 앞으로의 부족을 보이는 최대 수
const MAX_SHORTFALLS: usize = 5;

/// 이 빌드를 만든 때(유닉스 초). 빌드 값 `ORBIVISOR_BUILD_DATE`, 없으면 `SOURCE_DATE_EPOCH`. 둘 다 없으면(개발 빌드) None.
pub fn build_date() -> Option<u64> {
    option_env!("ORBIVISOR_BUILD_DATE")
        .or(option_env!("SOURCE_DATE_EPOCH"))
        .and_then(|v| v.trim().parse().ok())
}

/// 권리 계산에 넣는 노드 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountedNode {
    pub name: String,
    pub witness: bool,
    pub sockets: u32,
    /// 물리 코어(하이퍼스레드 뺌)
    pub cores: u32,
    /// 클러스터에 합류한 때(유닉스 초, 모르면 0)
    pub joined_at: u64,
}

impl CountedNode {
    /// 코어 기준으로 세는 코어: 물리 코어와 소켓당 최소치 중 큰 것
    pub fn counted_cores(&self) -> u32 {
        self.cores
            .max(MIN_CORES_PER_SOCKET.saturating_mul(self.sockets.max(1)))
    }
}

/// 노드의 (소켓, 물리 코어). 토폴로지가 있으면 온라인 CPU에서 SMT 형제를 뺀다. 없으면(옛 노드·macOS·탐침 실패) 소켓 1,
/// 코어 = 논리 CPU 수(많게 세는 쪽).
pub fn node_cores(topology: Option<&NodeTopology>, cpus: u32) -> (u32, u32) {
    match topology {
        Some(t) if t.error.is_none() && t.sockets > 0 && !t.cpus.is_empty() => {
            let online = t.cpus.len();
            let extra: usize = t
                .siblings
                .iter()
                .map(|s| s.intersection(&t.cpus).len().saturating_sub(1))
                .sum();
            let physical = if t.siblings.is_empty() && t.threads_per_core > 1 {
                online.div_ceil(usize::from(t.threads_per_core))
            } else {
                online.saturating_sub(extra)
            };
            (
                u32::from(t.sockets),
                u32::try_from(physical).unwrap_or(u32::MAX),
            )
        }
        _ => (1, cpus),
    }
}

/// 노드 id(UUID v7)의 시각(유닉스 초). v7이 아니면 0.
pub fn joined_at(id: Uuid) -> u64 {
    id.get_timestamp().map(|t| t.to_unix().0).unwrap_or(0)
}

/// 키 문자열의 짧은 지문(SHA-256 앞 12자). 풀리지 않는 키도 이것으로 가리킨다.
pub fn fingerprint(key: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, key.trim().as_bytes());
    digest.as_ref()[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 키 하나의 지금 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = LicenseKeyState))]
#[serde(rename_all = "snake_case")]
pub enum KeyState {
    /// 지금 권리에 든다.
    Active,
    /// 아직 시작하지 않았다.
    Pending,
    /// 구독이 끝났다.
    Expired,
    /// 다른 키가 대체했다(`replaced_by`).
    Replaced,
    /// 다른 클러스터에 묶인 키다.
    WrongCluster,
    /// 클러스터의 기준과 다른 기준의 키다.
    WrongMetric,
    /// 형식이나 서명이 맞지 않는다(`error`).
    Invalid,
}

/// 키 하나(키 문자열은 담지 않는다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = LicenseKey))]
pub struct KeyView {
    /// 키 문자열 SHA-256의 앞 12자. 풀리지 않는 키도 이것으로 지운다.
    pub fingerprint: String,
    pub state: KeyState,
    // 아래 Option들은 없으면 빼고 쓴다(풀리지 않는 키는 대부분 없다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub id: Option<String>,
    /// 풀리지 않거나 쓰지 못하는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub customer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub level: Option<Level>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub metric: Option<Metric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub quantity: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub term: Option<Term>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub starts_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub support_until: Option<u64>,
    /// 이 클러스터에 묶인 키
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub bound: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub replaces: Vec<String>,
    /// 이 키를 대체한(또는 시작하면 대체할) 키의 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub replaced_by: Option<String>,
    /// 키 형식 판(1·2)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub format: Option<u8>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub development: bool,
}

/// 앞으로 권리가 사용보다 적어지는 때
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = LicenseShortfall))]
pub struct Shortfall {
    /// 그때(유닉스 초)
    pub at: u64,
    /// 그때의 권리
    pub entitled: u32,
    /// 지금 사용
    pub used: u32,
}

/// 노드 하나를 센 값
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = LicenseNodeCount))]
pub struct NodeCount {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub witness: bool,
    pub sockets: u32,
    /// 물리 코어
    pub cores: u32,
    /// 코어 기준으로 세는 코어(소켓당 최소 16, 위트니스는 0)
    pub counted_cores: u32,
}

/// 클러스터의 라이선스 상태(`GET /license`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LicenseStatus {
    /// none(키 없음)·active·over_limit(사용 > 권리)·expired(권리 0, 끝난 키)·invalid(쓸 수 있는 키 없음)
    pub state: SubscriptionState,
    /// 클러스터의 기준(처음 유효한 키). 키가 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub metric: Option<Metric>,
    /// 기준 단위의 사용(기준이 없으면 노드 수)
    pub used: u32,
    /// 기준 단위의 권리
    pub entitled: u32,
    /// 위트니스가 아닌 노드 수
    pub used_nodes: u32,
    /// 위트니스가 아닌 노드의 세는 코어 합
    pub used_cores: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub customer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub level: Option<Level>,
    /// 지금 권리에 든 구독형 키 가운데 가장 이른 끝
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ends_at: Option<u64>,
    /// 지금까지 이어진 초과(만료 포함)가 시작된 때
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub over_since: Option<u64>,
    /// 유예 끝(`over_since` + 30일). 그 뒤 노드 더하기와 enterprise 업데이트를 막는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub grace_until: Option<u64>,
    /// 유예가 지나 새 노드(위트니스 아님)의 합류를 막는다.
    pub join_blocked: bool,
    /// 업데이트 권리의 끝: 구독형 권리가 있으면 그 가장 늦은 끝, 영구형만 있으면 가장 늦은 `support_until`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub updates_until: Option<u64>,
    /// enterprise 채널의 새 빌드 받기를 막는다(초과 유예 뒤, 또는 영구형 유지보수 끝 + 30일 뒤).
    pub updates_blocked: bool,
    /// 이 빌드를 만든 때(개발 빌드는 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub build_date: Option<u64>,
    /// 이 빌드가 영구형 유지보수 끝보다 나중에 만들어졌다(구독형 권리 없음).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub build_after_support: bool,
    /// 키들의 끝 날짜가 달라 앞으로 권리가 사용보다 적어지는 때(시간 순, 지금 사용 기준)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub shortfalls: Vec<Shortfall>,
    /// 키(저장한 순서)
    pub keys: Vec<KeyView>,
    /// 노드마다 센 값(이름 순)
    pub nodes: Vec<NodeCount>,
    /// 이 클러스터의 ID(키 묶기에 쓴다)
    pub cluster_id: String,
    /// 저장소의 개발 키로 검증된 키가 있다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub development: bool,
}

/// 계산의 입력
pub struct Input<'a> {
    /// 저장된 키 문자열(순서대로)
    pub keys: &'a [String],
    /// 이 빌드가 믿는 공개 키
    pub public: &'a [PublicKey],
    /// 이 클러스터의 ID(정규 모양)
    pub cluster_id: &'a str,
    pub nodes: &'a [CountedNode],
    pub now: u64,
    pub build_date: Option<u64>,
}

/// 풀어 본 키
struct Parsed {
    fingerprint: String,
    license: Result<License, String>,
    /// 묶기·기준이 맞아 셀 수 있다.
    eligible: bool,
    state: KeyState,
}

/// 풀어 본 키 목록
struct Keys {
    parsed: Vec<Parsed>,
    metric: Option<Metric>,
}

impl Keys {
    fn new(input: &Input<'_>) -> Keys {
        let mut parsed: Vec<Parsed> = input
            .keys
            .iter()
            .map(|key| {
                let license = subscription::verify(key, input.public).map_err(|e| e.to_string());
                let state = match &license {
                    Err(_) => KeyState::Invalid,
                    Ok(l)
                        if l.cluster_id
                            .as_deref()
                            .is_some_and(|c| c != input.cluster_id) =>
                    {
                        KeyState::WrongCluster
                    }
                    Ok(_) => KeyState::Active,
                };
                Parsed {
                    fingerprint: fingerprint(key),
                    license,
                    eligible: state == KeyState::Active,
                    state,
                }
            })
            .collect();
        let metric = parsed
            .iter()
            .find(|p| p.eligible)
            .and_then(|p| p.license.as_ref().ok())
            .map(|l| l.metric);
        for p in &mut parsed {
            if p.eligible && p.license.as_ref().ok().map(|l| l.metric) != metric {
                p.eligible = false;
                p.state = KeyState::WrongMetric;
            }
        }
        Keys { parsed, metric }
    }

    fn eligible(&self) -> impl Iterator<Item = &License> {
        self.parsed
            .iter()
            .filter(|p| p.eligible)
            .filter_map(|p| p.license.as_ref().ok())
    }

    /// `at`에 `license`를 대체한 키(시작한 키 가운데 처음)
    fn replaced_by(&self, license: &License, at: u64) -> Option<&License> {
        self.eligible()
            .find(|k| k.starts_at <= at && k.replaces.contains(&license.id))
    }

    /// 앞으로라도 `license`를 대체할 키
    fn replacer(&self, license: &License) -> Option<&License> {
        self.eligible()
            .filter(|k| k.replaces.contains(&license.id))
            .min_by_key(|k| k.starts_at)
    }

    fn counts(&self, license: &License, at: u64) -> bool {
        license.starts_at <= at
            && license.expires_at.is_none_or(|e| at < e)
            && self.replaced_by(license, at).is_none()
    }

    fn entitled(&self, at: u64) -> u32 {
        self.eligible()
            .filter(|l| self.counts(l, at))
            .fold(0u32, |sum, l| sum.saturating_add(l.quantity))
    }

    /// 키의 시작·끝 시각(대체 시각은 대체하는 키의 시작)
    fn boundaries(&self) -> Vec<u64> {
        let mut out = Vec::new();
        for l in self.eligible() {
            out.push(l.starts_at);
            out.extend(l.expires_at);
        }
        out
    }
}

/// `metric` 단위로 센 노드 사용. `at`이 있으면 그때까지 합류한 노드만.
fn usage(nodes: &[CountedNode], metric: Option<Metric>, at: Option<u64>) -> u32 {
    nodes
        .iter()
        .filter(|n| !n.witness && at.is_none_or(|t| n.joined_at <= t))
        .fold(0u32, |sum, n| {
            sum.saturating_add(match metric {
                Some(Metric::Core) => n.counted_cores(),
                _ => 1,
            })
        })
}

/// 라이선스 상태를 계산한다.
pub fn evaluate(input: &Input<'_>) -> LicenseStatus {
    let keys = Keys::new(input);
    let now = input.now;
    let metric = keys.metric;
    let used_nodes = usage(input.nodes, Some(Metric::Node), None);
    let used_cores = usage(input.nodes, Some(Metric::Core), None);
    let used = if metric == Some(Metric::Core) {
        used_cores
    } else {
        used_nodes
    };
    let entitled = keys.entitled(now);

    let views: Vec<KeyView> = keys.parsed.iter().map(|p| view(&keys, p, now)).collect();
    let any_eligible = keys.eligible().next().is_some();
    let state = if input.keys.is_empty() {
        SubscriptionState::None
    } else if !any_eligible {
        SubscriptionState::Invalid
    } else if entitled == 0 && views.iter().any(|v| v.state == KeyState::Expired) {
        SubscriptionState::Expired
    } else if used > entitled {
        SubscriptionState::OverLimit
    } else {
        SubscriptionState::Active
    };

    let counted: Vec<&License> = keys.eligible().filter(|l| keys.counts(l, now)).collect();
    let shown = counted.first().copied().or_else(|| keys.eligible().next());
    let ends_at = counted.iter().filter_map(|l| l.expires_at).min();

    // 지금까지 이어진 초과의 시작: 경계마다(가장 이른 키의 시작보다 앞으로는 가지 않음) 그때 권리 < 그때 사용인지 거꾸로 본다.
    let floor = keys.eligible().map(|l| l.starts_at).min();
    let over_since = match floor {
        Some(floor) if any_eligible && used > entitled && floor <= now => {
            let mut points: Vec<u64> = keys.boundaries();
            points.extend(input.nodes.iter().map(|n| n.joined_at));
            points.push(floor);
            points.retain(|p| *p >= floor && *p <= now);
            points.sort_unstable_by(|a, b| b.cmp(a));
            points.dedup();
            let mut since = now;
            for p in points {
                if usage(input.nodes, metric, Some(p)) > keys.entitled(p) {
                    since = p;
                } else {
                    break;
                }
            }
            Some(since)
        }
        _ => None,
    };
    let grace_until = over_since.map(|s| s.saturating_add(GRACE_SECS));
    let join_blocked = grace_until.is_some_and(|g| now >= g);

    // 업데이트 권리: 구독형 권리가 있으면 그 끝, 영구형만 있으면 유지보수 끝
    let sub_until = counted
        .iter()
        .filter(|l| l.term == Term::Subscription)
        .filter_map(|l| l.expires_at)
        .max();
    let support_until = counted
        .iter()
        .filter(|l| l.term == Term::Perpetual)
        .filter_map(|l| l.support_until)
        .max();
    let updates_until = sub_until.or(support_until);
    let support_over =
        sub_until.is_none() && support_until.is_some_and(|s| now >= s.saturating_add(GRACE_SECS));
    let updates_blocked = join_blocked || support_over;
    let build_after_support = sub_until.is_none()
        && matches!((input.build_date, support_until), (Some(b), Some(s)) if b > s);

    // 앞으로의 부족: 앞으로 올 경계마다 지금 사용과 비교
    let mut future: Vec<u64> = keys.boundaries().into_iter().filter(|p| *p > now).collect();
    future.sort_unstable();
    future.dedup();
    let mut shortfalls: Vec<Shortfall> = Vec::new();
    let mut last = entitled;
    for at in future {
        let e = keys.entitled(at);
        if e < used && e != last && shortfalls.len() < MAX_SHORTFALLS {
            shortfalls.push(Shortfall {
                at,
                entitled: e,
                used,
            });
        }
        last = e;
    }

    let mut nodes: Vec<NodeCount> = input
        .nodes
        .iter()
        .map(|n| NodeCount {
            name: n.name.clone(),
            witness: n.witness,
            sockets: n.sockets,
            cores: n.cores,
            counted_cores: if n.witness { 0 } else { n.counted_cores() },
        })
        .collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));

    LicenseStatus {
        state,
        metric,
        used,
        entitled,
        used_nodes,
        used_cores,
        customer: shown.map(|l| l.customer.clone()),
        level: shown.map(|l| l.level),
        ends_at,
        over_since,
        grace_until,
        join_blocked,
        updates_until,
        updates_blocked,
        build_date: input.build_date,
        build_after_support,
        shortfalls,
        keys: views,
        nodes,
        cluster_id: input.cluster_id.to_string(),
        development: keys.eligible().any(|l| l.development),
    }
}

fn view(keys: &Keys, p: &Parsed, now: u64) -> KeyView {
    let Ok(l) = &p.license else {
        return KeyView {
            fingerprint: p.fingerprint.clone(),
            state: KeyState::Invalid,
            id: None,
            error: p.license.as_ref().err().cloned(),
            customer: None,
            level: None,
            metric: None,
            quantity: None,
            term: None,
            starts_at: None,
            expires_at: None,
            support_until: None,
            bound: false,
            replaces: Vec::new(),
            replaced_by: None,
            format: None,
            development: false,
        };
    };
    let replacer = if p.eligible { keys.replacer(l) } else { None };
    let state = if !p.eligible {
        p.state
    } else if keys.replaced_by(l, now).is_some() {
        KeyState::Replaced
    } else if l.starts_at > now {
        KeyState::Pending
    } else if l.expires_at.is_some_and(|e| now >= e) {
        KeyState::Expired
    } else {
        KeyState::Active
    };
    let error = match state {
        KeyState::WrongCluster => Some("the key is bound to another cluster".to_string()),
        KeyState::WrongMetric => Some(format!(
            "this cluster counts {}s; the key counts {}s",
            keys.metric.map_or("node", Metric::as_str),
            l.metric.as_str()
        )),
        _ => None,
    };
    KeyView {
        fingerprint: p.fingerprint.clone(),
        state,
        id: Some(l.id.clone()),
        error,
        customer: Some(l.customer.clone()),
        level: Some(l.level),
        metric: Some(l.metric),
        quantity: Some(l.quantity),
        term: Some(l.term),
        starts_at: Some(l.starts_at),
        expires_at: l.expires_at,
        support_until: l.support_until,
        bound: l.cluster_id.is_some(),
        replaces: l.replaces.clone(),
        replaced_by: replacer.map(|r| r.id.clone()),
        format: Some(l.format),
        development: l.development,
    }
}

/// 새 키를 넣을 수 없는 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddError {
    /// 형식·서명이 틀리거나 이미 끝난 키(400 `invalid_subscription_key`)
    Key(KeyError),
    /// 다른 클러스터에 묶인 키(400 `invalid_subscription_key`)
    WrongCluster,
    /// 클러스터의 기준과 다르다(409 `license_metric_mismatch`).
    WrongMetric { cluster: Metric, key: Metric },
    /// 같은 id의 키가 이미 있다(409 `license_exists`).
    Exists(String),
}

impl std::fmt::Display for AddError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AddError::Key(e) => e.fmt(f),
            AddError::WrongCluster => write!(
                f,
                "the license key is bound to another cluster; ask for a key bound to this cluster ID"
            ),
            AddError::WrongMetric { cluster, key } => write!(
                f,
                "this cluster counts {}s; the key counts {}s",
                cluster.as_str(),
                key.as_str()
            ),
            AddError::Exists(id) => write!(f, "a license key with id {id} is already added"),
        }
    }
}

/// 새 키 `key`를 목록에 넣을 수 있는지 본다. 되면 푼 키.
pub fn check_new(input: &Input<'_>, key: &str) -> Result<License, AddError> {
    let license = subscription::parse(key, input.public, input.now).map_err(AddError::Key)?;
    if license
        .cluster_id
        .as_deref()
        .is_some_and(|c| c != input.cluster_id)
    {
        return Err(AddError::WrongCluster);
    }
    let keys = Keys::new(input);
    if let Some(cluster) = keys.metric
        && cluster != license.metric
    {
        return Err(AddError::WrongMetric {
            cluster,
            key: license.metric,
        });
    }
    if keys
        .parsed
        .iter()
        .filter_map(|p| p.license.as_ref().ok())
        .any(|l| l.id == license.id)
    {
        return Err(AddError::Exists(license.id));
    }
    Ok(license)
}

/// "이 키를 넣으면" 미리보기
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LicensePreview {
    /// 넣을 수 있다. 아니면 `error`·`code`.
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 새 키(풀리면)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub key: Option<KeyView>,
    /// 넣기 전 상태 요약
    pub before: LicenseSummary,
    /// 넣은 뒤 상태 요약(넣을 수 없으면 `before`와 같다)
    pub after: LicenseSummary,
    /// 이 키가 내릴 옛 키 id(지금 목록에 있는 것만)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub retires: Vec<String>,
}

/// 미리보기의 상태 요약
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LicenseSummary {
    pub state: SubscriptionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub metric: Option<Metric>,
    pub used: u32,
    pub entitled: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ends_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub shortfalls: Vec<Shortfall>,
}

impl From<&LicenseStatus> for LicenseSummary {
    fn from(s: &LicenseStatus) -> LicenseSummary {
        LicenseSummary {
            state: s.state,
            metric: s.metric,
            used: s.used,
            entitled: s.entitled,
            ends_at: s.ends_at,
            shortfalls: s.shortfalls.clone(),
        }
    }
}

/// 키 `key`를 넣으면 무엇이 바뀌는지
pub fn preview(input: &Input<'_>, key: &str) -> LicensePreview {
    let before = evaluate(input);
    let summary = LicenseSummary::from(&before);
    match check_new(input, key) {
        Err(e) => {
            let code = match e {
                AddError::Key(_) | AddError::WrongCluster => "invalid_subscription_key",
                AddError::WrongMetric { .. } => "license_metric_mismatch",
                AddError::Exists(_) => "license_exists",
            };
            LicensePreview {
                ok: false,
                code: Some(code.into()),
                error: Some(e.to_string()),
                key: None,
                before: summary.clone(),
                after: summary,
                retires: Vec::new(),
            }
        }
        Ok(license) => {
            let mut keys = input.keys.to_vec();
            keys.push(key.trim().to_string());
            let after = evaluate(&Input {
                keys: &keys,
                ..*input
            });
            let new = after.keys.last().cloned();
            let retires = before
                .keys
                .iter()
                .filter_map(|k| k.id.clone())
                .filter(|id| license.replaces.contains(id))
                .collect();
            LicensePreview {
                ok: true,
                code: None,
                error: None,
                key: new,
                before: summary,
                after: LicenseSummary::from(&after),
                retires,
            }
        }
    }
}

/// 노드를 더하기 전 검사(`GET /license/join-check`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = LicenseJoinCheck))]
pub struct JoinCheck {
    /// 합류가 된다(유예 안의 초과는 경고와 함께 된다).
    pub allowed: bool,
    /// 합류하면 사용이 권리를 넘는다.
    pub over: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub metric: Option<Metric>,
    pub used: u32,
    /// 더한 뒤의 사용
    pub after: u32,
    pub entitled: u32,
    /// 모자라는 양(`after - entitled`, 넘지 않으면 0)
    pub shortfall: u32,
    /// 막히기 시작하는 때(넘을 때만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub grace_until: Option<u64>,
}

/// 소켓 `sockets`·물리 코어 `cores`(모르면 0 → 소켓당 최소치)의 노드를 더하면 어떻게 되는지. 위트니스는 세지 않는다.
pub fn join_check(
    status: &LicenseStatus,
    now: u64,
    witness: bool,
    sockets: u32,
    cores: u32,
) -> JoinCheck {
    let add = if witness {
        0
    } else if status.metric == Some(Metric::Core) {
        CountedNode {
            name: String::new(),
            witness,
            sockets,
            cores,
            joined_at: now,
        }
        .counted_cores()
    } else {
        1
    };
    let enforced = status.state != SubscriptionState::None;
    let after = status.used.saturating_add(add);
    let over = enforced && add > 0 && after > status.entitled;
    JoinCheck {
        allowed: !(over && status.join_blocked),
        over,
        metric: status.metric,
        used: status.used,
        after,
        entitled: status.entitled,
        shortfall: if over { after - status.entitled } else { 0 },
        grace_until: over.then(|| {
            status
                .grace_until
                .unwrap_or_else(|| now.saturating_add(GRACE_SECS))
        }),
    }
}

/// 옛 `GET /subscription`의 모양. 한도(`nodes`)는 노드 기준일 때만 있다.
pub fn legacy_info(status: &LicenseStatus) -> SubscriptionInfo {
    let keys: Vec<&KeyView> = status.keys.iter().filter(|k| k.id.is_some()).collect();
    // 보일 키: 지금 권리에 든 첫 키, 없으면 처음 쓸 수 있는 키
    let shown = keys
        .iter()
        .find(|k| k.state == KeyState::Active)
        .or_else(|| {
            keys.iter()
                .find(|k| !matches!(k.state, KeyState::WrongCluster | KeyState::WrongMetric))
        });
    let usable = !matches!(
        status.state,
        SubscriptionState::None | SubscriptionState::Invalid
    );
    let expires_at = status.ends_at.or_else(|| {
        status
            .keys
            .iter()
            .filter(|k| k.state == KeyState::Expired)
            .filter_map(|k| k.expires_at)
            .max()
    });
    SubscriptionInfo {
        state: status.state,
        id: shown.filter(|_| usable).and_then(|k| k.id.clone()),
        customer: status.customer.clone().filter(|_| usable),
        level: status.level.filter(|_| usable),
        nodes: (usable && status.metric == Some(Metric::Node)).then_some(status.entitled),
        used_nodes: status.used_nodes,
        expires_at: expires_at.filter(|_| usable),
        development: usable.then_some(status.development),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::numa::CpuSet;
    use crate::subscription::{
        LicensePayload, LicensePayloadV2, decode_private_key, sign, sign_v2,
    };

    const DEV_PRIVATE: &str = include_str!("../tests/fixtures/dev-license.key");
    const DAY: u64 = 86_400;
    const NOW: u64 = 1_800_000_000;
    const CLUSTER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn public() -> Vec<PublicKey> {
        vec![PublicKey::from_base64(include_str!("../keys/dev-license.pub"), true).unwrap()]
    }

    fn base(id: &str, metric: Metric, quantity: u32) -> LicensePayloadV2 {
        LicensePayloadV2 {
            id: id.into(),
            customer: "Acme".into(),
            level: Level::Standard,
            metric,
            quantity,
            term: Term::Subscription,
            issued_at: NOW - 100 * DAY,
            starts_at: None,
            expires_at: Some(NOW + 365 * DAY),
            support_until: None,
            cluster_id: None,
            replaces: vec![],
        }
    }

    fn signed(p: &LicensePayloadV2) -> String {
        sign_v2(&decode_private_key(DEV_PRIVATE).unwrap(), p).unwrap()
    }

    fn node(name: &str, cores: u32, joined_at: u64) -> CountedNode {
        CountedNode {
            name: name.into(),
            witness: false,
            sockets: 1,
            cores,
            joined_at,
        }
    }

    fn eval(keys: &[String], nodes: &[CountedNode], now: u64) -> LicenseStatus {
        evaluate(&Input {
            keys,
            public: &public(),
            cluster_id: CLUSTER,
            nodes,
            now,
            build_date: None,
        })
    }

    fn three_nodes() -> Vec<CountedNode> {
        vec![
            node("a", 8, NOW - 200 * DAY),
            node("b", 24, NOW - 200 * DAY),
            CountedNode {
                witness: true,
                ..node("w", 2, NOW - 200 * DAY)
            },
        ]
    }

    #[test]
    fn no_keys_is_none_and_never_blocks() {
        let s = eval(&[], &three_nodes(), NOW);
        assert_eq!(s.state, SubscriptionState::None);
        assert_eq!((s.used, s.entitled, s.used_nodes), (2, 0, 2));
        assert!(!s.join_blocked && !s.updates_blocked);
        assert_eq!(s.over_since, None);
        let j = join_check(&s, NOW, false, 1, 8);
        assert!(j.allowed && !j.over);
    }

    #[test]
    fn stacked_keys_add_up() {
        let keys = vec![
            signed(&base("k1", Metric::Core, 32)),
            signed(&base("k2", Metric::Core, 16)),
        ];
        let s = eval(&keys, &three_nodes(), NOW);
        // a: 8 물리 → 16, b: 24, 위트니스 0
        assert_eq!(s.metric, Some(Metric::Core));
        assert_eq!((s.used, s.entitled), (40, 48));
        assert_eq!(s.state, SubscriptionState::Active);
        assert_eq!(s.used_cores, 40);
        assert!(s.keys.iter().all(|k| k.state == KeyState::Active));
        assert_eq!(s.nodes[0].counted_cores, 16);
        assert_eq!(s.nodes[2].counted_cores, 0);
    }

    #[test]
    fn replaces_retire_old_keys_from_the_new_start() {
        let old = signed(&base("acme-2026", Metric::Node, 2));
        let renewal = signed(&LicensePayloadV2 {
            starts_at: Some(NOW + 10 * DAY),
            expires_at: Some(NOW + 400 * DAY),
            quantity: 3,
            replaces: vec!["acme-2026".into()],
            ..base("acme-2027", Metric::Node, 3)
        });
        let keys = vec![old, renewal];
        let s = eval(&keys, &three_nodes(), NOW);
        assert_eq!(s.entitled, 2);
        assert_eq!(s.keys[0].state, KeyState::Active);
        assert_eq!(s.keys[0].replaced_by.as_deref(), Some("acme-2027"));
        assert_eq!(s.keys[1].state, KeyState::Pending);
        // 시작한 날부터 옛 키를 세지 않는다(겹친 동안 두 번 세지 않음).
        let s = eval(&keys, &three_nodes(), NOW + 10 * DAY);
        assert_eq!(s.entitled, 3);
        assert_eq!(s.keys[0].state, KeyState::Replaced);
        assert_eq!(s.keys[1].state, KeyState::Active);
    }

    #[test]
    fn one_metric_per_cluster() {
        let keys = vec![
            signed(&base("n1", Metric::Node, 3)),
            signed(&base("c1", Metric::Core, 64)),
        ];
        let s = eval(&keys, &three_nodes(), NOW);
        assert_eq!(s.metric, Some(Metric::Node));
        assert_eq!(s.entitled, 3);
        assert_eq!(s.keys[1].state, KeyState::WrongMetric);
        let input = Input {
            keys: &keys[..1],
            public: &public(),
            cluster_id: CLUSTER,
            nodes: &three_nodes(),
            now: NOW,
            build_date: None,
        };
        assert_eq!(
            check_new(&input, &keys[1]),
            Err(AddError::WrongMetric {
                cluster: Metric::Node,
                key: Metric::Core
            })
        );
        assert_eq!(
            AddError::WrongMetric {
                cluster: Metric::Core,
                key: Metric::Node
            }
            .to_string(),
            "this cluster counts cores; the key counts nodes"
        );
        // 같은 id는 두 번 넣지 않는다.
        assert_eq!(
            check_new(&input, &keys[0]),
            Err(AddError::Exists("n1".into()))
        );
    }

    #[test]
    fn keys_bound_to_another_cluster_do_not_count() {
        let bound_here = signed(&LicensePayloadV2 {
            cluster_id: Some(format!("sha256:{}", CLUSTER.to_uppercase())),
            ..base("here", Metric::Node, 2)
        });
        let elsewhere = signed(&LicensePayloadV2 {
            cluster_id: Some("f".repeat(64)),
            ..base("there", Metric::Node, 5)
        });
        let keys = vec![bound_here.clone(), elsewhere.clone()];
        let s = eval(&keys, &three_nodes(), NOW);
        assert_eq!(s.entitled, 2);
        assert!(s.keys[0].bound);
        assert_eq!(s.keys[1].state, KeyState::WrongCluster);
        let input = Input {
            keys: &[],
            public: &public(),
            cluster_id: CLUSTER,
            nodes: &[],
            now: NOW,
            build_date: None,
        };
        assert_eq!(check_new(&input, &elsewhere), Err(AddError::WrongCluster));
        assert!(check_new(&input, &bound_here).is_ok());
        // 다른 클러스터 키뿐이면 invalid
        assert_eq!(
            eval(&[elsewhere], &three_nodes(), NOW).state,
            SubscriptionState::Invalid
        );
    }

    #[test]
    fn grace_starts_when_the_shortfall_starts() {
        // 노드 2대 키, 세 번째 노드가 NOW에 합류
        let keys = vec![signed(&base("k", Metric::Node, 2))];
        let mut nodes = three_nodes();
        nodes.push(node("c", 8, NOW));
        let s = eval(&keys, &nodes, NOW + 5 * DAY);
        assert_eq!(s.state, SubscriptionState::OverLimit);
        assert_eq!(s.over_since, Some(NOW));
        assert_eq!(s.grace_until, Some(NOW + 30 * DAY));
        assert!(!s.join_blocked && !s.updates_blocked);
        let j = join_check(&s, NOW + 5 * DAY, false, 1, 0);
        assert!(j.allowed && j.over);
        assert_eq!((j.after, j.entitled, j.shortfall), (4, 2, 2));
        // 경계: 30일째부터 막힌다.
        let s = eval(&keys, &nodes, NOW + 30 * DAY - 1);
        assert!(!s.join_blocked);
        let s = eval(&keys, &nodes, NOW + 30 * DAY);
        assert!(s.join_blocked && s.updates_blocked);
        let j = join_check(&s, NOW + 30 * DAY, false, 1, 0);
        assert!(!j.allowed);
        // 위트니스는 막지 않는다.
        assert!(join_check(&s, NOW + 30 * DAY, true, 1, 0).allowed);
    }

    #[test]
    fn expiry_starts_the_grace_at_the_end_date() {
        let keys = vec![signed(&LicensePayloadV2 {
            expires_at: Some(NOW),
            ..base("k", Metric::Node, 5)
        })];
        let s = eval(&keys, &three_nodes(), NOW + DAY);
        assert_eq!(s.state, SubscriptionState::Expired);
        assert_eq!(s.over_since, Some(NOW));
        assert_eq!(s.keys[0].state, KeyState::Expired);
        assert!(!s.join_blocked);
        assert!(eval(&keys, &three_nodes(), NOW + 31 * DAY).join_blocked);
        let legacy = legacy_info(&s);
        assert_eq!(legacy.state, SubscriptionState::Expired);
        assert_eq!(legacy.expires_at, Some(NOW));
        assert_eq!(legacy.id.as_deref(), Some("k"));
    }

    #[test]
    fn a_new_key_ends_the_overage() {
        let mut nodes = three_nodes();
        nodes.push(node("c", 8, NOW));
        let keys = vec![
            signed(&base("k", Metric::Node, 2)),
            signed(&LicensePayloadV2 {
                starts_at: Some(NOW + 40 * DAY),
                ..base("add", Metric::Node, 1)
            }),
        ];
        assert!(eval(&keys, &nodes, NOW + 39 * DAY).join_blocked);
        let s = eval(&keys, &nodes, NOW + 40 * DAY);
        assert_eq!(s.state, SubscriptionState::Active);
        assert_eq!(s.over_since, None);
        assert!(!s.join_blocked);
    }

    #[test]
    fn future_shortfalls_are_listed() {
        // 코어 48 + 16(2027-03 끝) — 사용 40에서 64 → 48 → 0
        let keys = vec![
            signed(&LicensePayloadV2 {
                expires_at: Some(NOW + 300 * DAY),
                ..base("main", Metric::Core, 32)
            }),
            signed(&LicensePayloadV2 {
                expires_at: Some(NOW + 60 * DAY),
                ..base("add", Metric::Core, 16)
            }),
        ];
        let s = eval(&keys, &three_nodes(), NOW);
        assert_eq!((s.used, s.entitled), (40, 48));
        assert_eq!(s.ends_at, Some(NOW + 60 * DAY));
        assert_eq!(
            s.shortfalls,
            vec![
                Shortfall {
                    at: NOW + 60 * DAY,
                    entitled: 32,
                    used: 40
                },
                Shortfall {
                    at: NOW + 300 * DAY,
                    entitled: 0,
                    used: 40
                },
            ]
        );
    }

    #[test]
    fn perpetual_keys_keep_running_but_updates_end() {
        let keys = vec![signed(&LicensePayloadV2 {
            term: Term::Perpetual,
            expires_at: None,
            support_until: Some(NOW + 10 * DAY),
            ..base("perm", Metric::Node, 5)
        })];
        let s = eval(&keys, &three_nodes(), NOW + 1000 * DAY);
        assert_eq!(s.state, SubscriptionState::Active);
        assert_eq!(s.ends_at, None);
        assert_eq!(s.updates_until, Some(NOW + 10 * DAY));
        assert!(s.updates_blocked);
        assert!(!s.join_blocked);
        // 유지보수 끝 + 30일 전에는 막지 않는다.
        assert!(!eval(&keys, &three_nodes(), NOW + 39 * DAY).updates_blocked);
        // 빌드 날짜가 유지보수 끝보다 뒤면 알린다.
        let with_build = |build| {
            evaluate(&Input {
                keys: &keys,
                public: &public(),
                cluster_id: CLUSTER,
                nodes: &three_nodes(),
                now: NOW,
                build_date: Some(build),
            })
        };
        assert!(with_build(NOW + 11 * DAY).build_after_support);
        assert!(!with_build(NOW + 10 * DAY).build_after_support);
        // 구독형 권리가 함께 있으면 업데이트는 그 끝까지다.
        let mut both = keys.clone();
        both.push(signed(&base("sub", Metric::Node, 1)));
        let s = eval(&both, &three_nodes(), NOW + 100 * DAY);
        assert_eq!(s.updates_until, Some(NOW + 365 * DAY));
        assert!(!s.updates_blocked);
    }

    #[test]
    fn opl1_keys_read_as_node_subscriptions() {
        let key = sign(
            &decode_private_key(DEV_PRIVATE).unwrap(),
            &LicensePayload {
                id: "old".into(),
                customer: "Old Corp".into(),
                level: Level::Premium,
                nodes: 3,
                issued_at: NOW - DAY,
                expires_at: NOW + 30 * DAY,
            },
        )
        .unwrap();
        let s = eval(&[key], &three_nodes(), NOW);
        assert_eq!(s.metric, Some(Metric::Node));
        assert_eq!((s.used, s.entitled), (2, 3));
        assert_eq!(s.keys[0].format, Some(1));
        let legacy = legacy_info(&s);
        assert_eq!(
            serde_json::to_value(&legacy).unwrap(),
            serde_json::json!({
                "state": "active", "id": "old", "customer": "Old Corp", "level": "premium",
                "nodes": 3, "used_nodes": 2, "expires_at": NOW + 30 * DAY, "development": true,
            })
        );
    }

    #[test]
    fn invalid_keys_are_listed_with_a_fingerprint() {
        let s = eval(&["garbage".into()], &three_nodes(), NOW);
        assert_eq!(s.state, SubscriptionState::Invalid);
        assert_eq!(s.keys[0].state, KeyState::Invalid);
        assert_eq!(s.keys[0].fingerprint, fingerprint("garbage"));
        assert!(s.keys[0].error.is_some());
        assert_eq!(
            serde_json::to_value(legacy_info(&s)).unwrap(),
            serde_json::json!({ "state": "invalid", "used_nodes": 2 })
        );
    }

    #[test]
    fn preview_shows_the_change() {
        let old = signed(&base("acme-2026", Metric::Core, 32));
        let new = signed(&LicensePayloadV2 {
            quantity: 64,
            replaces: vec!["acme-2026".into()],
            ..base("acme-2027", Metric::Core, 64)
        });
        let keys = vec![old];
        let input = Input {
            keys: &keys,
            public: &public(),
            cluster_id: CLUSTER,
            nodes: &three_nodes(),
            now: NOW,
            build_date: None,
        };
        let p = preview(&input, &new);
        assert!(p.ok, "{p:?}");
        assert_eq!((p.before.entitled, p.after.entitled), (32, 64));
        assert_eq!(p.before.state, SubscriptionState::OverLimit);
        assert_eq!(p.after.state, SubscriptionState::Active);
        assert_eq!(p.retires, vec!["acme-2026".to_string()]);
        assert_eq!(p.key.unwrap().id.as_deref(), Some("acme-2027"));
        let bad = preview(&input, &signed(&base("n", Metric::Node, 1)));
        assert!(!bad.ok);
        assert_eq!(bad.code.as_deref(), Some("license_metric_mismatch"));
        assert_eq!(bad.after, bad.before);
    }

    #[test]
    fn cores_are_physical_with_a_socket_minimum() {
        let mut t = NodeTopology {
            sockets: 2,
            threads_per_core: 2,
            cpus: "0-47".parse::<CpuSet>().unwrap(),
            siblings: (0..24)
                .map(|i| format!("{i},{}", i + 24).parse::<CpuSet>().unwrap())
                .collect(),
            ..NodeTopology::default()
        };
        assert_eq!(node_cores(Some(&t), 48), (2, 24));
        // 형제 목록 없이 스레드 수만 알면 나눈다.
        t.siblings.clear();
        assert_eq!(node_cores(Some(&t), 48), (2, 24));
        // 2소켓 24코어는 32로 센다(소켓당 16).
        let n = CountedNode {
            sockets: 2,
            cores: 24,
            ..node("x", 0, 0)
        };
        assert_eq!(n.counted_cores(), 32);
        let n = CountedNode {
            sockets: 2,
            cores: 64,
            ..node("x", 0, 0)
        };
        assert_eq!(n.counted_cores(), 64);
        // 토폴로지가 없거나 탐침이 실패하면 소켓 1, 논리 CPU
        assert_eq!(node_cores(None, 12), (1, 12));
        t.error = Some("probe failed".into());
        assert_eq!(node_cores(Some(&t), 48), (1, 48));
    }

    #[test]
    fn node_ids_carry_the_join_time() {
        let id = Uuid::now_v7();
        let at = joined_at(id);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(at <= now && at + 5 >= now);
        assert_eq!(joined_at(Uuid::nil()), 0);
    }

    #[test]
    fn join_check_counts_cores_for_core_clusters() {
        let keys = vec![signed(&base("c", Metric::Core, 48))];
        let s = eval(&keys, &three_nodes(), NOW);
        // 소켓 2, 코어 모름 → 32
        let j = join_check(&s, NOW, false, 2, 0);
        assert_eq!((j.used, j.after, j.entitled, j.shortfall), (40, 72, 48, 24));
        assert!(j.allowed && j.over);
        assert_eq!(j.grace_until, Some(NOW + GRACE_SECS));
        let j = join_check(&s, NOW, false, 0, 4);
        assert_eq!(j.after, 56);
    }
}
