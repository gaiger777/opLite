//! 노드 로그(계획 138-1): 노드 상세 "로그" 탭과 `GET /nodes/{key}/logs`가 노드의 journald를 정해 둔 출처로만 읽는다. 노드
//! 사이 RPC `ReadLogs`·`LogSources`의 요청·답이기도 하다. 읽는 쪽은 `orbivisor_driver::journal`이다.

use serde::{Deserialize, Serialize};

/// 노드 로그 출처(고정 목록 — 요청이 유닛 이름을 정하지 못한다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NodeLogSource {
    /// Orbivisor 데몬
    Orbivisord,
    /// 커널(`journalctl -k`)
    Kernel,
    /// OVN·OVS
    Network,
    /// 잠금·iSCSI·다중 경로
    Storage,
    /// 노드에 있는 ceph-mon·osd·mgr 유닛(systemd에서 찾는다)
    Ceph,
    /// 부팅·systemd(PID 1)·NetworkManager·chronyd
    System,
}

impl NodeLogSource {
    pub const ALL: [Self; 6] = [
        Self::Orbivisord,
        Self::Kernel,
        Self::Network,
        Self::Storage,
        Self::Ceph,
        Self::System,
    ];

    /// 이 출처의 고정 유닛(`-u`). 커널은 `-k`, Ceph는 노드에서 찾으므로 비어 있다.
    pub fn units(self) -> &'static [&'static str] {
        match self {
            Self::Orbivisord => &["orbivisord.service"],
            Self::Kernel | Self::Ceph => &[],
            Self::Network => &[
                "ovn-controller.service",
                "ovn-northd.service",
                "ovs-vswitchd.service",
                "ovsdb-server.service",
            ],
            Self::Storage => &[
                "sanlock.service",
                "wdmd.service",
                "iscsid.service",
                "multipathd.service",
            ],
            // PID 1의 줄은 `init.scope`에 있다(`systemd.service`라는 유닛은 없다).
            Self::System => &["init.scope", "NetworkManager.service", "chronyd.service"],
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Orbivisord => "orbivisord",
            Self::Kernel => "kernel",
            Self::Network => "network",
            Self::Storage => "storage",
            Self::Ceph => "ceph",
            Self::System => "system",
        }
    }
}

/// 로그 수준. 질의에서는 "이 수준 이상"이다.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// emerg·alert·crit·err(우선순위 0~3)
    Error,
    /// warning(4)
    Warning,
    /// notice·info(5~6)
    Info,
    /// debug(7) — 질의에서는 전부
    #[default]
    Debug,
}

impl LogLevel {
    /// `journalctl -p`에 넘기는 우선순위(이것까지)
    pub fn max_priority(self) -> u8 {
        match self {
            Self::Error => 3,
            Self::Warning => 4,
            Self::Info => 6,
            Self::Debug => 7,
        }
    }

    /// journald `PRIORITY`(0~7)의 수준
    pub fn from_priority(priority: u8) -> Self {
        match priority {
            0..=3 => Self::Error,
            4 => Self::Warning,
            5 | 6 => Self::Info,
            _ => Self::Debug,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }
}

/// 노드 로그 읽기(노드 사이 RPC `ReadLogs`의 요청). 커서가 없으면 `until`(없으면 지금)부터 앞으로 새 것부터, `before_cursor`면
/// 그 줄보다 앞으로(더 앞 보기), `after_cursor`면 그 줄 뒤로(따라 보기) 읽는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeLogQuery {
    pub source: NodeLogSource,
    /// 이 수준 이상
    #[serde(default)]
    pub level: LogLevel,
    /// 이 시각(유닉스 밀리초)부터
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
    /// 이 시각까지
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    /// 돌려줄 최대 줄 수(1~[`Self::MAX_LIMIT`])
    pub limit: u32,
    /// 글에 이 글자가 그대로 든 줄만(대소문자 무시, 많아야 [`Self::MAX_SEARCH`]자)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_cursor: Option<String>,
}

impl NodeLogQuery {
    pub const DEFAULT_LIMIT: u32 = 200;
    pub const MAX_LIMIT: u32 = 1000;
    /// 찾기 글의 최대 글자 수
    pub const MAX_SEARCH: usize = 200;
    /// 커서의 최대 길이
    pub const MAX_CURSOR: usize = 512;
    /// 줄 글의 최대 바이트(넘으면 자르고 `truncated`)
    pub const MAX_MESSAGE: usize = 8 * 1024;

    pub fn new(source: NodeLogSource) -> Self {
        Self {
            source,
            level: LogLevel::Debug,
            since_ms: None,
            until_ms: None,
            limit: Self::DEFAULT_LIMIT,
            search: None,
            before_cursor: None,
            after_cursor: None,
        }
    }

    /// 요청 검사(잘못이면 사람이 읽을 까닭)
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=Self::MAX_LIMIT).contains(&self.limit) {
            return Err(format!("limit must be between 1 and {}", Self::MAX_LIMIT));
        }
        if let Some(s) = &self.search
            && s.chars().count() > Self::MAX_SEARCH
        {
            return Err(format!(
                "search must be at most {} characters",
                Self::MAX_SEARCH
            ));
        }
        if let (Some(since), Some(until)) = (self.since_ms, self.until_ms)
            && since > until
        {
            return Err("since must not be after until".into());
        }
        if self.before_cursor.is_some() && self.after_cursor.is_some() {
            return Err("give before_cursor or after_cursor, not both".into());
        }
        for cursor in [&self.before_cursor, &self.after_cursor]
            .into_iter()
            .flatten()
        {
            if !valid_cursor(cursor) {
                return Err("invalid cursor".into());
            }
        }
        Ok(())
    }
}

/// journald 커서 꼴(`s=…;i=…;b=…;m=…;t=…;x=…` — 영숫자와 `=;-`만, 512자까지)
pub fn valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty()
        && cursor.len() <= NodeLogQuery::MAX_CURSOR
        && cursor
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'=' | b';' | b'-'))
}

/// 로그 한 줄(비밀 같은 값은 가린 뒤)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeLogLine {
    /// 시각(유닉스 밀리초)
    pub at: u64,
    pub level: LogLevel,
    /// systemd 유닛(없으면 syslog 이름 — 커널은 `kernel`)
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub pid: Option<u32>,
    pub message: String,
    /// 글이 8 KiB를 넘어 잘렸다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// 이 줄의 journald 커서(따라 보기·더 앞 보기)
    pub cursor: String,
}

/// 노드 로그 읽기의 답
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeLogs {
    /// 새 것부터
    pub lines: Vec<NodeLogLine>,
    /// 읽은 방향으로 마지막에 훑은 줄의 커서(찾기로 걸러진 줄 포함). 더 앞 보기는 이것을 `before_cursor`로, 따라 보기는
    /// `after_cursor`로 넘긴다. 훑은 줄이 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub cursor: Option<String>,
    /// 훑은 줄이 상한에 닿았다 — 그 방향으로 더 있을 수 있다.
    #[serde(default)]
    pub more: bool,
}

/// 출처 하나와 이 노드가 그 유닛을 가졌는지
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeLogSourceInfo {
    pub id: NodeLogSource,
    pub available: bool,
}

/// 노드 로그를 읽지 못한 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogsError {
    /// 이 노드에는 journald가 없다(macOS 개발 노드)·journalctl을 돌리지 못했다.
    Unavailable(String),
    /// 잘못된 요청
    Invalid(String),
    /// journalctl이 실패했다.
    Failed(String),
    /// 그 노드에 묻지 못했다(노드 사이 연결).
    Unreachable(String),
}

impl std::fmt::Display for LogsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(m) | Self::Invalid(m) | Self::Failed(m) | Self::Unreachable(m) => {
                f.write_str(m)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_map_to_journald_priorities() {
        assert_eq!(LogLevel::Error.max_priority(), 3);
        assert_eq!(LogLevel::Warning.max_priority(), 4);
        assert_eq!(LogLevel::Info.max_priority(), 6);
        assert_eq!(LogLevel::Debug.max_priority(), 7);
        for (p, l) in [
            (0, LogLevel::Error),
            (3, LogLevel::Error),
            (4, LogLevel::Warning),
            (5, LogLevel::Info),
            (6, LogLevel::Info),
            (7, LogLevel::Debug),
        ] {
            assert_eq!(LogLevel::from_priority(p), l);
        }
        assert_eq!(
            serde_json::to_value(NodeLogSource::Orbivisord).unwrap(),
            "orbivisord"
        );
        assert_eq!(serde_json::to_value(LogLevel::Warning).unwrap(), "warning");
    }

    #[test]
    fn queries_are_checked() {
        let ok = NodeLogQuery::new(NodeLogSource::Kernel);
        assert_eq!(ok.validate(), Ok(()));
        let bad = |f: fn(&mut NodeLogQuery)| {
            let mut q = ok.clone();
            f(&mut q);
            q.validate().unwrap_err()
        };
        assert!(bad(|q| q.limit = 0).contains("limit"));
        assert!(bad(|q| q.limit = 1001).contains("limit"));
        assert!(bad(|q| q.search = Some("가".repeat(201))).contains("search"));
        assert!(
            bad(|q| {
                q.since_ms = Some(2);
                q.until_ms = Some(1);
            })
            .contains("since")
        );
        assert!(bad(|q| q.after_cursor = Some("s=1;i=2 -u x".into())).contains("cursor"));
        assert!(
            bad(|q| {
                q.after_cursor = Some("s=1".into());
                q.before_cursor = Some("s=2".into());
            })
            .contains("not both")
        );
        let mut q = ok.clone();
        q.search = Some("가".repeat(200));
        q.after_cursor = Some("s=0b5a;i=1f3;b=9c1e-2;m=3f2a1b;t=5f0e1d2c3b4a5;x=1a2b3c4d".into());
        assert_eq!(q.validate(), Ok(()));
    }
}
