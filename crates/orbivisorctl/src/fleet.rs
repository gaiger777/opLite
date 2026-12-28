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
    /// 클러스터 목록(허브 자신 먼저): 이름·원격·버전·최신성(수신 후 경과 시간)·노드 online/total·VM running/total·경보·CPU·메모리
    Status,
    /// 노드 상태 항목: 클러스터·노드·역할·상태·CPU·메모리·VM·경보
    Nodes {
        /// 이 클러스터만(원격 이름, 허브 자신은 그 클러스터 이름)
        #[arg(long)]
        cluster: Option<String>,
    },
    /// 모든 클러스터의 VM·노드·네트워크·풀 검색. 단어는 이름 일부, `ip:`·`mac:`·`id:`는 앞부분, `label:열쇠[=값]` —
    /// 여러 개는 AND.
    Search {
        /// 질의(여러 단어면 따옴표로 묶거나 여러 개로 지정)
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
    /// 이 클러스터로 들어오거나 나가는 클러스터 간 이동(진행 중 + 30일): VM·방향·상대 클러스터·상태·단계·바이트·Task
    Moves,
}

/// `vm fleet-migrate`(계획 90-7): 실행 중인 VM을 다른 클러스터로 라이브 마이그레이션한다(같은 id·MAC·IP).
#[derive(clap::Args)]
pub(crate) struct FleetMigrateArgs {
    pub vm: String,
    /// 대상 원격(이름이나 id)
    #[arg(long)]
    pub remote: String,
    /// 대상 노드(대상 클러스터의 이름이나 id, 없으면 대상이 선택)
    #[arg(long)]
    pub node: Option<String>,
    /// 대상 폴더 id(대상 클러스터의 것)
    #[arg(long)]
    pub folder: Option<String>,
    /// 대상에서 사용할 이름
    #[arg(long)]
    pub name: Option<String>,
    /// 원본 풀 → 대상 풀(없는 이름은 같은 이름)
    #[arg(long = "pool", value_name = "OLD=NEW", value_parser = crate::vmware::parse_pair)]
    pub pools: Vec<(String, String)>,
    #[arg(long = "network", value_name = "OLD=NEW", value_parser = crate::vmware::parse_pair)]
    pub networks: Vec<(String, String)>,
    #[arg(long = "security-group", value_name = "OLD=NEW", value_parser = crate::vmware::parse_pair)]
    pub security_groups: Vec<(String, String)>,
    /// 채널 대역폭 상한(MiB/s)
    #[arg(long)]
    pub bandwidth: Option<u64>,
    /// `host`·`max` CPU 차단을 무시한다(admin)
    #[arg(long)]
    pub force_cpu: bool,
    /// 검사만 하고 미리 보기를 표시한다
    #[arg(long)]
    pub dry_run: bool,
    /// 완료될 때까지 대기하며 단계·바이트를 표시한다(`in_doubt`면 종료 코드 3)
    #[arg(long)]
    pub wait: bool,
}

/// 옮기기 요청 본문
fn migrate_body(a: &FleetMigrateArgs) -> Value {
    let map = |pairs: &[(String, String)]| -> serde_json::Map<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect()
    };
    let mut body = serde_json::json!({ "remote": a.remote });
    for (key, value) in [
        ("node", a.node.clone().map(Value::String)),
        ("folder", a.folder.clone().map(Value::String)),
        ("name", a.name.clone().map(Value::String)),
        ("bandwidth_mib", a.bandwidth.map(Value::from)),
    ] {
        if let Some(v) = value {
            body[key] = v;
        }
    }
    for (key, pairs) in [
        ("pools", &a.pools),
        ("networks", &a.networks),
        ("security_groups", &a.security_groups),
    ] {
        if !pairs.is_empty() {
            body[key] = Value::Object(map(pairs));
        }
    }
    if a.force_cpu {
        body["force_cpu"] = Value::Bool(true);
    }
    body
}

/// 미리 보기의 줄들(대상 노드·디스크·NIC·경고·막힘)
fn preview_lines(p: &Value) -> Vec<String> {
    let mut out = vec![format!("target node: {}", cell(&p["target_node"]))];
    for d in p["disks"].as_array().into_iter().flatten() {
        out.push(format!(
            "disk {}: {} -> pool {} ({})",
            cell(&d["volume"]),
            cell(&d["mode"]),
            cell(&d["pool"]),
            cell(&d["format"])
        ));
    }
    for n in p["nics"].as_array().into_iter().flatten() {
        out.push(format!(
            "nic {}: network {} (L2 {})",
            cell(&n["index"]),
            cell(&n["network"]),
            cell(&n["l2"])
        ));
    }
    for w in p["warnings"].as_array().into_iter().flatten() {
        out.push(format!("warning: {}", w.as_str().unwrap_or_default()));
    }
    for b in p["blocked"].as_array().into_iter().flatten() {
        out.push(format!("blocked: {}", b.as_str().unwrap_or_default()));
    }
    out
}

/// `in_doubt` 실패의 안내와 끝 코드 3
fn in_doubt_exit(vm: &str, error: &str) -> crate::declarative::Exit {
    crate::declarative::Exit {
        code: 3,
        message: Some(format!(
            "{error}\nthe move is in doubt: run `orbivisorctl vm fleet-resolve {vm}` once the remote cluster is reachable"
        )),
    }
}

pub(crate) async fn fleet_migrate(
    client: &Client,
    a: FleetMigrateArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let body = migrate_body(&a);
    let path = format!("/vms/{}/fleet-migrate", seg(&a.vm));
    if a.dry_run {
        let p = client.post(&format!("{path}?dry_run=true"), &body).await?;
        if json_out {
            return Ok(print_json(out, &p)?);
        }
        for line in preview_lines(&p) {
            writeln!(out, "{line}")?;
        }
        return Ok(());
    }
    let task = client.post(&path, &body).await?;
    let id = cell(&task["id"]);
    if !a.wait {
        if json_out {
            return Ok(print_json(out, &task)?);
        }
        writeln!(out, "moving vm {} to {}: task {id}", a.vm, a.remote)?;
        return Ok(());
    }
    let mut last = String::new();
    let done = client
        .wait_task_watch(&task, std::time::Duration::from_secs(24 * 3600), |t| {
            let p = &t["status"]["progress"];
            let now = match (p["stage"].as_str(), p["total_bytes"].as_u64()) {
                (Some(stage), Some(total)) if total > 0 => format!(
                    "{stage} {}/{} MiB",
                    p["done_bytes"].as_u64().unwrap_or(0) >> 20,
                    total >> 20
                ),
                (Some(stage), _) => stage.to_string(),
                _ => String::new(),
            };
            if !now.is_empty() && now != last {
                writeln!(err, "{now}")?;
                last = now;
            }
            Ok(())
        })
        .await;
    match done {
        Ok(t) => {
            if json_out {
                return Ok(print_json(out, &t)?);
            }
            for w in t["status"]["error"].as_str().into_iter() {
                writeln!(err, "warning: {w}")?;
            }
            writeln!(out, "vm {} moved to {}", a.vm, a.remote)?;
            Ok(())
        }
        Err(e) if e.to_string().contains("fleet_commit_unknown") => {
            Err(in_doubt_exit(&a.vm, &e.to_string()).into())
        }
        Err(e) => Err(e),
    }
}

/// `vm fleet-resolve`(계획 90-7): `in_doubt`인 옮기기를 대상에 다시 물어 푼다. `force_keep_source`는 묻지 않고 원본을 다시
/// 돌린다(admin — 대상이 확정했다면 두 벌이 돈다).
pub(crate) async fn fleet_resolve(
    client: &Client,
    vm: &str,
    force_keep_source: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let body = if force_keep_source {
        serde_json::json!({ "force": "keep-source" })
    } else {
        serde_json::json!({})
    };
    let r = client
        .post(&format!("/vms/{}/fleet-migrate/resolve", seg(vm)), &body)
        .await?;
    let outcome = cell(&r["outcome"]);
    match outcome.as_str() {
        "committed" => writeln!(
            out,
            "vm {vm} was committed by the remote cluster; the source is cleaned up"
        )?,
        "rolled-back" => writeln!(out, "vm {vm} was not committed; it keeps running here")?,
        _ => writeln!(
            out,
            "vm {vm} kept in this cluster without asking the remote (if the remote committed it, it runs twice)"
        )?,
    }
    Ok(())
}

const MOVE_HEADERS: &[&str] = &["VM", "DIRECTION", "PEER", "STATE", "STAGE", "BYTES", "TASK"];

fn move_row(m: &Value) -> Vec<String> {
    let bytes = match (m["done_bytes"].as_u64(), m["total_bytes"].as_u64()) {
        (Some(d), Some(t)) if t > 0 => format!("{}/{} MiB", d >> 20, t >> 20),
        _ => "-".into(),
    };
    vec![
        cell(&m["name"]),
        cell(&m["direction"]),
        cell(&m["peer"]),
        cell(&m["state"]),
        m["stage"].as_str().unwrap_or("-").to_string(),
        bytes,
        cell(&m["task"]),
    ]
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

const SEARCH_HEADERS: &[&str] = &[
    "CLUSTER", "KIND", "NAME", "STATE", "NODE", "IPS", "GPU", "NOTE",
];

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
        cell(&r["gpu"]),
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
        FleetCmd::Moves => {
            let r = client.get("/fleet/moves").await?;
            if json_out {
                return Ok(print_json(out, &r)?);
            }
            let rows: Vec<Vec<String>> = r.as_array().into_iter().flatten().map(move_row).collect();
            table(out, MOVE_HEADERS, &rows)?;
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
                  "row": { "k": "vm", "name": "web", "state": "migrating", "ips": ["10.0.0.5", "10.0.0.6"],
                           "gpu": "2× L40S-4Q" },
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
                "2× L40S-4Q",
                "moving a-site -> b-site"
            ]
        );
        assert_eq!(rows[1], ["hub", "node", "n1", "online", "-", "-", "-", ""]);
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

    /// `vm fleet-migrate`의 본문(맵·대역폭·force), 기다림이 `in_doubt` 실패를 끝 코드 3으로, `fleet moves` 표, `vm fleet-resolve`
    /// 강제 본문(계획 90-7)
    #[tokio::test]
    async fn fleet_migrate_waits_and_maps_in_doubt_to_exit_3() {
        use crate::fake_api::fake_api;
        let a = FleetMigrateArgs {
            vm: "web".into(),
            remote: "b".into(),
            node: None,
            folder: None,
            name: Some("web2".into()),
            pools: vec![("local".into(), "fast".into())],
            networks: vec![("lan".into(), "lan-b".into())],
            security_groups: vec![],
            bandwidth: Some(50),
            force_cpu: false,
            dry_run: false,
            wait: true,
        };
        assert_eq!(
            migrate_body(&a),
            json!({ "remote": "b", "name": "web2", "bandwidth_mib": 50,
                    "pools": { "local": "fast" }, "networks": { "lan": "lan-b" } })
        );
        let (client, seen) = fake_api(|method, path| match (method, path) {
            ("POST", "/api/v1/vms/web/fleet-migrate") => (202, json!({ "id": "t1" })),
            ("GET", "/api/v1/tasks/t1") => (
                200,
                json!({ "id": "t1", "status": { "state": "failed",
                    "error": "fleet_commit_unknown: cannot tell whether remote cluster \"b\" committed" } }),
            ),
            ("GET", "/api/v1/fleet/moves") => (
                200,
                json!([{ "vm": "v", "name": "web", "direction": "out", "peer": "b", "task": "t1",
                         "state": "copying", "stage": "copying-disks", "done_bytes": 1048576,
                         "total_bytes": 4194304, "started_at": 1 }]),
            ),
            ("POST", "/api/v1/vms/web/fleet-migrate/resolve") => {
                (200, json!({ "vm": "v", "outcome": "kept-source" }))
            }
            _ => (404, json!({})),
        })
        .await;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let e = fleet_migrate(&client, a, false, &mut out, &mut err)
            .await
            .unwrap_err();
        let exit = e.downcast::<crate::declarative::Exit>().unwrap();
        assert_eq!(exit.code, 3);
        assert!(exit.message.unwrap().contains("vm fleet-resolve web"));
        let mut out = Vec::new();
        fleet(&client, FleetCmd::Moves, false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("copying-disks") && text.contains("1/4 MiB"),
            "{text}"
        );
        let mut out = Vec::new();
        fleet_resolve(&client, "web", true, &mut out).await.unwrap();
        let bodies: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.body.to_string())
            .collect();
        assert!(
            bodies.iter().any(|b| b.contains("keep-source")),
            "{bodies:?}"
        );
    }
}
