//! 앞 판으로 내려갈 수 있는지 보는 확인(계획 179)의 입출력. 지금 판이 상태를 [`CheckItem`] 줄들로 주면, 내려갈 판의
//! `orbivisord check-state`가 자기 자료형으로 읽어 보고 [`StateReport`]로 답한다. 답에는 **값을 싣지 않는다**(상태에는 비밀이 있다):
//! 종류·이름·id와 칸의 길뿐이다.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// 입출력의 꼴
pub const CHECK_FORMAT: u32 = 1;
/// 저장하고 보이는 문제 수
pub const MAX_PROBLEMS: usize = 200;
/// `check-state`가 내는 문제 수(지금 판의 답을 빼기 전이라 넉넉하다)
pub const MAX_REPORTED: usize = 10_000;
/// 문제 하나에 적는 칸의 길 수
const MAX_PATHS: usize = 20;

/// 표준 입력의 한 줄. 첫 줄은 [`CheckItem::Head`]다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckItem {
    Head {
        format: u32,
        data_format: u32,
        schema_version: u32,
    },
    /// 리소스 하나. 모르는 종류가 줄 전체의 오류가 되지 않게 `kind`는 글자다.
    Object { kind: String, resource: Value },
    /// 설정 이력 한 줄
    History { row: Value },
    /// 남은 Raft 로그 한 줄(풀지 않은 그대로)
    Log { index: u64, entry: Value },
    /// 이 노드의 `orbivisord.toml`
    Config { text: String },
    /// 이 노드의 로컬 기록 하나. JSON이 아닌 파일은 `body`가 `null`이다.
    File {
        file: LocalFile,
        /// VM id나 파일 이름(보여 주기)
        owner: String,
        body: Value,
    },
}

/// 앞 판이 다시 읽어야 하는 로컬 기록
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocalFile {
    FtSeat,
    Container,
    LiveRestore,
    Replica,
    Promote,
    Promoted,
    MeteringOpen,
    Hardware,
    Confidential,
    DiskMove,
    Pinning,
    Lockdown,
    MigrationDisks,
    ContainerEnded,
}

impl LocalFile {
    pub const ALL: [LocalFile; 14] = [
        LocalFile::FtSeat,
        LocalFile::Container,
        LocalFile::LiveRestore,
        LocalFile::Replica,
        LocalFile::Promote,
        LocalFile::Promoted,
        LocalFile::MeteringOpen,
        LocalFile::Hardware,
        LocalFile::Confidential,
        LocalFile::DiskMove,
        LocalFile::Pinning,
        LocalFile::Lockdown,
        LocalFile::MigrationDisks,
        LocalFile::ContainerEnded,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LocalFile::FtSeat => "ft-seat",
            LocalFile::Container => "container",
            LocalFile::LiveRestore => "live-restore",
            LocalFile::Replica => "replica",
            LocalFile::Promote => "promote",
            LocalFile::Promoted => "promoted",
            LocalFile::MeteringOpen => "metering-open",
            LocalFile::Hardware => "hardware",
            LocalFile::Confidential => "confidential",
            LocalFile::DiskMove => "disk-move",
            LocalFile::Pinning => "pinning",
            LocalFile::Lockdown => "lockdown",
            LocalFile::MigrationDisks => "migration-disks",
            LocalFile::ContainerEnded => "container-ended",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StateProblemLevel {
    /// 앞 판이 읽지 못한다. 내려갈 수 없다.
    Unreadable,
    /// 앞 판이 읽지만 다시 쓸 때 칸을 잃는다.
    Lossy,
}

/// 기록 하나의 문제
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StateProblem {
    pub level: StateProblemLevel,
    /// 리소스 종류, 또는 `raft-log`·`history`·`config`·`data-format`·로컬 기록의 이름
    pub what: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub id: Option<Uuid>,
    /// 잃는 칸의 길(`spec.nics[].zone`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub paths: Vec<String>,
    /// 읽지 못한 까닭(영어, 값 없음)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub reason: String,
}

/// `check-state`의 답
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StateReport {
    pub format: u32,
    /// 답한 판
    pub version: String,
    pub data_format: u32,
    pub schema_version: u32,
    /// 답한 판이 아는 기능
    pub features: Vec<String>,
    /// 읽어 본 기록 수
    pub checked: u64,
    pub problems: Vec<StateProblem>,
    /// 한도를 넘어 적지 않은 문제 수
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub more: u64,
}

impl StateReport {
    /// 지금 판(`baseline`)도 똑같이 읽지 못하거나 잃는 것을 뺀다: 앞 판으로 내려가서 나빠지는 것만 남는다.
    pub fn without(mut self, baseline: &StateReport) -> StateReport {
        let key = |p: &StateProblem| (p.what.clone(), p.name.clone(), p.id);
        let mut unreadable = BTreeSet::new();
        let mut lost: BTreeMap<_, BTreeSet<&str>> = BTreeMap::new();
        for p in &baseline.problems {
            match p.level {
                StateProblemLevel::Unreadable => {
                    unreadable.insert(key(p));
                }
                StateProblemLevel::Lossy => lost
                    .entry(key(p))
                    .or_default()
                    .extend(p.paths.iter().map(String::as_str)),
            }
        }
        self.problems.retain_mut(|p| {
            if unreadable.contains(&key(p)) {
                return false;
            }
            if p.level == StateProblemLevel::Lossy
                && let Some(known) = lost.get(&key(p))
            {
                p.paths.retain(|path| !known.contains(path.as_str()));
                return !p.paths.is_empty();
            }
            true
        });
        self
    }

    /// 문제를 `max`개까지만(읽지 못하는 것부터, 나머지는 수만 센다), 문제마다 칸을 [`MAX_PATHS`]개까지만 둔다. 저장하거나 보이기 직전에만
    /// 부른다: 자른 답끼리 견주면 앞 판만 잃는 것이 가려진다.
    pub fn cap(&mut self, max: usize) {
        for p in &mut self.problems {
            p.paths.truncate(MAX_PATHS);
        }
        self.problems.sort_by_key(|p| p.level);
        let over = self.problems.len().saturating_sub(max);
        self.problems.truncate(max);
        self.more += over as u64;
    }
}

/// `body`를 `T`로 풀었다가 다시 적는다. 이 판이 모르는 칸은 사라지거나 오류가 된다.
pub fn rewrite<T: serde::de::DeserializeOwned + Serialize>(
    body: &Value,
) -> serde_json::Result<Value> {
    serde_json::to_value(serde_json::from_value::<T>(body.clone())?)
}

/// `input`에 있는데 다시 적은 `output`에 없거나 값이 다른 칸의 길(차례대로, 같은 길은 하나). 빈 값(`null`·빈 글자·빈 목록)은
/// 적지 않아도 같은 뜻이라 세지 않는다. `false`는 센다: 기본이 켜짐인 칸을 꺼 둔 것일 수 있다.
pub fn lost_paths(input: &Value, output: &Value) -> Vec<String> {
    let mut out = BTreeSet::new();
    walk(input, Some(output), &mut String::new(), &mut out);
    out.into_iter().collect()
}

fn empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.values().all(empty),
        _ => false,
    }
}

fn walk(input: &Value, output: Option<&Value>, path: &mut String, out: &mut BTreeSet<String>) {
    let at = path.len();
    match (input, output) {
        (Value::Object(a), Some(Value::Object(b))) => {
            for (k, v) in a {
                if at > 0 {
                    path.push('.');
                }
                path.push_str(k);
                walk(v, b.get(k), path, out);
                path.truncate(at);
            }
        }
        (Value::Array(a), Some(Value::Array(b))) if a.len() == b.len() => {
            path.push_str("[]");
            for (x, y) in a.iter().zip(b) {
                walk(x, Some(y), path, out);
            }
            path.truncate(at);
        }
        (Value::Number(a), Some(Value::Number(b))) if a == b || a.as_f64() == b.as_f64() => {}
        (a, Some(b)) if a == b => {}
        (a, None | Some(Value::Null)) if empty(a) => {}
        _ => {
            out.insert(path.clone());
        }
    }
}

/// serde 오류 글에서 값을 뺀 까닭. 오류 글은 틀린 값을 그대로 싣기도 하므로 이름을 말하는 갈래의 이름만 옮긴다.
pub fn safe_reason(error: &str) -> String {
    for lead in [
        "unknown field `",
        "unknown variant `",
        "missing field `",
        "duplicate field `",
    ] {
        if let Some(at) = error.find(lead)
            && let Some((name, _)) = error[at + lead.len()..].split_once('`')
            && (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return format!("{lead}{name}`");
        }
    }
    "does not match the expected shape".into()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn lost_paths_names_the_missing_fields_only() {
        let input = json!({
            "a": 1,
            "nics": [{"mac": "x", "zone": "z"}, {"zone": "q"}],
            "off": false, "none": null, "e": [], "m": {}, "s": "",
        });
        let output = json!({"a": 1, "nics": [{"mac": "x"}, {}]});
        assert_eq!(lost_paths(&input, &output), ["nics[].zone", "off"]);
    }

    #[test]
    fn a_changed_value_is_lost_but_the_same_number_is_not() {
        assert_eq!(lost_paths(&json!({"a": 5}), &json!({"a": 4})), ["a"]);
        assert_eq!(lost_paths(&json!({"l": [1, 2]}), &json!({"l": [1]})), ["l"]);
        assert!(lost_paths(&json!({"a": 5}), &json!({"a": 5.0})).is_empty());
    }

    #[test]
    fn reasons_never_carry_values() {
        #[derive(Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct S {
            n: u32,
            #[serde(default)]
            e: Option<E>,
        }
        #[derive(Deserialize, Debug)]
        #[serde(rename_all = "snake_case")]
        enum E {
            One,
        }
        let r = |v: Value| safe_reason(&serde_json::from_value::<S>(v).unwrap_err().to_string());
        assert_eq!(
            r(json!({"n": "hunter2"})),
            "does not match the expected shape"
        );
        assert_eq!(r(json!({"n": 1, "extra": 2})), "unknown field `extra`");
        assert_eq!(r(json!({})), "missing field `n`");
        assert_eq!(r(json!({"n": 1, "e": "two"})), "unknown variant `two`");
        // 이름 꼴이 아니면 싣지 않는다.
        assert_eq!(
            r(json!({"n": 1, "e": "p@ss word"})),
            "does not match the expected shape"
        );
    }

    fn problem(level: StateProblemLevel, name: &str, paths: &[&str]) -> StateProblem {
        StateProblem {
            level,
            what: "vm".into(),
            name: name.into(),
            id: None,
            paths: paths.iter().map(|p| p.to_string()).collect(),
            reason: String::new(),
        }
    }

    #[test]
    fn the_baseline_removes_what_the_running_version_loses_too() {
        use StateProblemLevel::*;
        let report = |problems| StateReport {
            problems,
            ..Default::default()
        };
        let old = report(vec![
            problem(Lossy, "a", &["x"]),
            problem(Lossy, "b", &["x", "y"]),
            problem(Unreadable, "c", &[]),
            problem(Unreadable, "d", &[]),
        ]);
        let now = report(vec![
            problem(Lossy, "a", &["x"]),
            problem(Lossy, "b", &["x"]),
            problem(Unreadable, "c", &[]),
            // 지금 판은 칸만 잃고 앞 판은 읽지 못한다: 남는다.
            problem(Lossy, "d", &["z"]),
        ]);
        assert_eq!(
            old.without(&now).problems,
            [problem(Lossy, "b", &["y"]), problem(Unreadable, "d", &[])]
        );
    }

    #[test]
    fn the_worst_problems_are_kept_when_there_are_too_many() {
        let mut r = StateReport::default();
        for i in 0..MAX_PROBLEMS {
            r.problems
                .push(problem(StateProblemLevel::Lossy, &i.to_string(), &["x"]));
        }
        r.problems
            .push(problem(StateProblemLevel::Unreadable, "z", &[]));
        r.cap(MAX_PROBLEMS);
        assert_eq!((r.problems.len(), r.more), (MAX_PROBLEMS, 1));
        assert_eq!(r.problems[0].name, "z");
    }

    #[test]
    fn local_file_names_match_their_json() {
        for f in LocalFile::ALL {
            assert_eq!(serde_json::to_value(f).unwrap(), f.as_str());
        }
    }
}
