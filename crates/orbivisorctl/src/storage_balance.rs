//! 스토리지 균형(계획 192): `storage-balance status`(설정·묶음의 풀·추천), `set`(모드·문턱·날 수), `group`(서로 대신하는 풀의
//! 묶음). 추천은 `volume move`로 적용한다.

use std::io::Write;

use anyhow::bail;
use clap::{Args, Subcommand, ValueEnum};
use reqwest::Method;
use serde_json::{Value, json};

use crate::cli::unix_time;
use crate::client::{ApiError, Client};
use crate::output::{bytes, cell, json as print_json, table};

/// `storage-balance`
#[derive(Subcommand)]
pub(crate) enum StorageBalanceCmd {
    /// 설정, 그룹별 풀의 사용률과 가득 차기까지의 일수, 이동을 추천하는 디스크
    Status,
    /// 설정을 변경한다(admin). 지정한 값만 변경한다.
    Set(StorageBalanceSet),
    /// 서로 대체할 수 있는 풀의 그룹. 디스크는 같은 그룹의 풀로만 이동한다.
    Group {
        #[command(subcommand)]
        cmd: GroupCmd,
    },
}

#[derive(Debug, Default, Args)]
pub(crate) struct StorageBalanceSet {
    /// off(사용하지 않음), recommend(추천만, 기본), auto(자동 이동)
    #[arg(long, value_enum)]
    mode: Option<Mode>,
    /// 풀 사용률이 이 값(백분율 50~95, 기본 80) 이상이면 이동할 디스크를 찾는다.
    #[arg(long, value_name = "PERCENT")]
    threshold: Option<u8>,
    /// 풀이 이 일수(0~90, 기본 14) 안에 가득 찰 것으로 예상되면 이동할 디스크를 찾는다. 0이면 사용률만 확인한다.
    #[arg(long, value_name = "DAYS")]
    days: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    Off,
    Recommend,
    Auto,
}

#[derive(Subcommand)]
pub(crate) enum GroupCmd {
    /// 그룹을 추가하거나 같은 이름의 그룹을 바꾼다(admin).
    Set {
        name: String,
        /// 풀 이름(두 개 이상)
        #[arg(required = true, num_args = 2..)]
        pools: Vec<String>,
    },
    /// 그룹을 삭제한다(admin).
    Delete { name: String },
}

fn set_body(args: &StorageBalanceSet) -> anyhow::Result<Value> {
    let mut b = serde_json::Map::new();
    if let Some(mode) = args.mode {
        let name = match mode {
            Mode::Off => "off",
            Mode::Recommend => "recommend",
            Mode::Auto => "auto",
        };
        b.insert("mode".into(), json!(name));
    }
    if let Some(n) = args.threshold {
        b.insert("threshold".into(), json!(n));
    }
    if let Some(n) = args.days {
        b.insert("days".into(), json!(n));
    }
    if b.is_empty() {
        bail!("give --mode, --threshold or --days");
    }
    Ok(json!({ "storage_balance": b }))
}

/// 지금 묶음에 `change`를 적용한 본문
fn groups_body(settings: &Value, change: &GroupCmd) -> anyhow::Result<Value> {
    let current = settings["spec"]["storage_balance"]["groups"].as_array();
    let mut groups = current.cloned().unwrap_or_default();
    let at = |groups: &[Value], name: &str| groups.iter().position(|g| g["name"] == name);
    match change {
        GroupCmd::Set { name, pools } => {
            let group = json!({ "name": name, "pools": pools });
            match at(&groups, name) {
                Some(i) => groups[i] = group,
                None => groups.push(group),
            }
        }
        GroupCmd::Delete { name } => match at(&groups, name) {
            Some(i) => {
                groups.remove(i);
            }
            None => bail!("storage balance group {name:?} not found"),
        },
    }
    Ok(json!({ "storage_balance": { "groups": groups } }))
}

/// 읽은 설정에 `change`를 적용해 `If-Match`로 쓰고, 그 사이 바뀌었으면 세 번까지 다시 읽어 한다(묶음 목록을 통째로 쓰므로 남의
/// 변경을 덮지 않게).
async fn change_groups(client: &Client, change: &GroupCmd) -> anyhow::Result<()> {
    let mut tries = 0;
    loop {
        let settings = client.get("/settings").await?;
        let r = client
            .request(Method::PATCH, "/settings")
            .header(reqwest::header::IF_MATCH, cell(&settings["revision"]))
            .json(&groups_body(&settings, change)?);
        match client.send(r).await {
            Err(e)
                if tries < 3
                    && e.downcast_ref::<ApiError>()
                        .is_some_and(|a| a.code == "revision_mismatch") =>
            {
                tries += 1;
            }
            other => return other.map(drop),
        }
    }
}

fn percent(used: &Value, total: &Value) -> String {
    match (used.as_u64(), total.as_u64()) {
        (Some(u), Some(t)) if t > 0 => format!("{:.1}%", u as f64 * 100.0 / t as f64),
        _ => "-".into(),
    }
}

fn permille(v: &Value) -> String {
    format!("{:.1}%", v.as_u64().unwrap_or(0) as f64 / 10.0)
}

fn status_lines(status: &Value) -> Vec<String> {
    let s = &status["settings"];
    let days = s["days"].as_u64().unwrap_or(14);
    let time = |v: &Value| v.as_i64().map_or_else(|| "-".to_string(), unix_time);
    let mut lines = vec![
        format!(
            "mode: {}  threshold: {}%  days: {days}",
            s["mode"].as_str().unwrap_or("recommend"),
            s["threshold"].as_u64().unwrap_or(80),
        ),
        format!(
            "last run: {}  next run: {}",
            time(&status["last_run"]),
            time(&status["next_run"])
        ),
    ];
    if status["paused"].is_object() {
        let node = status["paused"]["node"].as_str();
        lines.push(format!(
            "auto paused: {}{}",
            cell(&status["paused"]["code"]),
            node.map(|n| format!(" ({n})")).unwrap_or_default()
        ));
    }
    if days > 0 && status["last_run"].is_u64() && status["forecast"] == false {
        lines.push("the capacity forecast could not be read; only the usage was checked".into());
    }
    if let Some(n) = status["hidden_moves"].as_u64() {
        lines.push(format!(
            "{n} moves of volumes you cannot see are not listed"
        ));
    }
    lines
}

const PLACE_HEADERS: &[&str] = &[
    "GROUP", "POOL", "NODE", "USED", "TOTAL", "USED%", "AFTER%", "FULL_IN", "REASON", "SHORT",
    "BLOCKED",
];

fn place_row(group: &Value, p: &Value) -> Vec<String> {
    let total = &p["total_bytes"];
    let blocked: Vec<String> = p["blocked"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| format!("{} {}", cell(&b["reason"]), cell(&b["count"])))
        .collect();
    let mut short = p["short_bytes"]
        .as_u64()
        .map_or("-".into(), |_| bytes(&p["short_bytes"]));
    if p["no_room"] == true {
        short.push_str(" (no room in the group)");
    }
    vec![
        cell(&group["name"]),
        cell(&p["pool_name"]),
        cell(&p["node"]),
        bytes(&p["used_bytes"]),
        bytes(total),
        percent(&p["used_bytes"], total),
        percent(&p["after_bytes"], total),
        p["full_in_days"]
            .as_u64()
            .map_or_else(|| "-".into(), |d| format!("{d}d")),
        cell(&p["reason"]),
        short,
        if blocked.is_empty() {
            "-".into()
        } else {
            blocked.join(", ")
        },
    ]
}

const MOVE_HEADERS: &[&str] = &[
    "VOLUME", "VM", "FROM", "TO", "NODE", "SIZE", "FROM%", "TO%", "TASK",
];

fn move_rows(m: &Value) -> Vec<Vec<String>> {
    let change = |a: &str, b: &str| format!("{} -> {}", permille(&m[a]), permille(&m[b]));
    let mut vm = cell(&m["vm_name"]);
    if m["splits_vm"] == true {
        vm.push_str(" (splits its disks)");
    }
    let note = match m["declared"] == true {
        true => " (declared)",
        false => "",
    };
    let disks = m["disks"].as_array().into_iter().flatten();
    disks
        .map(|d| {
            vec![
                format!("{}{note}", cell(&d["name"])),
                vm.clone(),
                cell(&m["from_pool"]),
                cell(&m["to_pool"]),
                cell(&m["node"]),
                bytes(&d["bytes"]),
                change("from_before", "from_after"),
                change("to_before", "to_after"),
                cell(&d["task"]),
            ]
        })
        .collect()
}

pub(crate) async fn storage_balance(
    client: &Client,
    cmd: StorageBalanceCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        StorageBalanceCmd::Status => {
            let status = client.get("/storage-balance").await?;
            if json_out {
                return Ok(print_json(out, &status)?);
            }
            for line in status_lines(&status) {
                writeln!(out, "{line}")?;
            }
            writeln!(out)?;
            let groups = status["groups"].as_array().into_iter().flatten();
            let rows: Vec<_> = groups
                .flat_map(|g| {
                    let places = g["places"].as_array().into_iter().flatten();
                    places.map(move |p| place_row(g, p))
                })
                .collect();
            table(out, PLACE_HEADERS, &rows)?;
            let moves = status["moves"].as_array().into_iter().flatten();
            let rows: Vec<_> = moves.flat_map(move_rows).collect();
            if !rows.is_empty() {
                writeln!(out)?;
                table(out, MOVE_HEADERS, &rows)?;
            }
        }
        StorageBalanceCmd::Set(args) => {
            client.patch("/settings", &set_body(&args)?).await?;
            writeln!(out, "storage balance settings updated")?;
        }
        StorageBalanceCmd::Group { cmd } => {
            change_groups(client, &cmd).await?;
            writeln!(out, "storage balance groups updated")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::fake_api::{Reply, fake_api_with};

    #[test]
    fn set_sends_only_given_values() {
        let args = StorageBalanceSet {
            mode: Some(Mode::Auto),
            days: Some(0),
            ..Default::default()
        };
        assert_eq!(
            set_body(&args).unwrap(),
            json!({ "storage_balance": { "mode": "auto", "days": 0 } })
        );
        assert!(set_body(&StorageBalanceSet::default()).is_err());
    }

    #[test]
    fn groups_are_added_replaced_and_deleted() {
        let set = |name: &str, pools: &[&str]| GroupCmd::Set {
            name: name.into(),
            pools: pools.iter().map(|p| p.to_string()).collect(),
        };
        let group = |name: &str, pools: &[&str]| json!({ "name": name, "pools": pools });
        let settings =
            |groups: Value| json!({ "spec": { "storage_balance": { "groups": groups } } });
        let body = |groups: Value| json!({ "storage_balance": { "groups": groups } });
        let ssd = group("ssd", &["a", "b"]);
        assert_eq!(
            groups_body(&json!({ "spec": {} }), &set("ssd", &["a", "b"])).unwrap(),
            body(json!([ssd]))
        );
        assert_eq!(
            groups_body(&settings(json!([ssd])), &set("ssd", &["a", "c"])).unwrap(),
            body(json!([group("ssd", &["a", "c"])]))
        );
        let delete = |name: &str| GroupCmd::Delete { name: name.into() };
        assert_eq!(
            groups_body(&settings(json!([ssd])), &delete("ssd")).unwrap(),
            body(json!([]))
        );
        assert!(groups_body(&settings(json!([ssd])), &delete("hdd")).is_err());
    }

    /// 묶음은 읽은 revision에 쓰고, 그 사이 바뀌었으면 다시 읽은 묶음에 더한다(남의 묶음을 지우지 않는다).
    #[tokio::test]
    async fn a_group_change_does_not_overwrite_another() {
        let other = json!({ "name": "hdd", "pools": ["c", "d"] });
        let (theirs, reads) = (other.clone(), AtomicU64::new(0));
        let (client, seen) = fake_api_with(move |seen| {
            if seen.method() == "GET" {
                let n = reads.fetch_add(1, Ordering::SeqCst);
                let groups = if n == 0 { json!([]) } else { json!([theirs]) };
                let spec = json!({ "storage_balance": { "groups": groups } });
                Reply::Json(200, json!({ "revision": 4 + n, "spec": spec }))
            } else if seen.if_match.as_deref() == Some("4") {
                let body = json!({ "code": "revision_mismatch", "message": "changed" });
                Reply::Json(409, body)
            } else {
                Reply::Json(200, json!({}))
            }
        })
        .await;
        let set = GroupCmd::Set {
            name: "ssd".into(),
            pools: vec!["a".into(), "b".into()],
        };
        change_groups(&client, &set).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[3].if_match.as_deref(), Some("5"));
        assert_eq!(
            seen[3].body["storage_balance"]["groups"],
            json!([other, { "name": "ssd", "pools": ["a", "b"] }])
        );
    }

    #[test]
    fn status_rows_show_usage_shortage_and_moves() {
        let gib = 1u64 << 30;
        let p = json!({ "pool_name": "a", "node": "n1", "ready": true, "total_bytes": 100 * gib,
            "used_bytes": 90 * gib, "after_bytes": 80 * gib, "full_in_days": 5, "reason": "high",
            "short_bytes": 5 * gib, "no_room": true,
            "blocked": [{ "reason": "snapshots", "count": 2, "bytes": gib }] });
        assert_eq!(
            place_row(&json!({ "name": "ssd" }), &p),
            [
                "ssd",
                "a",
                "n1",
                "90.0GiB",
                "100.0GiB",
                "90.0%",
                "80.0%",
                "5d",
                "high",
                "5.0GiB (no room in the group)",
                "snapshots 2"
            ]
        );
        let m = json!({ "disks": [{ "name": "os", "bytes": gib }, { "name": "data", "bytes": gib, "task": "t1" }],
            "vm_name": "web", "from_pool": "a", "to_pool": "b", "node": "n1", "live": true,
            "from_before": 900, "from_after": 800, "to_before": 100, "to_after": 200,
            "declared": true });
        let rows = move_rows(&m);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[1],
            [
                "data (declared)",
                "web",
                "a",
                "b",
                "n1",
                "1.0GiB",
                "90.0% -> 80.0%",
                "10.0% -> 20.0%",
                "t1"
            ]
        );
        let lines = status_lines(&json!({ "settings": {}, "last_run": 1, "forecast": false }));
        assert_eq!(lines[0], "mode: recommend  threshold: 80%  days: 14");
        assert!(lines[2].contains("forecast"));
        let paused = |v: Value| status_lines(&json!({ "settings": {}, "paused": v }))[2].clone();
        assert_eq!(
            paused(json!({ "code": "maintenance", "node": "n1" })),
            "auto paused: maintenance (n1)"
        );
        assert_eq!(
            paused(json!({ "code": "upgrading" })),
            "auto paused: upgrading"
        );
    }
}
