//! 노드 로그 읽기(계획 138-1): 정해 둔 출처([`NodeLogSource`])의 journald를 `journalctl -o json`으로 읽는다. 명령은 인자 배열로
//! [`CommandRunner`] 뒤에서 돈다(셸 없음 — 시험은 `FakeRunner`). 줄마다 비밀 같은 값을 가린 **뒤에** 찾기를 거른다(가린 값을
//! 찾기로 알아내지 못하게).

use std::sync::Arc;
use std::time::Duration;

use orbivisor_types::log_mask::mask_secrets;
use orbivisor_types::logs::{
    LogLevel, LogsError, NodeLogLine, NodeLogQuery, NodeLogSource, NodeLogSourceInfo, NodeLogs,
};
use serde_json::Value;

use crate::ceph::runner::{Cmd, CmdOutput, CommandRunner};
use crate::error::DriverError;

/// journalctl·systemctl의 시간 한도
const TIMEOUT: Duration = Duration::from_secs(15);
/// 찾기가 있을 때 훑는 줄 수(journalctl `-n`)
pub const SCAN_WITH_SEARCH: u32 = 5000;
/// Ceph 데몬 유닛(노드에 있는 것을 systemd에서 찾는다)
const CEPH_PATTERNS: [&str; 5] = [
    "ceph-mon@*",
    "ceph-osd@*",
    "ceph-mgr@*",
    "ceph-mds@*",
    "ceph-radosgw@*",
];
/// journalctl이 줄마다 싣는 칸(`__CURSOR`·`__REALTIME_TIMESTAMP`는 늘 실린다)
const FIELDS: &str = "--output-fields=MESSAGE,PRIORITY,_SYSTEMD_UNIT,SYSLOG_IDENTIFIER,_PID";

/// 이 노드의 journald 읽기
pub struct Journal {
    runner: Arc<dyn CommandRunner>,
}

impl Journal {
    pub fn new(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// 출처마다 이 노드가 그 유닛을 가졌는지(커널은 늘)
    pub async fn sources(&self) -> Result<Vec<NodeLogSourceInfo>, LogsError> {
        let mut patterns: Vec<&str> = NodeLogSource::ALL
            .iter()
            .flat_map(|s| s.units().iter().copied())
            .collect();
        patterns.extend(CEPH_PATTERNS);
        let loaded = self.loaded_units(&patterns).await?;
        Ok(NodeLogSource::ALL
            .iter()
            .map(|&id| NodeLogSourceInfo {
                id,
                available: match id {
                    NodeLogSource::Kernel => true,
                    NodeLogSource::Ceph => loaded.iter().any(|u| is_ceph_unit(u)),
                    _ => id.units().iter().any(|u| loaded.iter().any(|l| l == u)),
                },
            })
            .collect())
    }

    /// 질의대로 읽는다. 줄은 새 것부터다.
    pub async fn read(&self, query: &NodeLogQuery) -> Result<NodeLogs, LogsError> {
        query.validate().map_err(LogsError::Invalid)?;
        let units: Vec<String> = match query.source {
            NodeLogSource::Ceph => {
                let found: Vec<String> = self
                    .loaded_units(&CEPH_PATTERNS)
                    .await?
                    .into_iter()
                    .filter(|u| is_ceph_unit(u))
                    .collect();
                if found.is_empty() {
                    return Ok(NodeLogs::default());
                }
                found
            }
            s => s.units().iter().map(|u| u.to_string()).collect(),
        };
        let out = self
            .run(Cmd::new("journalctl", &journal_args(query, &units)))
            .await?;
        if !out.success() {
            return Err(LogsError::Failed(format!(
                "journalctl failed: {}",
                first_line(&out.stderr)
            )));
        }
        let scanned: Vec<NodeLogLine> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(parse_entry)
            .collect();
        Ok(select(query, scanned))
    }

    /// `patterns`(유닛 이름·글롭) 가운데 systemd에 올라온(`loaded`) 유닛 이름
    async fn loaded_units(&self, patterns: &[&str]) -> Result<Vec<String>, LogsError> {
        let mut args = vec![
            "list-units",
            "--all",
            "--plain",
            "--no-legend",
            "--no-pager",
            "--full",
        ];
        args.extend(patterns);
        let out = self.run(Cmd::new("systemctl", &args)).await?;
        if !out.success() {
            return Err(LogsError::Failed(format!(
                "systemctl failed: {}",
                first_line(&out.stderr)
            )));
        }
        Ok(parse_units(&String::from_utf8_lossy(&out.stdout)))
    }

    async fn run(&self, cmd: Cmd) -> Result<CmdOutput, LogsError> {
        let program = cmd.program.clone();
        match self.runner.run(&cmd.timeout(TIMEOUT)).await {
            Ok(out) => Ok(out),
            // 명령이 없다(journald 없는 노드)
            Err(DriverError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Err(
                LogsError::Unavailable(format!("{program} is not available on this node")),
            ),
            Err(e) => Err(LogsError::Failed(format!("{program}: {e}"))),
        }
    }
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(200)
        .collect()
}

/// systemd 유닛 이름 글자(명령에 넘기기 전에 본다)
fn unit_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'@' | b'.' | b'_' | b':' | b'-'))
}

fn is_ceph_unit(name: &str) -> bool {
    CEPH_PATTERNS
        .iter()
        .any(|p| name.starts_with(p.trim_end_matches('*')))
        && name.ends_with(".service")
}

/// `systemctl list-units --plain --no-legend`의 줄(`[●] UNIT LOAD ACTIVE SUB DESCRIPTION`)에서 `loaded`인 유닛
fn parse_units(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|line| {
            let mut cols = line
                .split_whitespace()
                .skip_while(|c| *c == "●" || *c == "*");
            let unit = cols.next()?;
            (cols.next() == Some("loaded") && unit_name_ok(unit)).then(|| unit.to_string())
        })
        .collect()
}

/// journalctl 인자(셸 없이 그대로 넘긴다)
pub fn journal_args(query: &NodeLogQuery, units: &[String]) -> Vec<String> {
    let searching = query.search.as_deref().is_some_and(|s| !s.is_empty());
    let mut args: Vec<String> = vec!["--no-pager".into(), "-o".into(), "json".into()];
    // 4 KiB가 넘는 칸도 싣는다(자르기는 받은 뒤 8 KiB로). 찾기는 5000줄을 훑으므로 싣지 않는다 — journalctl이 4 KiB가 넘는
    // 칸을 null로 보내 한 번 읽는 크기가 줄 수 × 4 KiB 남짓으로 묶인다(긴 줄은 찾기에서 빠진다).
    if !searching {
        args.push("--all".into());
    }
    args.extend([
        FIELDS.into(),
        "-p".into(),
        query.level.max_priority().to_string(),
    ]);
    match query.source {
        // `-k`는 이번 부팅만이라 지난 부팅의 커널 줄(멈춤 직전)을 보려고 전송 방식으로 고른다.
        NodeLogSource::Kernel => args.push("_TRANSPORT=kernel".into()),
        _ => {
            for unit in units.iter().filter(|u| unit_name_ok(u)) {
                args.push("-u".into());
                args.push(unit.clone());
            }
        }
    }
    match (&query.after_cursor, &query.before_cursor) {
        // 따라 보기: 그 줄 뒤로, 오래된 것부터
        (Some(c), _) => args.push(format!("--after-cursor={c}")),
        // 더 앞 보기: 그 줄 앞으로, 새 것부터
        (None, Some(c)) => {
            args.push("-r".into());
            args.push(format!("--after-cursor={c}"));
        }
        (None, None) => {
            args.push("-r".into());
            if let Some(until) = query.until_ms {
                args.push("-U".into());
                args.push(format!("@{}", until.div_ceil(1000)));
            }
        }
    }
    if query.after_cursor.is_none()
        && let Some(since) = query.since_ms
    {
        args.push("-S".into());
        args.push(format!("@{}", since / 1000));
    }
    args.push("-n".into());
    args.push(scan_count(query).to_string());
    args
}

fn scan_count(query: &NodeLogQuery) -> u32 {
    if query.search.as_deref().is_some_and(|s| !s.is_empty()) {
        SCAN_WITH_SEARCH.max(query.limit)
    } else {
        query.limit
    }
}

/// 칸의 글: 글자, 바이트 배열(UTF-8이 아닌 값), 같은 칸이 여럿이면 첫 값
fn field_text(entry: &Value, name: &str) -> Option<String> {
    match entry.get(name)? {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) if items.iter().all(Value::is_u64) => {
            let bytes: Vec<u8> = items
                .iter()
                .filter_map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect();
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
        Value::Array(items) => items.first().and_then(|v| v.as_str()).map(str::to_string),
        _ => None,
    }
}

/// `-o json` 한 줄을 읽는다(가림·자르기까지). 커서·시각이 없으면 버린다.
pub fn parse_entry(line: &str) -> Option<NodeLogLine> {
    let entry: Value = serde_json::from_str(line).ok()?;
    let cursor = entry.get("__CURSOR")?.as_str()?.to_string();
    let at = entry
        .get("__REALTIME_TIMESTAMP")?
        .as_str()?
        .parse::<u64>()
        .ok()?
        / 1000;
    let priority = field_text(&entry, "PRIORITY")
        .and_then(|p| p.parse::<u8>().ok())
        .unwrap_or(6);
    let unit = field_text(&entry, "_SYSTEMD_UNIT")
        .or_else(|| field_text(&entry, "SYSLOG_IDENTIFIER"))
        .unwrap_or_default();
    let pid = field_text(&entry, "_PID").and_then(|p| p.parse().ok());
    let raw = field_text(&entry, "MESSAGE").unwrap_or_default();
    // 가린 뒤 자른다(자른 자리에 비밀의 앞부분이 남지 않게).
    let mut message = mask_secrets(&raw).into_owned();
    let truncated = message.len() > NodeLogQuery::MAX_MESSAGE;
    if truncated {
        let mut end = NodeLogQuery::MAX_MESSAGE;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
    }
    Some(NodeLogLine {
        at,
        level: LogLevel::from_priority(priority),
        unit,
        pid,
        message,
        truncated,
        cursor,
    })
}

/// 훑은 줄(읽은 방향 차례)에서 찾기에 맞는 것을 `limit`까지 고르고 새 것부터로 돌린다. 커서는 그 방향으로 마지막에 본 줄이다.
fn select(query: &NodeLogQuery, scanned: Vec<NodeLogLine>) -> NodeLogs {
    let needle = query
        .search
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let limit = query.limit as usize;
    let scanned_all = scanned.len() >= scan_count(query) as usize;
    let mut cursor = scanned.last().map(|l| l.cursor.clone());
    let mut more = scanned_all;
    let mut lines = Vec::new();
    for line in scanned {
        if needle
            .as_deref()
            .is_some_and(|n| !line.message.to_lowercase().contains(n))
        {
            continue;
        }
        lines.push(line);
        if lines.len() == limit {
            // 고른 줄이 다 찼다: 다음은 이 줄 다음부터
            cursor = lines.last().map(|l| l.cursor.clone());
            more = true;
            break;
        }
    }
    if query.after_cursor.is_some() {
        lines.reverse();
    }
    NodeLogs {
        lines,
        cursor,
        more,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ceph::runner::FakeRunner;

    fn entry(cursor: &str, at_us: u64, priority: &str, unit: &str, message: &str) -> String {
        serde_json::json!({
            "__CURSOR": cursor,
            "__REALTIME_TIMESTAMP": at_us.to_string(),
            "PRIORITY": priority,
            "_SYSTEMD_UNIT": unit,
            "_PID": "42",
            "MESSAGE": message,
        })
        .to_string()
    }

    fn query(source: NodeLogSource) -> NodeLogQuery {
        NodeLogQuery::new(source)
    }

    #[test]
    fn arguments_follow_source_level_time_and_cursor() {
        let units = vec!["orbivisord.service".to_string()];
        let mut q = query(NodeLogSource::Orbivisord);
        q.level = LogLevel::Warning;
        q.since_ms = Some(1_700_000_000_500);
        q.until_ms = Some(1_700_000_900_001);
        assert_eq!(
            journal_args(&q, &units).join(" "),
            format!(
                "--no-pager -o json --all {FIELDS} -p 4 -u orbivisord.service -r -U @1700000901 -S @1700000000 -n 200"
            )
        );
        // 더 앞 보기: 거꾸로, 그 줄 앞으로(until은 쓰지 않음)
        q.before_cursor = Some("s=1;i=2".into());
        q.limit = 50;
        assert!(
            journal_args(&q, &units)
                .join(" ")
                .ends_with("-u orbivisord.service -r --after-cursor=s=1;i=2 -S @1700000000 -n 50")
        );
        // 따라 보기: 앞으로, 시간 없이
        q.before_cursor = None;
        q.after_cursor = Some("s=1;i=3".into());
        assert!(
            journal_args(&q, &units)
                .join(" ")
                .ends_with("-u orbivisord.service --after-cursor=s=1;i=3 -n 50")
        );
        // 찾기가 있으면 더 많이 훑는다.
        q.search = Some("fail".into());
        let args = journal_args(&q, &units).join(" ");
        assert!(args.ends_with("-n 5000"));
        // 찾기 훑기는 4 KiB가 넘는 칸을 싣지 않는다(한 번 읽는 크기 묶기).
        assert!(!args.contains("--all"));
        // 커널은 전송 방식(지난 부팅도), 유닛 없음
        let k = journal_args(&query(NodeLogSource::Kernel), &[]);
        assert!(k.contains(&"_TRANSPORT=kernel".to_string()), "{k:?}");
        assert!(!k.contains(&"-u".to_string()));
        assert!(k.contains(&"7".to_string()));
        // 이상한 유닛 이름은 넘기지 않는다.
        let odd = journal_args(
            &query(NodeLogSource::Ceph),
            &["--since=x".into(), "ceph-osd@0.service".into()],
        );
        assert!(!odd.iter().any(|a| a == "--since=x"), "{odd:?}");
        assert!(odd.iter().any(|a| a == "ceph-osd@0.service"));
    }

    #[test]
    fn entries_are_read_masked_and_cut() {
        let line = entry(
            "c1",
            1_700_000_000_123_456,
            "3",
            "orbivisord.service",
            "login password=hunter2 failed",
        );
        let got = parse_entry(&line).unwrap();
        assert_eq!(
            got,
            NodeLogLine {
                at: 1_700_000_000_123,
                level: LogLevel::Error,
                unit: "orbivisord.service".into(),
                pid: Some(42),
                message: "login password=•••• failed".into(),
                truncated: false,
                cursor: "c1".into(),
            }
        );
        // 커널 줄(유닛 없음 → syslog 이름), UTF-8이 아닌 MESSAGE(바이트 배열)
        let kernel = serde_json::json!({
            "__CURSOR": "c2",
            "__REALTIME_TIMESTAMP": "1000",
            "PRIORITY": "4",
            "SYSLOG_IDENTIFIER": "kernel",
            "MESSAGE": [104, 105, 255],
        })
        .to_string();
        let got = parse_entry(&kernel).unwrap();
        assert_eq!(
            (got.unit.as_str(), got.level, got.pid, got.message.as_str()),
            ("kernel", LogLevel::Warning, None, "hi\u{fffd}")
        );
        // 8 KiB를 넘으면 글자 경계에서 자른다.
        let long = entry("c3", 1000, "6", "u", &"가".repeat(4000));
        let got = parse_entry(&long).unwrap();
        assert!(got.truncated);
        assert!(got.message.len() <= NodeLogQuery::MAX_MESSAGE);
        assert!(got.message.chars().all(|c| c == '가'));
        // 커서·시각이 없거나 JSON이 아니면 버린다.
        assert!(parse_entry("{\"MESSAGE\":\"x\"}").is_none());
        assert!(parse_entry("not json").is_none());
    }

    #[test]
    fn unit_lists_are_parsed() {
        let out = "ceph-mon@n1.service loaded active running Ceph mon\n\
                   ● ceph-osd@3.service loaded failed failed Ceph osd\n\
                   ceph-mgr@n1.service not-found inactive dead ceph-mgr@n1.service\n\
                   weird;name.service loaded active running x\n";
        assert_eq!(
            parse_units(out),
            vec!["ceph-mon@n1.service", "ceph-osd@3.service"]
        );
    }

    #[tokio::test]
    async fn reading_masks_before_searching_and_pages() {
        let fake = Arc::new(FakeRunner::new());
        // 새 것부터(-r)
        let out = [
            entry("c3", 3_000_000, "6", "orbivisord.service", "token=abc ok"),
            entry(
                "c2",
                2_000_000,
                "3",
                "orbivisord.service",
                "VM start FAILED",
            ),
            entry(
                "c1",
                1_000_000,
                "6",
                "orbivisord.service",
                "vm start failed again",
            ),
        ]
        .join("\n");
        fake.reply("journalctl", CmdOutput::ok(out));
        let journal = Journal::new(fake.clone());
        let mut q = query(NodeLogSource::Orbivisord);
        q.search = Some("start fail".into());
        q.limit = 1;
        let got = journal.read(&q).await.unwrap();
        assert_eq!(got.lines.len(), 1);
        assert_eq!(got.lines[0].cursor, "c2");
        // 고른 줄이 다 찼다: 다음은 c2 앞부터
        assert_eq!((got.cursor.as_deref(), got.more), (Some("c2"), true));
        // 가린 값은 찾기로 맞지 않는다.
        q.search = Some("abc".into());
        q.limit = 10;
        let got = journal.read(&q).await.unwrap();
        assert!(got.lines.is_empty());
        // 훑은 마지막 줄이 커서, 훑은 줄이 상한보다 적어 더 없음
        assert_eq!((got.cursor.as_deref(), got.more), (Some("c1"), false));
        assert!(fake.calls()[0].starts_with("journalctl --no-pager -o json"));

        // 따라 보기: 오래된 것부터 읽어 새 것부터로 돌린다.
        let fwd = Arc::new(FakeRunner::new());
        fwd.reply(
            "journalctl",
            CmdOutput::ok(
                [
                    entry("c4", 4_000_000, "6", "u", "a"),
                    entry("c5", 5_000_000, "6", "u", "b"),
                ]
                .join("\n"),
            ),
        );
        let mut q = query(NodeLogSource::Orbivisord);
        q.after_cursor = Some("c3".into());
        let got = Journal::new(fwd).read(&q).await.unwrap();
        let cursors: Vec<&str> = got.lines.iter().map(|l| l.cursor.as_str()).collect();
        assert_eq!(cursors, ["c5", "c4"]);
        assert_eq!(got.cursor.as_deref(), Some("c5"));
    }

    #[tokio::test]
    async fn ceph_units_are_found_on_the_node() {
        let fake = Arc::new(FakeRunner::new());
        let journal = Journal::new(fake.clone());
        // 유닛이 없으면 journalctl을 부르지 않는다.
        let got = journal.read(&query(NodeLogSource::Ceph)).await.unwrap();
        assert_eq!(got, NodeLogs::default());
        assert_eq!(
            fake.calls(),
            [
                "systemctl list-units --all --plain --no-legend --no-pager --full ceph-mon@* ceph-osd@* ceph-mgr@* ceph-mds@* ceph-radosgw@*"
            ]
        );
        fake.reply(
            "systemctl",
            CmdOutput::ok(
                "ceph-osd@0.service loaded active running osd\n\
                 ceph-radosgw@rgw.node1.service loaded active running rgw\n",
            ),
        );
        journal.read(&query(NodeLogSource::Ceph)).await.unwrap();
        assert!(
            fake.calls()[2]
                .contains("-u ceph-osd@0.service -u ceph-radosgw@rgw.node1.service -r -n 200"),
            "{:?}",
            fake.calls()
        );
    }

    #[tokio::test]
    async fn sources_say_which_units_the_node_has() {
        let fake = Arc::new(FakeRunner::new());
        fake.reply(
            "systemctl list-units",
            CmdOutput::ok(
                "orbivisord.service loaded active running Orbivisor\n\
                 init.scope loaded active running System and Service Manager\n\
                 sanlock.service not-found inactive dead sanlock.service\n",
            ),
        );
        let got = Journal::new(fake.clone()).sources().await.unwrap();
        let available: Vec<(NodeLogSource, bool)> =
            got.iter().map(|s| (s.id, s.available)).collect();
        assert_eq!(
            available,
            [
                (NodeLogSource::Orbivisord, true),
                (NodeLogSource::Kernel, true),
                (NodeLogSource::Network, false),
                (NodeLogSource::Storage, false),
                (NodeLogSource::Ceph, false),
                (NodeLogSource::System, true),
            ]
        );
        assert!(fake.calls()[0].contains("orbivisord.service ovn-controller.service"));
    }

    /// 명령이 없는 노드(journald 없음)는 Unavailable, 잘못된 질의는 명령 없이 Invalid
    #[tokio::test]
    async fn missing_journal_and_bad_queries() {
        struct Missing;
        #[async_trait::async_trait]
        impl CommandRunner for Missing {
            async fn run(&self, _: &Cmd) -> Result<CmdOutput, DriverError> {
                Err(DriverError::Io(std::io::ErrorKind::NotFound.into()))
            }
        }
        let journal = Journal::new(Arc::new(Missing));
        assert!(matches!(
            journal.read(&query(NodeLogSource::Kernel)).await,
            Err(LogsError::Unavailable(_))
        ));
        assert!(matches!(
            journal.sources().await,
            Err(LogsError::Unavailable(_))
        ));
        let fake = Arc::new(FakeRunner::new());
        let mut q = query(NodeLogSource::Kernel);
        q.limit = 0;
        assert!(matches!(
            Journal::new(fake.clone()).read(&q).await,
            Err(LogsError::Invalid(_))
        ));
        assert!(fake.calls().is_empty());
        // journalctl이 실패하면 Failed(stderr 첫 줄)
        fake.reply(
            "journalctl",
            CmdOutput::fail(1, "Failed to open journal\nmore"),
        );
        let err = Journal::new(fake)
            .read(&query(NodeLogSource::Kernel))
            .await
            .unwrap_err();
        assert_eq!(
            err,
            LogsError::Failed("journalctl failed: Failed to open journal".into())
        );
    }
}
