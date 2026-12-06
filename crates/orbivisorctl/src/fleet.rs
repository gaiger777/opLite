//! `orbivisorctl fleet`(계획 90-2 — 설계 §11): 허브가 모은 클러스터들의 표(`fleet status` — 이름·버전·신선함·노드·VM·경보·CPU·
//! 메모리), 노드 건강 칸의 표(`fleet nodes [--cluster]`), 모든 클러스터 찾기(`fleet search <q>`). `-o json`은 답을 그대로 낸다.
//! `remote list`의 신선함 열도 여기서 읽는다.

use std::collections::HashMap;
use std::io::Write;

use clap::Subcommand;
use serde_json::Value;

use crate::cli::ago;
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum FleetCmd {
    /// 클러스터들(허브 자신 먼저): 이름·원격·버전·신선함(받은 지)·노드 online/total·VM running/total·경보·CPU·메모리
    Status,
    /// 노드 건강 칸: 클러스터·노드·역할·상태·CPU·메모리·VM·경보
    Nodes {
        /// 이 클러스터만(원격 이름, 허브 자신은 그 클러스터 이름)
        #[arg(long)]
        cluster: Option<String>,
    },
    /// 모든 클러스터의 VM·노드·네트워크·풀 찾기. 낱말은 이름 부분, `ip:`·`mac:`·`id:`는 앞부분, `label:열쇠[=값]` — 여럿은 AND.
    Search {
        /// 질의(여러 낱말이면 따옴표로 묶거나 여러 개로)
        #[arg(required = true, num_args = 1..)]
        q: Vec<String>,
        /// `vm`·`node`·`network`·`pool`
        #[arg(long)]
        kind: Option<String>,
        /// 이 클러스터만
        #[arg(long)]
        cluster: Option<String>,
        /// 이 상태의 줄만(`running` …)
        #[arg(long)]
        state: Option<String>,
        /// 줄 수(기본 200, 최대 1,000)
        #[arg(long)]
        limit: Option<usize>,
    },
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// 신선함과 받은 지(`fresh (5s)`)
fn state_cell(c: &Value, now: i64) -> String {
    let state = cell(&c["state"]);
    match c["fetched_at"].as_i64() {
        Some(at) => format!(
            "{state} ({})",
            ago((now.saturating_sub(at) / 1000).max(0) as u64)
        ),
        None => state,
    }
}

/// `a/b`(둘 다 있을 때만)
fn pair(a: &Value, b: &Value) -> String {
    match (a.as_u64(), b.as_u64()) {
        (Some(a), Some(b)) => format!("{a}/{b}"),
        _ => "-".into(),
    }
}

/// MiB 둘을 `a/b GiB`
fn gib_pair(a: &Value, b: &Value) -> String {
    match (a.as_u64(), b.as_u64()) {
        (Some(a), Some(b)) => format!("{}/{} GiB", a / 1024, b / 1024),
        _ => "-".into(),
    }
}

const STATUS_HEADERS: &[&str] = &[
    "CLUSTER", "REMOTE", "VERSION", "STATE", "NODES", "VMS", "ALERTS", "VCPUS", "MEMORY",
];

/// `fleet status`의 한 행
pub(crate) fn status_row(c: &Value, now: i64) -> Vec<String> {
    let s = &c["summary"];
    let nodes = s["nodes"].as_array();
    let (online, total) = nodes.map_or((None, None), |n| {
        let hosts: Vec<&Value> = n.iter().filter(|t| t["role"] != "witness").collect();
        (
            Some(hosts.iter().filter(|t| t["online"] == true).count()),
            Some(hosts.len()),
        )
    });
    vec![
        cell(&c["name"]),
        c["remote"].as_str().unwrap_or("(this)").to_string(),
        s["cluster"]["min_version"]
            .as_str()
            .or(s["cluster"]["version"].as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or("-")
            .to_string(),
        state_cell(c, now),
        match (online, total) {
            (Some(o), Some(t)) => format!("{o}/{t}"),
            _ => "-".into(),
        },
        pair(&s["vms"]["running"], &s["vms"]["total"]),
        pair(&s["alerts"]["critical"], &s["alerts"]["warning"]),
        pair(&s["capacity"]["vcpus_alloc"], &s["capacity"]["vcpus_total"]),
        gib_pair(
            &s["capacity"]["mem_alloc_mib"],
            &s["capacity"]["mem_total_mib"],
        ),
    ]
}

const NODE_HEADERS: &[&str] = &[
    "CLUSTER", "NODE", "ROLE", "STATE", "CPU", "MEMORY", "VMS", "ALERTS",
];

/// `fleet nodes`의 행들(클러스터 하나)
pub(crate) fn node_rows(c: &Value) -> Vec<Vec<String>> {
    let cluster = c["remote"]
        .as_str()
        .unwrap_or(c["name"].as_str().unwrap_or("-"));
    c["summary"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            let state = if t["maintenance"] == true {
                "maintenance"
            } else if t["online"] == true {
                "online"
            } else {
                "offline"
            };
            vec![
                cluster.to_string(),
                cell(&t["name"]),
                cell(&t["role"]),
                state.to_string(),
                t["cpu_pct"]
                    .as_u64()
                    .map_or("-".into(), |p| format!("{p}%")),
                match t["mem_used_mib"].as_u64() {
                    Some(used) => gib_pair(&Value::from(used), &t["mem_total_mib"]),
                    None => format!("-/{} GiB", t["mem_total_mib"].as_u64().unwrap_or(0) / 1024),
                },
                cell(&t["vms_running"]),
                pair(&t["alerts"]["critical"], &t["alerts"]["warning"]),
            ]
        })
        .collect()
}

const SEARCH_HEADERS: &[&str] = &["CLUSTER", "KIND", "NAME", "STATE", "NODE", "IPS", "NOTE"];

/// `fleet search`의 한 행
pub(crate) fn hit_row(h: &Value) -> Vec<String> {
    let r = &h["row"];
    let ips: Vec<&str> = r["ips"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let note = match &h["moving_between"] {
        Value::Object(m) => format!(
            "moving {} -> {}",
            m.get("from").and_then(Value::as_str).unwrap_or("?"),
            m.get("to").and_then(Value::as_str).unwrap_or("?")
        ),
        _ => String::new(),
    };
    vec![
        h["cluster"]["remote"]
            .as_str()
            .or(h["cluster"]["name"].as_str())
            .unwrap_or("-")
            .to_string(),
        cell(&r["k"]),
        cell(&r["name"]),
        cell(&r["state"]),
        cell(&r["node"]),
        if ips.is_empty() {
            "-".into()
        } else {
            ips.join(",")
        },
        note,
    ]
}

/// 찾기 답 밑의 줄: 온전하지 않은 클러스터와 잘림
pub(crate) fn search_notes(r: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let incomplete: Vec<String> = r["incomplete"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| format!("{} ({})", cell(&i["cluster"]), cell(&i["reason"])))
        .collect();
    if !incomplete.is_empty() {
        out.push(format!("incomplete: {}", incomplete.join(", ")));
    }
    if r["truncated"] == true {
        out.push("more rows match; narrow the query or raise --limit".into());
    }
    out
}

pub(crate) async fn fleet(
    client: &Client,
    cmd: FleetCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        FleetCmd::Status => {
            let o = client.get("/fleet").await?;
            if json_out {
                return Ok(print_json(out, &o)?);
            }
            let now = now_ms();
            let rows: Vec<Vec<String>> = clusters(&o).iter().map(|c| status_row(c, now)).collect();
            table(out, STATUS_HEADERS, &rows)?;
            for c in clusters(&o) {
                if let Some(e) = c["error"].as_str() {
                    writeln!(out, "{}: {e}", cell(&c["remote"]))?;
                }
            }
        }
        FleetCmd::Nodes { cluster } => {
            let o = match &cluster {
                Some(c) => {
                    let page = client
                        .get(&format!("/fleet/clusters/{}?kind=node&limit=1", seg(c)))
                        .await?;
                    serde_json::json!({ "clusters": [page["cluster"]] })
                }
                None => client.get("/fleet").await?,
            };
            if json_out {
                return Ok(print_json(out, &o)?);
            }
            let rows: Vec<Vec<String>> = clusters(&o).iter().flat_map(node_rows).collect();
            table(out, NODE_HEADERS, &rows)?;
        }
        FleetCmd::Search {
            q,
            kind,
            cluster,
            state,
            limit,
        } => {
            let mut query = vec![("q".to_string(), q.join(" "))];
            for (k, v) in [("kind", kind), ("cluster", cluster), ("state", state)] {
                if let Some(v) = v {
                    query.push((k.into(), v));
                }
            }
            if let Some(l) = limit {
                query.push(("limit".into(), l.to_string()));
            }
            let r = client
                .send(
                    client
                        .request(reqwest::Method::GET, "/fleet/search")
                        .query(&query),
                )
                .await?;
            if json_out {
                return Ok(print_json(out, &r)?);
            }
            let rows: Vec<Vec<String>> = r["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(hit_row)
                .collect();
            table(out, SEARCH_HEADERS, &rows)?;
            for note in search_notes(&r) {
                writeln!(out, "{note}")?;
            }
        }
    }
    Ok(())
}

fn clusters(o: &Value) -> Vec<Value> {
    o["clusters"].as_array().cloned().unwrap_or_default()
}

/// `remote list`의 신선함 열: 원격 이름 → `fresh (5s)`. `GET /fleet`을 읽지 못하면(옛 서버·업그레이드 중) 비었다.
pub(crate) async fn freshness_by_remote(client: &Client) -> HashMap<String, String> {
    let Ok(o) = client.get("/fleet").await else {
        return HashMap::new();
    };
    let now = now_ms();
    clusters(&o)
        .iter()
        .filter_map(|c| Some((c["remote"].as_str()?.to_string(), state_cell(c, now))))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn overview() -> Value {
        json!({ "clusters": [
            { "name": "hub", "state": "fresh", "fetched_at": 100_000, "inventory_rows": 3,
              "summary": { "cluster": { "name": "hub", "version": "0.90.0" },
                "nodes": [
                  { "name": "n1", "role": "voter", "online": true, "maintenance": false, "cpu_pct": 12,
                    "mem_used_mib": 2048, "mem_total_mib": 8192, "vms_running": 2, "alerts": { "critical": 0, "warning": 1 } },
                  { "name": "w", "role": "witness", "online": true, "maintenance": false,
                    "mem_total_mib": 1024, "vms_running": 0, "alerts": { "critical": 0, "warning": 0 } }],
                "vms": { "total": 3, "running": 2 }, "alerts": { "critical": 1, "warning": 2, "info": 0 },
                "capacity": { "vcpus_alloc": 4, "vcpus_total": 16, "mem_alloc_mib": 4096, "mem_total_mib": 16384 } } },
            { "name": "dr", "remote": "dr", "state": "unreachable", "inventory_rows": 0, "error": "timed out" }
        ]})
    }

    #[test]
    fn status_and_node_rows() {
        let o = overview();
        let c = clusters(&o);
        assert_eq!(
            status_row(&c[0], 105_000),
            [
                "hub",
                "(this)",
                "0.90.0",
                "fresh (5s)",
                "1/1",
                "2/3",
                "1/2",
                "4/16",
                "4/16 GiB"
            ]
        );
        assert_eq!(
            status_row(&c[1], 105_000),
            ["dr", "dr", "-", "unreachable", "-", "-", "-", "-", "-"]
        );
        let rows = node_rows(&c[0]);
        assert_eq!(
            rows[0],
            ["hub", "n1", "voter", "online", "12%", "2/8 GiB", "2", "0/1"]
        );
        assert_eq!(rows[1][4..6], ["-".to_string(), "-/1 GiB".into()]);
        assert!(node_rows(&c[1]).is_empty());
    }

    #[test]
    fn search_rows_and_notes() {
        let r = json!({
            "items": [
                { "cluster": { "name": "a-site", "remote": "a", "state": "fresh" },
                  "row": { "k": "vm", "name": "web", "state": "migrating", "ips": ["10.0.0.5", "10.0.0.6"] },
                  "moving_between": { "from": "a-site", "to": "b-site" } },
                { "cluster": { "name": "hub", "state": "fresh" },
                  "row": { "k": "node", "name": "n1", "state": "online" } }
            ],
            "incomplete": [{ "cluster": "down", "reason": "unreachable" }],
            "truncated": true
        });
        let rows: Vec<Vec<String>> = r["items"].as_array().unwrap().iter().map(hit_row).collect();
        assert_eq!(
            rows[0],
            [
                "a",
                "vm",
                "web",
                "migrating",
                "-",
                "10.0.0.5,10.0.0.6",
                "moving a-site -> b-site"
            ]
        );
        assert_eq!(rows[1], ["hub", "node", "n1", "online", "-", "-", ""]);
        assert_eq!(
            search_notes(&r),
            [
                "incomplete: down (unreachable)",
                "more rows match; narrow the query or raise --limit"
            ]
        );
        assert!(search_notes(&json!({ "items": [] })).is_empty());
    }

    #[tokio::test]
    async fn commands_call_the_hub_endpoints() {
        use crate::fake_api::{Reply, fake_api_with};
        let (client, seen) = fake_api_with(|_| Reply::Json(200, overview())).await;
        let mut out = Vec::new();
        fleet(&client, FleetCmd::Status, false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("CLUSTER"), "{text}");
        assert!(text.contains("dr: timed out"), "{text}");
        let mut out = Vec::new();
        fleet(
            &client,
            FleetCmd::Search {
                q: vec!["web".into(), "ip:10.".into()],
                kind: Some("vm".into()),
                cluster: None,
                state: None,
                limit: Some(5),
            },
            true,
            &mut out,
        )
        .await
        .unwrap();
        let fresh = freshness_by_remote(&client).await;
        assert!(fresh["dr"].starts_with("unreachable"));
        let paths: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.path().to_string())
            .collect();
        assert_eq!(paths[0], "/api/v1/fleet");
        assert_eq!(
            paths[1],
            "/api/v1/fleet/search?q=web+ip%3A10.&kind=vm&limit=5"
        );
    }
}
