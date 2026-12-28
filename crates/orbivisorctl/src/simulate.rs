//! `orbivisorctl ha readiness`·`orbivisorctl simulate …`(계획 81 설계 §4): 리더의 N+1 판정과 "이것을 하면?" 시뮬레이션
//! (`POST /simulate` — 노드 장애·영역 장애·VM 더하기·노드 더하기·비우기, 겹친 질문은 `-f steps.yaml`). 끝에 N+1 줄.
//!
//! 응답은 `Value`로 읽는다(새 서버가 더한 칸은 지나친다).

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::cli::parse_size;
use crate::client::Client;
use crate::output::{cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum HaCmd {
    /// N+1 판정: HA 가능 노드 각각에 장애가 발생하면 시작할 수 없는 HA VM·용량을 초과하는 노드(리더가 10초마다 미리 계산한 결과)
    Readiness,
}

/// `simulate`: 하위 명령 하나 또는 `-f`(단계 목록 YAML·JSON)
#[derive(Args)]
pub(crate) struct SimulateArgs {
    #[command(subcommand)]
    cmd: Option<SimCmd>,
    /// 단계 목록 파일(YAML·JSON — `steps:` 목록이나 `POST /simulate` 본문 그대로)
    #[arg(short = 'f', long = "file")]
    file: Option<PathBuf>,
    /// 부하를 제외하고(할당 메모리만) 순서를 매긴다 — 같은 상태면 항상 같은 결과
    #[arg(long, global = true)]
    no_load: bool,
}

#[derive(Subcommand)]
enum SimCmd {
    /// 노드(여러 개)에 장애가 발생하면 HA가 이동할 VM과 대상 노드, 시작할 수 없는 VM
    Fail {
        /// 장애가 발생하는 노드 이름
        #[arg(required_unless_present = "zone", conflicts_with = "zone")]
        nodes: Vec<String>,
        /// 레이블(`key=value`)의 노드 모두에 장애가 발생한다(영역 장애)
        #[arg(long, value_name = "KEY=VALUE")]
        zone: Option<String>,
    },
    /// VM을 추가할 때 배치될 노드
    AddVms {
        #[arg(long, default_value_t = 1)]
        count: u32,
        #[arg(long, default_value_t = 1)]
        vcpus: u32,
        /// 메모리(`512M`, `8G`)
        #[arg(long, value_parser = parse_size)]
        memory: u64,
        /// 디스크 `풀:크기`(`ceph:100G`, 여러 번)
        #[arg(long = "disk", value_name = "POOL:SIZE", value_parser = parse_disk)]
        disks: Vec<(String, u64)>,
        /// HA VM으로 추가(그룹 없이)
        #[arg(long)]
        ha: bool,
        /// HA 그룹(HA VM)
        #[arg(long)]
        ha_group: Option<String>,
        /// 레이블 `key=value`(여러 번)
        #[arg(long = "label", value_name = "KEY=VALUE", value_parser = parse_label)]
        labels: Vec<(String, String)>,
    },
    /// 노드 `--like`와 같은 사양의 노드를 추가하는 경우
    AddNode {
        #[arg(long)]
        like: String,
        #[arg(long, default_value_t = 1)]
        count: u32,
        /// 덮어쓸 레이블 `key=value`(여러 번)
        #[arg(long = "label", value_name = "KEY=VALUE", value_parser = parse_label)]
        labels: Vec<(String, String)>,
    },
    /// 노드를 유지보수로 비우는 경우(비우기 미리 보기)
    Drain { node: String },
}

fn parse_disk(s: &str) -> Result<(String, u64), String> {
    let (pool, size) = s
        .split_once(':')
        .filter(|(p, _)| !p.is_empty())
        .ok_or_else(|| format!("disk {s:?} must look like pool:size"))?;
    Ok((pool.to_string(), parse_size(size)?))
}

fn parse_label(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((k, v)) if !k.is_empty() => Ok((k.to_string(), v.to_string())),
        _ => Err(format!("label {s:?} must look like key=value")),
    }
}

fn labels(pairs: &[(String, String)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect(),
    )
}

/// 하위 명령의 단계 하나
fn step(cmd: &SimCmd) -> anyhow::Result<Value> {
    Ok(match cmd {
        SimCmd::Fail { nodes, zone } => match zone {
            Some(tag) => json!({ "fail": { "node_tag": tag } }),
            None => json!({ "fail": { "nodes": nodes } }),
        },
        SimCmd::AddVms {
            count,
            vcpus,
            memory,
            disks,
            ha,
            ha_group,
            labels: l,
        } => {
            let memory_mib = u32::try_from(memory >> 20)
                .ok()
                .filter(|m| *m > 0)
                .context("--memory must be at least 1M")?;
            let mut v = json!({ "count": count, "vcpus": vcpus, "memory_mib": memory_mib });
            if !disks.is_empty() {
                v["disks"] = disks
                    .iter()
                    .map(|(pool, size)| json!({ "pool": pool, "size_bytes": size }))
                    .collect();
            }
            if *ha || ha_group.is_some() {
                v["ha"] = match ha_group {
                    Some(g) => json!({ "group": g }),
                    None => json!({}),
                };
            }
            if !l.is_empty() {
                v["labels"] = labels(l);
            }
            json!({ "add_vms": v })
        }
        SimCmd::AddNode {
            like,
            count,
            labels: l,
        } => {
            let mut v = json!({ "like": like, "count": count });
            if !l.is_empty() {
                v["labels"] = labels(l);
            }
            json!({ "add_nodes": v })
        }
        SimCmd::Drain { node } => json!({ "drain": { "node": node } }),
    })
}

/// 요청 몸: 파일이면 `steps:` 목록·단계 목록·몸 그대로, 아니면 하위 명령 하나
fn request(args: &SimulateArgs) -> anyhow::Result<Value> {
    let mut body = match (&args.file, &args.cmd) {
        (Some(_), Some(_)) => bail!("give either a step or -f, not both"),
        (Some(path), None) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            let v: Value = serde_saphyr::from_str(&text)
                .with_context(|| format!("{} is not YAML or JSON", path.display()))?;
            match v {
                Value::Array(steps) => json!({ "steps": steps }),
                Value::Object(_) if v.get("steps").is_some() => v,
                _ => bail!("{} must hold a list of steps or `steps:`", path.display()),
            }
        }
        (None, Some(cmd)) => json!({ "steps": [step(cmd)?] }),
        (None, None) => bail!("give a step (fail, add-vms, add-node, drain) or -f steps.yaml"),
    };
    if args.no_load {
        body["use_load"] = json!(false);
    }
    Ok(body)
}

pub(crate) async fn ha(
    client: &Client,
    cmd: HaCmd,
    json_out: bool,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    match cmd {
        HaCmd::Readiness => {
            let r = client.get("/ha/readiness").await?;
            if json_out {
                return Ok(print_json(out, &r)?);
            }
            match r.get("readiness").filter(|v| v.is_object()) {
                Some(readiness) => {
                    nodes_table(out, readiness)?;
                    readiness_line(out, readiness)?;
                }
                None => writeln!(out, "N+1: not computed yet")?,
            }
            if r["stale"] == true {
                writeln!(
                    out,
                    "(stale: the leader is recovering or has not planned recently)"
                )?;
            }
            Ok(())
        }
    }
}

pub(crate) async fn simulate(
    client: &Client,
    args: SimulateArgs,
    json_out: bool,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let body = request(&args)?;
    let r = client.post("/simulate", &body).await?;
    if json_out {
        return Ok(print_json(out, &r)?);
    }
    for (i, s) in r["steps"].as_array().into_iter().flatten().enumerate() {
        print_step(out, i + 1, s)?;
    }
    for w in r["warnings"].as_array().into_iter().flatten() {
        writeln!(out, "note: {}", cell(w))?;
    }
    if r["scored"] == false && body["use_load"] != false {
        writeln!(
            out,
            "note: placed without node loads (the leader was not asked)"
        )?;
    }
    if let Some(readiness) = r.get("readiness").filter(|v| v.is_object()) {
        readiness_line(out, readiness)?;
    }
    Ok(())
}

fn names(v: &Value) -> String {
    let list: Vec<String> = v.as_array().into_iter().flatten().map(cell).collect();
    if list.is_empty() {
        "-".into()
    } else {
        list.join(", ")
    }
}

pub(crate) fn print_step(out: &mut dyn Write, n: usize, s: &Value) -> anyhow::Result<()> {
    if let Some(a) = s.get("add_nodes") {
        writeln!(
            out,
            "step {n}: add nodes {} (+{} CPUs, +{} MiB; shared pools: {})",
            names(&a["nodes"]),
            cell(&a["cpus"]),
            cell(&a["memory_mib"]),
            names(&a["shared_pools"])
        )?;
    } else if let Some(a) = s.get("add_vms") {
        let placed = a["placed"].as_array().map_or(0, Vec::len);
        let refused = a["refused"].as_array().map_or(0, Vec::len);
        writeln!(
            out,
            "step {n}: add VMs — {placed} placed, {refused} refused"
        )?;
        let rows: Vec<Vec<String>> = a["placed"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| vec![cell(&p["vm_name"]), cell(&p["node_name"]), String::new()])
            .chain(
                a["refused"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| vec![cell(&p["vm_name"]), "-".into(), cell(&p["reason"])]),
            )
            .collect();
        table(out, &["VM", "NODE", "REFUSED"], &rows)?;
        for p in a["pools"].as_array().into_iter().flatten() {
            if p["overflows"] == true {
                writeln!(
                    out,
                    "pool {} is provisioned past its size ({} of {} bytes)",
                    cell(&p["pool"]),
                    cell(&p["provisioned_bytes"]),
                    cell(&p["total_bytes"])
                )?;
            }
        }
    } else if let Some(d) = s.get("drain") {
        writeln!(out, "step {n}: drain {}", cell(&d["node"]))?;
        let rows: Vec<Vec<String>> = d["moved"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| vec![cell(&m["vm_name"]), cell(&m["to_name"]), String::new()])
            .chain(
                d["blocked"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|b| vec![cell(&b["vm_name"]), "-".into(), cell(&b["reason"])]),
            )
            .collect();
        table(out, &["VM", "TO", "BLOCKED"], &rows)?;
        hidden_line(out, d)?;
    } else if let Some(f) = s.get("fail") {
        writeln!(out, "step {n}: {} fails", names(&f["failed"]))?;
        let rows: Vec<Vec<String>> = f["moves"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| {
                let mut note = Vec::new();
                if m["stays_stopped"] == true {
                    note.push("stays stopped".to_string());
                }
                if m["broken_rules"].is_array() {
                    note.push(format!("breaks {}", names(&m["broken_rules"])));
                }
                if m["replica_at"].is_u64() {
                    note.push(format!("from replica at {}", cell(&m["replica_at"])));
                }
                vec![
                    cell(&m["vm_name"]),
                    cell(&m["from_name"]),
                    cell(&m["to_name"]),
                    note.join("; "),
                ]
            })
            .chain(f["stranded"].as_array().into_iter().flatten().map(|x| {
                vec![
                    cell(&x["vm_name"]),
                    cell(&x["from_name"]),
                    "CANNOT START".into(),
                    cell(&x["reason"]),
                ]
            }))
            .collect();
        table(out, &["VM", "FROM", "TO", "NOTE"], &rows)?;
        hidden_line(out, f)?;
        for a in f["nodes_after"].as_array().into_iter().flatten() {
            if a["overcommitted"] == true || a["oom_risk"] == true {
                writeln!(
                    out,
                    "{}: memory allocated {} of {} MiB{}",
                    cell(&a["name"]),
                    cell(&a["mem_alloc_mib"]),
                    cell(&a["mem_usable_mib"]),
                    if a["oom_risk"] == true {
                        " (estimated use past 95 %)"
                    } else {
                        ""
                    }
                )?;
            }
        }
    }
    Ok(())
}

/// 볼 수 없는 VM(폴더 권한)이라 빠진 수(계획 81 리뷰 1)
fn hidden_line(out: &mut dyn Write, v: &Value) -> anyhow::Result<()> {
    if let Some(n) = v["hidden_vms"].as_u64().filter(|n| *n > 0) {
        writeln!(out, "{n} VM(s) you cannot see are left out")?;
    }
    Ok(())
}

/// 못 켜는 VM 수(볼 수 없는 것 포함)
fn stranded_count(n: &Value) -> u64 {
    n["stranded"].as_array().map_or(0, |s| s.len() as u64) + n["hidden_vms"].as_u64().unwrap_or(0)
}

/// 노드마다 "이 노드가 죽으면"
fn nodes_table(out: &mut dyn Write, readiness: &Value) -> anyhow::Result<()> {
    let rows: Vec<Vec<String>> = readiness["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| {
            let mut stranded: Vec<String> = n["stranded"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| cell(&s["vm_name"]))
                .collect();
            if let Some(h) = n["hidden_vms"].as_u64().filter(|h| *h > 0) {
                stranded.push(format!("{h} hidden"));
            }
            vec![
                cell(&n["name"]),
                cell(&n["ha_vms"]),
                cell(&n["moves"]),
                if stranded.is_empty() {
                    "-".into()
                } else {
                    stranded.join(", ")
                },
                names(&n["overcommitted_nodes"]),
                cell(&n["spare_mib"]),
                cell(&n["level"]),
            ]
        })
        .collect();
    table(
        out,
        &[
            "IF NODE FAILS",
            "HA VMS",
            "MOVES",
            "CANNOT START",
            "OVERCOMMITTED",
            "SPARE MIB",
            "LEVEL",
        ],
        &rows,
    )?;
    Ok(())
}

/// 끝의 N+1 줄
pub(crate) fn readiness_line(out: &mut dyn Write, r: &Value) -> anyhow::Result<()> {
    let level = cell(&r["level"]);
    let mut line = format!("N+1: {level} (spare {} MiB", cell(&r["spare_mib"]));
    if let Some(w) = r["worst"].as_str() {
        line += &format!(" if {w} fails");
    }
    line += ")";
    if let Some(bad) = r["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|n| stranded_count(n) > 0)
    {
        line += &format!(
            " — if {} fails, {} HA VM(s) cannot start",
            cell(&bad["name"]),
            stranded_count(bad)
        );
    }
    if r["reserve"]["ok"] == false {
        line += " — the HA reserve is not kept";
    }
    writeln!(out, "{line}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::fake_api;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        cmd: Top,
    }

    #[derive(Subcommand)]
    enum Top {
        Simulate(SimulateArgs),
        Ha {
            #[command(subcommand)]
            cmd: HaCmd,
        },
    }

    fn sim(args: &[&str]) -> Result<SimulateArgs, clap::Error> {
        let mut argv = vec!["t", "simulate"];
        argv.extend_from_slice(args);
        Cli::try_parse_from(argv).map(|c| match c.cmd {
            Top::Simulate(a) => a,
            Top::Ha { .. } => unreachable!(),
        })
    }

    #[test]
    fn each_command_makes_one_step() {
        let body = |args: &[&str]| request(&sim(args).unwrap()).unwrap();
        assert_eq!(
            body(&["fail", "svc01", "svc02"]),
            json!({ "steps": [{ "fail": { "nodes": ["svc01", "svc02"] } }] })
        );
        assert_eq!(
            body(&["fail", "--zone", "zone=rack-a", "--no-load"]),
            json!({ "steps": [{ "fail": { "node_tag": "zone=rack-a" } }], "use_load": false })
        );
        assert_eq!(
            body(&[
                "add-vms",
                "--count",
                "20",
                "--vcpus",
                "4",
                "--memory",
                "8G",
                "--disk",
                "ceph:100G",
                "--ha-group",
                "web"
            ]),
            json!({ "steps": [{ "add_vms": {
                "count": 20, "vcpus": 4, "memory_mib": 8192,
                "disks": [{ "pool": "ceph", "size_bytes": 100u64 << 30 }],
                "ha": { "group": "web" }
            } }] })
        );
        assert_eq!(
            body(&[
                "add-node", "--like", "svc01", "--count", "2", "--label", "zone=b"
            ]),
            json!({ "steps": [{ "add_nodes": { "like": "svc01", "count": 2, "labels": { "zone": "b" } } }] })
        );
        assert_eq!(
            body(&["drain", "svc03"]),
            json!({ "steps": [{ "drain": { "node": "svc03" } }] })
        );
        // 하나는 있어야 하고 -f와 하위 명령은 함께 쓰지 않는다.
        assert!(request(&sim(&[]).unwrap()).is_err());
        assert!(sim(&["fail"]).is_err());
        assert!(sim(&["fail", "a", "--zone", "z=1"]).is_err());
        assert!(sim(&["add-vms", "--memory", "1G", "--disk", "ceph"]).is_err());
        assert!(request(&sim(&["-f", "x.yaml", "drain", "a"]).unwrap()).is_err());
    }

    #[test]
    fn a_steps_file_is_read_as_yaml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("steps.yaml");
        std::fs::write(
            &path,
            "- add_nodes: { like: svc01 }\n- add_vms: { count: 20, memory_mib: 8192 }\n- fail: { nodes: [svc02] }\n",
        )
        .unwrap();
        let body = request(&sim(&["-f", path.to_str().unwrap()]).unwrap()).unwrap();
        assert_eq!(body["steps"].as_array().unwrap().len(), 3);
        assert_eq!(body["steps"][2], json!({ "fail": { "nodes": ["svc02"] } }));
    }

    #[tokio::test]
    async fn prints_moves_stranded_vms_and_the_n_plus_one_line() {
        let readiness = json!({
            "level": "insufficient", "spare_mib": 2048, "worst": "svc02",
            "nodes": [{ "name": "svc02", "ha_vms": 5, "moves": 2, "spare_mib": 2048, "level": "insufficient",
                        "stranded": [{ "vm_name": "db1", "from_name": "svc02", "reason": "no node" }],
                        "hidden_vms": 2 }]
        });
        let reply = readiness.clone();
        let (client, seen) = fake_api(move |_, path| match path {
            "/api/v1/simulate" => (
                200,
                json!({
                    "revision": 1, "scored": false, "capacity_after": {},
                    "steps": [{ "fail": {
                        "failed": ["svc02"],
                        "moves": [{ "vm_name": "web1", "from_name": "svc02", "to_name": "svc01",
                                    "broken_rules": ["spread"] }],
                        "stranded": [{ "vm_name": "db1", "from_name": "svc02", "reason": "no node" }],
                        "hidden_vms": 2,
                        "nodes_after": [{ "name": "svc01", "overcommitted": true, "oom_risk": false,
                                          "mem_alloc_mib": 9000, "mem_usable_mib": 8192 }]
                    } }],
                    "readiness": reply
                }),
            ),
            "/api/v1/ha/readiness" => (200, json!({ "readiness": reply, "stale": false })),
            _ => (404, json!({ "code": "not_found", "message": path })),
        })
        .await;
        let mut out = Vec::new();
        simulate(
            &client,
            sim(&["fail", "svc02", "--no-load"]).unwrap(),
            false,
            &mut out,
        )
        .await
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("web1") && text.contains("breaks spread"),
            "{text}"
        );
        assert!(text.contains("CANNOT START"), "{text}");
        assert!(
            text.contains("svc01: memory allocated 9000 of 8192 MiB"),
            "{text}"
        );
        assert!(
            text.contains("N+1: insufficient (spare 2048 MiB if svc02 fails) — if svc02 fails, 3 HA VM(s) cannot start"),
            "{text}"
        );
        // 볼 수 없는 VM은 수로만(계획 81 리뷰 1)
        assert!(
            text.contains("2 VM(s) you cannot see are left out"),
            "{text}"
        );
        assert_eq!(
            seen.lock().unwrap()[0].body,
            json!({ "steps": [{ "fail": { "nodes": ["svc02"] } }], "use_load": false })
        );
        let mut out = Vec::new();
        ha(&client, HaCmd::Readiness, false, &mut out)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("IF NODE FAILS") && text.contains("db1, 2 hidden"),
            "{text}"
        );
    }
}
