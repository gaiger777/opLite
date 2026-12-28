//! `orbivisorctl rehearse`(계획 180): 저장하기 전에 `POST /rehearsals`로 무엇이 끊기고 멈추는지 본다(읽기 전용).
//!
//! 끝 코드는 자동화가 멈출 수 있게 `impact` 2, `clear` 0. `partial`은 0이지만 모르는 것을 표준 오류에 알리고 `--strict`면 2다.

use std::io::{Read, Write};
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::client::Client;
use crate::declarative::Exit;
use crate::flow::{parse_since, proto_cell};
use crate::output::{cell, json as print_json, table};

/// `rehearse`: 하위 명령 하나 또는 `-f`(변경 목록 YAML·JSON)
#[derive(Args)]
pub(crate) struct RehearseArgs {
    #[command(subcommand)]
    cmd: Option<RehearseCmd>,
    /// 변경 목록 파일(YAML·JSON — `changes:` 목록이나 `POST /rehearsals` 본문 그대로, `-`는 표준 입력)
    #[arg(short = 'f', long = "file")]
    file: Option<PathBuf>,
    /// 조회할 흐름의 기간: 현재까지 `7d`·`36h`(기본 7일)
    #[arg(long, global = true, value_parser = parse_since)]
    window: Option<u64>,
    /// 알 수 없는 항목이 있어도 종료 코드 2
    #[arg(long, global = true)]
    strict: bool,
}

#[derive(Subcommand)]
enum RehearseCmd {
    /// 노드를 비우고 전원을 끄는 경우
    NodeOff {
        node: String,
        /// 클러스터에서 제거하는 경우(돌아오지 않는다)
        #[arg(long)]
        remove: bool,
    },
    /// 라우터를 삭제하는 경우
    Router(Gone),
    /// 유동 IP를 삭제하는 경우
    Fip(Gone),
    /// 로드 밸런서를 삭제하는 경우
    Lb(Gone),
}

#[derive(Args)]
struct Gone {
    name: String,
    /// 삭제(수정은 `-f`로 스펙 전체를 지정한다)
    #[arg(long, required = true)]
    delete: bool,
}

/// 요청 몸
fn request(args: &RehearseArgs, now: u64) -> anyhow::Result<Value> {
    let mut body = match (&args.file, &args.cmd) {
        (Some(_), Some(_)) => bail!("give either a change or -f, not both"),
        (Some(path), None) => {
            let text = if path.as_os_str() == "-" {
                let mut text = String::new();
                std::io::stdin().read_to_string(&mut text)?;
                text
            } else {
                std::fs::read_to_string(path)
                    .with_context(|| format!("cannot read {}", path.display()))?
            };
            let v: Value = serde_saphyr::from_str(&text)
                .with_context(|| format!("{} is not YAML or JSON", path.display()))?;
            match v {
                Value::Array(changes) => json!({ "changes": changes }),
                Value::Object(_) if v.get("changes").is_some() => v,
                _ => bail!(
                    "{} must hold a list of changes or `changes:`",
                    path.display()
                ),
            }
        }
        (None, Some(cmd)) => {
            let change = match cmd {
                RehearseCmd::NodeOff { node, remove } => {
                    json!({ "node_off": { "node": node, "remove": remove } })
                }
                RehearseCmd::Router(g) => json!({ "router": { "name": g.name } }),
                RehearseCmd::Fip(g) => json!({ "floating_ip": { "name": g.name } }),
                RehearseCmd::Lb(g) => json!({ "load_balancer": { "name": g.name } }),
            };
            json!({ "changes": [change] })
        }
        (None, None) => bail!("give a change (node-off, router, fip, lb) or -f changes.yaml"),
    };
    if let Some(secs) = args.window {
        body["window"] = json!({ "from": now.saturating_sub(secs), "to": now });
    }
    Ok(body)
}

pub(crate) async fn rehearse(
    client: &Client,
    args: RehearseArgs,
    json_out: bool,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let r = client.post("/rehearsals", &request(&args, now)?).await?;
    if json_out {
        print_json(out, &r)?;
    } else {
        print(out, &crate::ask::clean_value(&r))?;
    }
    match exit(&r, args.strict) {
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}

/// 끝 코드(없으면 0). 모르는 결론은 0으로 넘기지 않는다.
fn exit(r: &Value, strict: bool) -> Option<Exit> {
    match r["verdict"].as_str() {
        Some("clear") => None,
        Some("partial") if !strict => {
            eprintln!("warning: not everything could be checked: {}", unknown(r));
            None
        }
        _ => Some(Exit {
            code: 2,
            message: None,
        }),
    }
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// 끝: `이름 (주소)`
fn end(v: &Value) -> String {
    let address = v["address"].as_str().unwrap_or("any");
    let address = address
        .strip_suffix("/32")
        .or(address.strip_suffix("/128"))
        .unwrap_or(address);
    match (v["name"].as_str(), v["peer"]["kind"].as_str()) {
        (Some(name), _) => format!("{name} ({address})"),
        (None, Some("vm_hidden")) => format!("{address} (a VM you cannot see)"),
        _ => address.into(),
    }
}

fn lines(out: &mut dyn Write, title: &str, v: &Value) -> anyhow::Result<()> {
    let rows: Vec<Vec<String>> = list(v)
        .map(|l| {
            vec![
                end(&l["from"]),
                end(&l["to"]),
                proto_cell(&l["proto"]),
                cell(&l["port"]),
                cell(&l["count"]),
                l["last_ms"]
                    .as_i64()
                    .map_or_else(|| "-".into(), crate::metrics::ms_time),
                cell(&l["reason"]),
            ]
        })
        .collect();
    if !rows.is_empty() {
        writeln!(out, "\n{title}:")?;
        let headers = ["FROM", "TO", "PROTO", "PORT", "COUNT", "LAST", "REASON"];
        table(out, &headers, &rows)?;
    }
    Ok(())
}

/// 모르는 것 한 줄(없으면 빈 글)
fn unknown(r: &Value) -> String {
    let u = &r["unknown"];
    let mut parts = Vec::new();
    for (key, what) in [
        ("unobserved_nics", "NIC(s) were not observed"),
        (
            "partly_observed_nics",
            "NIC(s) were observed for only part of the window",
        ),
        (
            "unrecorded_lbs",
            "load balancer(s) have members whose traffic is not recorded",
        ),
        (
            "hidden_nics",
            "NIC(s) belong to VMs whose flows you cannot see",
        ),
        ("flows", "flow(s) have no path that can be decided"),
    ] {
        if let Some(n) = u[key].as_u64().filter(|n| *n > 0) {
            parts.push(format!("{n} {what}"));
        }
    }
    if let Some(n) = r["hidden_vms"].as_u64().filter(|n| *n > 0) {
        parts.push(format!("{n} VM(s) you cannot see are left out"));
    }
    if let Some(n) = r["hidden_harmed"].as_u64().filter(|n| *n > 0) {
        parts.push(format!("{n} of them would stop or lose protection"));
    }
    let nodes: Vec<String> = list(&u["incomplete_nodes"]).map(cell).collect();
    if !nodes.is_empty() {
        parts.push(format!("no answer from {}", nodes.join(", ")));
    }
    if u["truncated"] == true {
        parts.push("some records were left out (too many or too old)".into());
    }
    parts.join("; ")
}

fn print(out: &mut dyn Write, r: &Value) -> anyhow::Result<()> {
    writeln!(
        out,
        "{}",
        match r["verdict"].as_str() {
            Some("clear") => "clear: nothing seen in this window is cut or stopped",
            Some("partial") => "partial: nothing seen is cut, but not everything could be checked",
            _ => "impact: this change is refused, cuts traffic or stops VMs",
        }
    )?;
    for x in list(&r["refused"]) {
        let n = x["change"].as_u64().map_or(0, |n| n + 1);
        writeln!(
            out,
            "change {n} would be refused: {} ({})",
            cell(&x["message"]),
            cell(&x["code"])
        )?;
    }
    lines(out, "Traffic that is cut", &r["cut"])?;
    lines(out, "Traffic that must reconnect", &r["changed"])?;
    if let Some(n) = r["more"].as_u64().filter(|n| *n > 0) {
        writeln!(out, "and {n} more")?;
    }
    if let Some(n) = r["opened"].as_u64().filter(|n| *n > 0) {
        writeln!(out, "\n{n} flow(s) that are blocked now would be allowed")?;
    }
    let vms: Vec<Vec<String>> = list(&r["vms"])
        .map(|v| {
            vec![
                cell(&v["vm_name"]),
                cell(&v["effect"]),
                cell(&v["to"]),
                cell(&v["reason"]["reason"]),
            ]
        })
        .collect();
    if !vms.is_empty() {
        writeln!(out, "\nVMs:")?;
        table(out, &["VM", "EFFECT", "TO", "REASON"], &vms)?;
    }
    if r["readiness"].is_object() {
        crate::simulate::readiness_line(out, &r["readiness"])?;
    }
    let unknown = unknown(r);
    if !unknown.is_empty() {
        writeln!(out, "\nNot checked: {unknown}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::fake_api;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: RehearseArgs,
    }

    fn args(argv: &[&str]) -> Result<RehearseArgs, clap::Error> {
        Cli::try_parse_from(std::iter::once(&"t").chain(argv)).map(|c| c.args)
    }

    #[test]
    fn rehearse_args_build_the_body() {
        let body = |argv: &[&str]| request(&args(argv).unwrap(), 1_000_000).unwrap();
        assert_eq!(
            body(&["node-off", "svc01", "--remove", "--window", "1d"]),
            json!({ "changes": [{ "node_off": { "node": "svc01", "remove": true } }],
                "window": { "from": 913_600, "to": 1_000_000 } })
        );
        for (cmd, key) in [
            ("router", "router"),
            ("fip", "floating_ip"),
            ("lb", "load_balancer"),
        ] {
            assert_eq!(
                body(&[cmd, "x", "--delete"]),
                json!({ "changes": [{ key: { "name": "x" } }] })
            );
            assert!(args(&[cmd, "x"]).is_err());
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.yaml");
        let file = path.to_str().unwrap();
        for text in [
            "- router: { name: r1 }\n",
            "changes:\n- router: { name: r1 }\n",
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(
                body(&["-f", file]),
                json!({ "changes": [{ "router": { "name": "r1" } }] })
            );
        }
        std::fs::write(&path, "router: { name: r1 }\n").unwrap();
        assert!(request(&args(&["-f", file]).unwrap(), 0).is_err());
        assert!(request(&args(&[]).unwrap(), 0).is_err());
        assert!(request(&args(&["-f", file, "node-off", "a"]).unwrap(), 0).is_err());
    }

    #[test]
    fn verdict_exit_codes() {
        let code = |verdict: &str, strict| {
            exit(&json!({ "verdict": verdict, "unknown": {} }), strict).map_or(0, |e| e.code)
        };
        assert_eq!((code("clear", false), code("clear", true)), (0, 0));
        assert_eq!((code("partial", false), code("partial", true)), (0, 2));
        assert_eq!((code("impact", false), code("later", false)), (2, 2));
    }

    #[tokio::test]
    async fn output_lists_unknowns_last() {
        let line = |reason: Value| {
            json!({ "from": { "address": "10.0.0.5/32", "name": "web" },
                "to": { "address": "10.0.1.9/32", "peer": { "kind": "vm_hidden" } },
                "proto": 6, "port": 5432, "count": 7, "last_ms": 0, "reason": reason })
        };
        let reply = json!({
            "verdict": "impact",
            "refused": [{ "change": 0, "code": "fip_in_use", "message": "still used" }],
            "cut": [line(json!("no_route"))], "changed": [line(Value::Null)], "more": 3, "opened": 2,
            "vms": [{ "vm_name": "db", "effect": "stops", "reason": { "reason": "no room" } }],
            "hidden_vms": 1,
            "unknown": { "unobserved_nics": 4, "hidden_nics": 0, "flows": 0,
                "incomplete_nodes": ["svc02"], "truncated": false }
        });
        let (client, seen) = fake_api(move |_, _| (200, reply.clone())).await;
        let mut out = Vec::new();
        let err = rehearse(
            &client,
            args(&["router", "r1", "--delete"]).unwrap(),
            false,
            &mut out,
        )
        .await
        .unwrap_err();
        assert_eq!(err.downcast::<Exit>().unwrap().code, 2);
        assert_eq!(seen.lock().unwrap()[0].path(), "/api/v1/rehearsals");
        let text = String::from_utf8(out).unwrap();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s}: {text}"));
        let order = [
            at("impact:"),
            at("change 1 would be refused: still used (fip_in_use)"),
            at("Traffic that is cut"),
            at("no_route"),
            at("must reconnect"),
            at("and 3 more"),
            at("no room"),
            at("Not checked: 4 NIC(s) were not observed; 1 VM(s)"),
        ];
        assert!(order.is_sorted(), "{text}");
        assert!(text.contains("web (10.0.0.5)"), "{text}");
        assert!(text.contains("10.0.1.9 (a VM you cannot see)"), "{text}");
        assert!(text.contains("no answer from svc02"), "{text}");
    }
}
