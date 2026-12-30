//! `orbivisorctl ceph s3 …`와 `ceph rgw …`(계획 195): 관리형 Ceph의 S3 게이트웨이. 바꾸는 명령은 Task를 만들고 기본으로 끝날 때까지
//! 기다린다.

use std::io::Write;

use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::ceph::{
    DaemonRemove, SIZE_TWO, confirm, daemon_remove, parse_ec, started, task_node, wait, warn_wide,
};
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum S3Cmd {
    /// S3를 활성화한다: 객체를 저장할 Ceph 풀을 생성하고 노드에 게이트웨이를 추가한다.
    Enable(Enable),
    /// S3의 설정과 게이트웨이·주소·인증서 상태
    Status,
    /// S3의 설정을 변경한다(지정한 항목만). 게이트웨이를 한 노드씩 다시 설정한다.
    Set(Set),
    /// S3를 비활성화한다: 게이트웨이를 모두 제거하고 객체 풀을 삭제한다. 버킷이 있으면 실패한다.
    Disable {
        /// 확인을 생략한다(터미널이 아니면 있어야 한다).
        #[arg(long)]
        yes: bool,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

#[derive(Args)]
pub(crate) struct Enable {
    /// 클라이언트가 접속하는 이름(예: s3.example.com). DNS에 이 이름과 `*.이름`을 S3 주소로 등록한다.
    #[arg(long)]
    host: String,
    /// 응답하는 게이트웨이 노드에 할당되는 IPv4 주소(예: 10.0.0.50/24, 여러 번 지정). 없으면 노드의 주소를 사용한다.
    #[arg(long = "address", value_name = "IP/PREFIX")]
    addresses: Vec<String>,
    /// 포트(기본 443)
    #[arg(long)]
    port: Option<u16>,
    /// 인증서: 업로드한 TLS 인증서의 이름 또는 `acme:이름`. 없으면 클러스터 CA가 발급한다.
    #[arg(long, value_name = "NAME")]
    certificate: Option<String>,
    /// 게이트웨이를 추가할 노드(여러 번 지정). 없으면 여유 메모리가 많은 노드 둘
    #[arg(long = "node", value_name = "NODE")]
    nodes: Vec<String>,
    /// 복제 수 1~3(기본: min(3, OSD가 있는 호스트 수))
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3))]
    size: Option<u8>,
    /// 객체를 이레이저 코딩 K+M(예: 4+2)으로 저장한다.
    #[arg(long, value_parser = parse_ec)]
    ec: Option<(u8, u8)>,
    /// 이 장치 종류(hdd, ssd, nvme)의 OSD에만 저장한다.
    #[arg(long)]
    device_class: Option<String>,
    /// 사본을 분산하는 단위: host(기본), osd(테스트용), rack·row·room
    #[arg(long, value_parser = ["host", "osd", "rack", "row", "room"])]
    failure_domain: Option<String>,
    /// Task를 기다리지 않는다.
    #[arg(long)]
    no_wait: bool,
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("change").required(true).multiple(true))]
pub(crate) struct Set {
    #[arg(long, group = "change")]
    host: Option<String>,
    /// S3 주소 전체(여러 번 지정). 지정하지 않은 기존 주소는 제거된다.
    #[arg(long = "address", value_name = "IP/PREFIX", group = "change")]
    addresses: Vec<String>,
    /// S3 주소를 모두 제거하고 노드의 주소를 사용한다.
    #[arg(long, group = "change", conflicts_with = "addresses")]
    no_addresses: bool,
    #[arg(long, group = "change")]
    port: Option<u16>,
    /// 업로드한 TLS 인증서의 이름 또는 `acme:이름`
    #[arg(long, value_name = "NAME", group = "change")]
    certificate: Option<String>,
    /// 클러스터 CA가 발급하는 인증서로 되돌린다.
    #[arg(long, group = "change", conflicts_with = "certificate")]
    cluster_ca: bool,
    /// Task를 기다리지 않는다.
    #[arg(long)]
    no_wait: bool,
}

#[derive(Subcommand)]
pub(crate) enum RgwCmd {
    /// 노드에 S3 게이트웨이를 추가한다.
    Add {
        node: String,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 노드의 S3 게이트웨이를 제거한다(하나만 남으면 `--force`, 버킷이 있으면 마지막 게이트웨이는 제거할 수 없음).
    Remove(DaemonRemove),
}

/// 인증서 이름(`이름`, `acme:이름`)을 서버가 받는 가리킴으로
async fn certificate(client: &Client, name: &str) -> anyhow::Result<Value> {
    let (kind, path, name) = match name.strip_prefix("acme:") {
        Some(name) => ("acme", "certificates", name),
        None => ("uploaded", "tls-certificates", name),
    };
    let got = client.get(&format!("/{path}/{}", seg(name))).await?;
    Ok(json!({ kind: got["id"] }))
}

async fn enable_body(client: &Client, args: &Enable) -> anyhow::Result<Value> {
    let mut s3 = json!({ "host": args.host });
    if !args.addresses.is_empty() {
        s3["addresses"] = json!(args.addresses);
    }
    if let Some(port) = args.port {
        s3["port"] = json!(port);
    }
    if let Some(name) = &args.certificate {
        s3["certificate"] = certificate(client, name).await?;
    }
    let mut body = json!({ "s3": s3 });
    if !args.nodes.is_empty() {
        body["nodes"] = json!(args.nodes);
    }
    if let Some(size) = args.size {
        body["size"] = json!(size);
    }
    let mut policy = serde_json::Map::new();
    if let Some((k, m)) = args.ec {
        policy.insert("ec".into(), json!({ "k": k, "m": m }));
    }
    if let Some(class) = &args.device_class {
        policy.insert("device_class".into(), json!(class));
    }
    if let Some(domain) = &args.failure_domain {
        policy.insert("failure_domain".into(), json!(domain));
    }
    if !policy.is_empty() {
        body["policy"] = Value::Object(policy);
    }
    Ok(body)
}

async fn set_body(client: &Client, args: &Set) -> anyhow::Result<Value> {
    let mut body = json!({});
    if let Some(host) = &args.host {
        body["host"] = json!(host);
    }
    if args.no_addresses || !args.addresses.is_empty() {
        body["addresses"] = json!(args.addresses);
    }
    if let Some(port) = args.port {
        body["port"] = json!(port);
    }
    if let Some(name) = &args.certificate {
        body["certificate"] = certificate(client, name).await?;
    } else if args.cluster_ca {
        body["certificate"] = Value::Null;
    }
    Ok(body)
}

fn url(view: &Value) -> String {
    let (host, port) = (cell(&view["settings"]["host"]), &view["settings"]["port"]);
    match port.as_u64() {
        None | Some(443) => format!("https://{host}"),
        Some(port) => format!("https://{host}:{port}"),
    }
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// 지금은 되지만 알아야 할 것
fn warnings(view: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let gateways: Vec<&Value> = list(&view["gateways"]).collect();
    match gateways[..] {
        [] => out.push(
            "no node runs a gateway; add one with `orbivisorctl ceph rgw add NODE`".to_string(),
        ),
        [one] => out.push(format!(
            "only node {} runs a gateway, so S3 stops when it stops; add another one with \
             `orbivisorctl ceph rgw add NODE`",
            cell(&one["name"])
        )),
        _ => {}
    }
    for g in gateways {
        match g["state"].as_str() {
            Some("silent") => out.push(format!(
                "the gateway on node {0} does not answer; see `systemctl status ceph-radosgw@rgw.{0}` on that node",
                cell(&g["name"])
            )),
            Some("offline") => out.push(format!("node {} is offline", cell(&g["name"]))),
            _ => {}
        }
    }
    for a in list(&view["addresses"]).filter(|a| a["node"].is_null()) {
        out.push(format!("no gateway holds {} now", cell(&a["address"])));
    }
    let host = cell(&view["settings"]["host"]);
    let wildcard = format!("*.{host}");
    let mut names = list(&view["certificate"]["names"]).filter_map(Value::as_str);
    if !names.any(|n| n.eq_ignore_ascii_case(&wildcard)) {
        out.push(format!(
            "the certificate has no name {wildcard}; clients must use path-style addresses ({}/BUCKET)",
            url(view)
        ));
    }
    out
}

fn show(view: &Value, out: &mut (dyn Write + Send)) -> anyhow::Result<()> {
    writeln!(out, "S3: {}", url(view))?;
    let cert = &view["certificate"];
    let names: Vec<String> = list(&cert["names"]).map(cell).collect();
    let who = cert["name"].as_str().unwrap_or("cluster CA");
    let until = match cert["not_after"].is_null() {
        true => ", renewed automatically".to_string(),
        false => format!(", until {}", crate::cert::when(&cert["not_after"])),
    };
    writeln!(out, "certificate: {who}{until} ({})", names.join(", "))?;
    let gateways: Vec<Vec<String>> = list(&view["gateways"])
        .map(|g| vec![cell(&g["name"]), cell(&g["state"])])
        .collect();
    writeln!(out)?;
    table(out, &["GATEWAY", "STATE"], &gateways)?;
    let addresses: Vec<Vec<String>> = list(&view["addresses"])
        .map(|a| vec![cell(&a["address"]), cell(&a["node"])])
        .collect();
    if !addresses.is_empty() {
        writeln!(out)?;
        table(out, &["ADDRESS", "NODE"], &addresses)?;
    }
    Ok(())
}

pub(crate) async fn s3(
    client: &Client,
    cmd: S3Cmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let task = match &cmd {
        S3Cmd::Status => {
            let view = client.get("/ceph/s3").await?;
            if json_out {
                return Ok(print_json(out, &view)?);
            }
            show(&view, out)?;
            for w in warnings(&view) {
                writeln!(err, "warning: {w}")?;
            }
            return warn_wide(client, err).await;
        }
        S3Cmd::Enable(args) => {
            let body = enable_body(client, args).await?;
            let task = client.post("/ceph/s3", &body).await?;
            if task["spec"]["op"]["size"] == 2 && args.ec.is_none() {
                writeln!(err, "warning: {SIZE_TWO}")?;
            }
            task
        }
        S3Cmd::Set(args) => {
            let body = set_body(client, args).await?;
            client.patch("/ceph/s3", &body).await?
        }
        S3Cmd::Disable { yes, .. } => {
            confirm(
                "remove every S3 gateway and delete the Ceph pools of S3",
                "s3",
                *yes,
                err,
            )?;
            client.delete("/ceph/s3").await?
        }
    };
    let (S3Cmd::Enable(Enable { no_wait, .. })
    | S3Cmd::Set(Set { no_wait, .. })
    | S3Cmd::Disable { no_wait, .. }) = &cmd
    else {
        return Ok(());
    };
    if *no_wait {
        return started(out, &task);
    }
    wait(client, &task, &task_node(client, &task).await, err).await?;
    if matches!(cmd, S3Cmd::Disable { .. }) {
        writeln!(out, "ceph: S3 is disabled")?;
        return Ok(());
    }
    let view = client.get("/ceph/s3").await?;
    writeln!(out, "ceph: S3 is ready at {}", url(&view))?;
    for w in warnings(&view) {
        writeln!(err, "warning: {w}")?;
    }
    warn_wide(client, err).await
}

pub(crate) async fn rgw(
    client: &Client,
    cmd: RgwCmd,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        RgwCmd::Add { node, no_wait } => {
            let task = client.post("/ceph/rgw", &json!({ "node": node })).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &node, err).await?;
            writeln!(out, "ceph: S3 gateway on {node} is running")?;
            Ok(())
        }
        RgwCmd::Remove(args) => daemon_remove(client, "rgw", &args, out, err).await,
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::fake_api;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        cmd: S3Cmd,
    }

    fn parse(args: &[&str]) -> Result<S3Cmd, clap::Error> {
        let all = ["s3"].iter().chain(args);
        Cli::try_parse_from(all).map(|c| c.cmd)
    }

    fn view() -> Value {
        json!({
            "settings": { "host": "s3.example.com", "addresses": ["10.0.0.50/24"] },
            "gateways": [{ "node": "n1", "name": "node1", "state": "ok" },
                { "node": "n2", "name": "node2", "state": "silent" }],
            "addresses": [{ "address": "10.0.0.50/24", "node": "node1" }],
            "certificate": { "names": ["s3.example.com", "*.s3.example.com", "10.0.0.50"] },
        })
    }

    #[tokio::test]
    async fn s3_commands_send_only_what_was_given() {
        let (client, seen) = fake_api(|method, path| match (method, path) {
            ("GET", "/api/v1/tls-certificates/web") => (200, json!({ "id": "c1" })),
            ("GET", "/api/v1/certificates/pub") => (200, json!({ "id": "c2" })),
            _ => (202, json!({ "id": "t1", "spec": { "op": { "size": 2 } } })),
        })
        .await;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        for args in [
            &["enable", "--host", "s3.example.com", "--no-wait"][..],
            &[
                "enable",
                "--host",
                "s3.example.com",
                "--address",
                "10.0.0.50/24",
                "--port",
                "8443",
                "--certificate",
                "acme:pub",
                "--node",
                "n1",
                "--node",
                "n2",
                "--ec",
                "2+1",
                "--no-wait",
            ],
            &["set", "--certificate", "web", "--no-wait"],
            &["set", "--cluster-ca", "--no-addresses", "--no-wait"],
            &["disable", "--yes", "--no-wait"],
        ] {
            let cmd = parse(args).unwrap();
            s3(&client, cmd, false, &mut out, &mut err).await.unwrap();
        }
        let seen = seen.lock().unwrap().clone();
        let sent: Vec<(&str, &Value)> = (seen.iter())
            .filter(|s| s.method() != "GET")
            .map(|s| (s.method(), &s.body))
            .collect();
        let full = json!({
            "s3": { "host": "s3.example.com", "addresses": ["10.0.0.50/24"], "port": 8443,
                "certificate": { "acme": "c2" } },
            "nodes": ["n1", "n2"], "policy": { "ec": { "k": 2, "m": 1 } },
        });
        assert_eq!(
            sent,
            [
                ("POST", &json!({ "s3": { "host": "s3.example.com" } })),
                ("POST", &full),
                ("PATCH", &json!({ "certificate": { "uploaded": "c1" } })),
                ("PATCH", &json!({ "certificate": null, "addresses": [] })),
                ("DELETE", &Value::Null),
            ]
        );
        // size 2의 경고는 복제일 때만 나온다.
        let err = String::from_utf8(err).unwrap();
        assert_eq!(err.matches("size 2").count(), 1, "{err}");
        assert!(parse(&["set", "--no-wait"]).is_err());
        assert!(parse(&["set", "--cluster-ca", "--certificate", "web"]).is_err());
    }

    #[test]
    fn status_shows_who_serves_and_what_is_missing() {
        let mut out = Vec::new();
        show(&view(), &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.starts_with("S3: https://s3.example.com\ncertificate: cluster CA"),
            "{out}"
        );
        assert!(out.contains("10.0.0.50/24  node1"), "{out}");
        let said = warnings(&view());
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("ceph-radosgw@rgw.node2"), "{said:?}");

        let mut alone = view();
        alone["gateways"] = json!([{ "node": "n1", "name": "node1", "state": "offline" }]);
        alone["addresses"][0]["node"] = Value::Null;
        alone["certificate"] =
            json!({ "name": "web", "names": ["s3.example.com"], "not_after": 0 });
        alone["settings"]["port"] = json!(8443);
        let said = warnings(&alone).join("\n");
        for want in [
            "only node node1",
            "node1 is offline",
            "no gateway holds 10.0.0.50/24",
            "https://s3.example.com:8443/BUCKET",
        ] {
            assert!(said.contains(want), "{want}: {said}");
        }
    }
}
