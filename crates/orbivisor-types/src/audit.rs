//! 감사 로그 항목. 각 노드가 바꾸는 API 요청·로그인·콘솔 열기를 한 줄 JSON으로 적는다.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::Role;

/// 감사 로그 한 줄
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AuditEntry {
    /// UUID v7
    pub id: Uuid,
    /// 유닉스 밀리초
    pub time: u64,
    /// 적은 노드의 이름
    pub node: String,
    /// 사용자 이름. 인증 전이나 실패면 없다.
    pub user: Option<String>,
    pub user_id: Option<Uuid>,
    pub role: Option<Role>,
    pub auth: AuditAuth,
    /// 클라이언트 IP
    pub ip: String,
    pub method: String,
    /// 쿼리를 뺀 경로(`/api/v1` 아래)
    pub path: String,
    /// `"<METHOD> <라우트 템플릿>"`(예: `POST /vms/{key}/actions/start`)
    pub action: String,
    pub target: Option<AuditTarget>,
    /// 응답 상태
    pub status: u16,
    pub duration_ms: u64,
    /// 핸들러가 남긴 짧은 문자열(비밀은 넣지 않는다)
    pub detail: Option<String>,
    /// 응답 상태만으로는 알 수 없는 결과(계획 77-7 — 핸들러가 적는다). 없으면 상태대로다(옛 노드의 항목도).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub outcome: Option<AuditOutcome>,
    /// 이 요청이 시작한 Task(202 — 일의 결과는 Task에 남는다). 여럿이면 처음 것.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub task: Option<Uuid>,
    /// 이 요청이 다룬 폴더의 id(계획 83 리뷰 1 — 폴더 기록 탭 거르기): 폴더 쓰기의 그 폴더와 옛·새 부모, grant의 대상
    /// 폴더, 옮기기의 대상·원본 폴더. 경로 문자열 대신 id로 맞춰 이름을 바꿔도 옛 줄이 남고 같은 이름이 섞이지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub folders: Vec<Uuid>,
}

/// 상태 번호와 다른 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    /// 미리 보기(`dry_run`) — 계획·확인만 하고 아무것도 바꾸지 않았다(200)
    DryRun,
    /// 실패했지만 응답은 성공 꼴(로그인 화면으로 보내는 302 — OIDC 콜백의 실패)
    Failed,
}

/// 요청을 인증한 방식
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuditAuth {
    Session,
    Token,
    None,
}

/// 요청의 대상(라우트 템플릿의 첫 경로 조각과 첫 매개변수 값)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AuditTarget {
    /// 예: `vms`
    pub kind: String,
    /// 예: `web-1`
    pub key: String,
}

/// 감사 로그 거르기
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditQuery {
    /// 이 시각(유닉스 밀리초)부터(포함)
    pub since: u64,
    /// 이 시각까지(포함)
    pub until: u64,
    /// 사용자 이름이 정확히 같은 것
    pub user: Option<String>,
    /// `action`이나 `path`에 이 문자열이 들어 있는 것(VM 동작은 템플릿이 같아 경로로 가른다)
    pub action: Option<String>,
    /// 돌려줄 최대 개수
    pub limit: u32,
    /// 이 폴더들 가운데 하나에 관한 것만(계획 83 리뷰 1 — 폴더 기록 탭): 항목의 `folders`, 경로 조각이나 대상 열쇠가 그
    /// id인 것. 옛 노드는 이 칸을 모르고 버리므로 부르는 쪽이 그 노드의 결과를 다시 거른다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<HashSet<Uuid>>,
    /// `folders`의 경로(`/team-a`, 리뷰 2): `folders`가 빈 옛 줄(폴더 id를 남기기 전)은 설명(`detail`)에 이 경로가
    /// 낱말로 든 것도 맞는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folder_paths: Vec<String>,
}

impl AuditQuery {
    /// `limit`의 최댓값
    pub const MAX_LIMIT: u32 = 5000;

    pub fn matches(&self, entry: &AuditEntry) -> bool {
        (self.since..=self.until).contains(&entry.time)
            && self
                .user
                .as_deref()
                .is_none_or(|u| entry.user.as_deref() == Some(u))
            && self
                .action
                .as_deref()
                .is_none_or(|a| entry.action.contains(a) || entry.path.contains(a))
            && self
                .folders
                .as_ref()
                .is_none_or(|f| touches_folders(entry, f, &self.folder_paths))
    }
}

/// 항목이 폴더 `folders` 가운데 하나에 관한 것인지: 남긴 폴더 id, 경로 조각(`/folders/{id}/members`), 대상 열쇠.
/// 폴더 id를 남기지 않은 옛 줄은 설명에 폴더 경로(`paths`)가 낱말로 든 것도(`/team-a`는 `/team-ab`에 맞지 않는다).
pub fn touches_folders(entry: &AuditEntry, folders: &HashSet<Uuid>, paths: &[String]) -> bool {
    let id_in = |s: &str| Uuid::parse_str(s).is_ok_and(|id| folders.contains(&id));
    let mentions = |detail: &str, path: &str| {
        detail.match_indices(path).any(|(at, _)| {
            let before = detail[..at].chars().next_back();
            let after = detail[at + path.len()..].chars().next();
            before.is_none_or(|c| c == ' ' || c == '(')
                && after.is_none_or(|c| matches!(c, ' ' | ',' | ';' | ')'))
        })
    };
    entry.folders.iter().any(|id| folders.contains(id))
        || entry.path.split('/').any(id_in)
        || entry.target.as_ref().is_some_and(|t| id_in(&t.key))
        || (entry.folders.is_empty()
            && entry
                .detail
                .as_deref()
                .is_some_and(|d| paths.iter().any(|p| mentions(d, p))))
}

/// `GET /audit`의 응답: 모든 노드의 항목을 합친 것
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AuditResponse {
    /// 시간 내림차순
    pub entries: Vec<AuditEntry>,
    /// 읽지 못한 노드의 이름(정렬)
    pub unreachable: Vec<String>,
    /// 감사 로그를 끈 노드의 이름(정렬)
    pub disabled: Vec<String>,
    /// 조건에 맞는 항목이 `limit`보다 많아 잘랐다.
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time: u64, user: Option<&str>, action: &str) -> AuditEntry {
        AuditEntry {
            id: Uuid::now_v7(),
            time,
            node: "n1".into(),
            user: user.map(Into::into),
            user_id: None,
            role: None,
            auth: AuditAuth::None,
            ip: "127.0.0.1".into(),
            method: "POST".into(),
            path: "/vms/web-1/actions/start".into(),
            action: action.into(),
            target: None,
            status: 200,
            duration_ms: 1,
            detail: None,
            outcome: None,
            task: None,
            folders: Vec::new(),
        }
    }

    fn query() -> AuditQuery {
        AuditQuery {
            since: 100,
            until: 200,
            user: None,
            action: None,
            limit: 10,
            folders: None,
            folder_paths: Vec::new(),
        }
    }

    #[test]
    fn folders_match_by_id_not_by_name() {
        let (f, g) = (Uuid::now_v7(), Uuid::now_v7());
        let q = AuditQuery {
            folders: Some(HashSet::from([f])),
            ..query()
        };
        assert!(!q.matches(&entry(150, None, "x")));
        let noted = AuditEntry {
            folders: vec![g, f],
            ..entry(150, None, "POST /folders/{id}/members")
        };
        assert!(q.matches(&noted));
        let by_path = AuditEntry {
            path: format!("/folders/{f}"),
            ..entry(150, None, "PATCH /folders/{id}")
        };
        assert!(q.matches(&by_path));
        let other = AuditEntry {
            folders: vec![g],
            detail: Some(format!("folder create /{f}")),
            ..entry(150, None, "POST /folders")
        };
        assert!(!q.matches(&other));
        // 옛 노드가 읽는 꼴: 칸이 없으면 거르지 않는다.
        let json = serde_json::to_value(query()).unwrap();
        assert!(json.get("folders").is_none() && json.get("folder_paths").is_none());
    }

    /// 리뷰 2: 폴더 id가 없는 옛 줄은 설명의 경로로도 맞춘다(낱말로만).
    #[test]
    fn old_lines_match_by_the_path_in_the_detail() {
        let f = Uuid::now_v7();
        let q = AuditQuery {
            folders: Some(HashSet::from([f])),
            folder_paths: vec!["/team-a".into()],
            ..query()
        };
        let old = |detail: &str| AuditEntry {
            detail: Some(detail.into()),
            ..entry(150, None, "POST /folders/{id}/members")
        };
        assert!(q.matches(&old("move vm web-1 -> /team-a")));
        assert!(q.matches(&old("folder create /team-a (vm)")));
        assert!(!q.matches(&old("move vm web-1 -> /team-ab")));
        assert!(!q.matches(&old("move vm web-1 -> /team-a/sub")));
        // 폴더 id를 남긴 새 줄은 id로만 맞춘다.
        let noted = AuditEntry {
            folders: vec![Uuid::now_v7()],
            ..old("move vm web-1 -> /team-a")
        };
        assert!(!q.matches(&noted));
    }

    #[test]
    fn time_range_is_inclusive() {
        let q = query();
        assert!(q.matches(&entry(100, None, "x")));
        assert!(q.matches(&entry(200, None, "x")));
        assert!(!q.matches(&entry(99, None, "x")));
        assert!(!q.matches(&entry(201, None, "x")));
    }

    #[test]
    fn user_must_match_exactly() {
        let q = AuditQuery {
            user: Some("alice".into()),
            ..query()
        };
        assert!(q.matches(&entry(150, Some("alice"), "x")));
        assert!(!q.matches(&entry(150, Some("alice2"), "x")));
        assert!(!q.matches(&entry(150, None, "x")));
    }

    #[test]
    fn action_matches_a_substring() {
        let q = AuditQuery {
            action: Some("/vms/".into()),
            ..query()
        };
        assert!(q.matches(&entry(150, None, "POST /vms/{key}/actions/start")));
        let login = AuditEntry {
            path: "/auth/login".into(),
            ..entry(150, None, "POST /auth/login")
        };
        assert!(!q.matches(&login));
    }

    #[test]
    fn action_also_matches_a_substring_of_the_path() {
        // VM 동작은 action 템플릿이 같아 경로(`/vms/web-1/actions/start`)로 가른다.
        let q = AuditQuery {
            action: Some("actions/start".into()),
            ..query()
        };
        assert!(q.matches(&entry(150, None, "POST /vms/{key}/actions/{action}")));
        let q = AuditQuery {
            action: Some("actions/stop".into()),
            ..query()
        };
        assert!(!q.matches(&entry(150, None, "POST /vms/{key}/actions/{action}")));
    }

    #[test]
    fn entry_serializes_auth_in_snake_case() {
        let json = serde_json::to_value(entry(1, None, "x")).unwrap();
        assert_eq!(json["auth"], "none");
        assert_eq!(json["user"], serde_json::Value::Null);
        let back: AuditEntry = serde_json::from_value(json).unwrap();
        assert_eq!(back.auth, AuditAuth::None);
    }
}
