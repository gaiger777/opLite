//! `orbivisorctl san`(계획 181·189): 노드의 잠금 준비, FC 포트 보기, 배열 훑어보기, 공유 볼륨 그룹 만들기와 늘리기. 풀 명령과 함께 쓰는 NVMe/TCP 인자도 여기 있다.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::ceph::{started, wait};
use crate::cli::{ChapArgs, chap_body, items, read_password};
use crate::client::{Client, seg};
use crate::output::{bytes, cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum SanCmd {
    /// 노드가 공유 볼륨 그룹을 사용하도록 잠금 데몬(lvmlockd·sanlock)을 준비한다. VM은 계속 실행되고 orbivisord만 잠시 재시작한다. HA
    /// VM이 있는 노드는 먼저 비운다. 노드를 여러 개 지정하면 하나씩 준비한다.
    Prepare {
        #[arg(required = true)]
        nodes: Vec<String>,
        /// sanlock host_id(1~2000). 생략하면 사용 가능한 번호를 선택한다. 다른 클러스터와 볼륨 그룹을 공유할 때만 지정한다(노드 하나씩).
        #[arg(long)]
        host_id: Option<u16>,
        /// 기다리지 않는다(노드 하나일 때만).
        #[arg(long)]
        no_wait: bool,
    },
    /// 모든 노드가 배열에 연결해 인식한 LUN을 보고한다. LUN에는 아무것도 쓰지 않는다. 접속 정보를 지정하지 않으면 이미 인식된 LUN만 확인한다.
    Scan(Box<ScanArgs>),
    /// 빈 LUN에 공유 볼륨 그룹을 생성한다. 비어 있지 않은 LUN은 거부한다(삭제하지 않는다).
    CreateVg {
        /// 볼륨 그룹 이름. 이 이름으로 `pool create --lvm-shared`를 실행한다.
        vg: String,
        /// `san scan`이 보고한 LUN의 WWID
        #[arg(long, value_name = "WWID")]
        lun: String,
        /// 생성할 노드(잠금이 준비되고 LUN이 인식되어야 한다)
        #[arg(long)]
        node: String,
        #[arg(long)]
        no_wait: bool,
    },
    /// 노드의 FC HBA 포트를 표시한다. 스위치의 조닝과 배열의 호스트에는 이 WWPN을 등록한다.
    Ports {
        /// 표시할 노드(여러 번). 생략하면 모든 노드
        #[arg(long = "node")]
        nodes: Vec<String>,
    },
    /// 배열에서 LUN을 확장한 만큼 공유 LVM 풀의 용량을 늘린다. VM은 계속 실행된다. 축소는 지원하지 않는다.
    Grow {
        /// 풀 이름
        pool: String,
        #[arg(long)]
        no_wait: bool,
    },
    /// 빈 LUN을 공유 LVM 풀에 추가한다. 비어 있지 않은 LUN은 거부한다(삭제하지 않는다). 추가한 LUN은 제거할 수 없다.
    AddLun {
        /// 풀 이름
        pool: String,
        /// `san scan`이 보고한 LUN의 WWID
        #[arg(long, value_name = "WWID")]
        lun: String,
        #[arg(long)]
        no_wait: bool,
    },
    /// 끊긴 FC 경로를 정상으로 처리해 경로 경보를 해제한다. 경로를 의도적으로 줄이거나 교체했을 때 사용한다. 처리한 경로가 복구된 후 다시 끊기거나
    /// 다른 경로가 끊기면 경보가 다시 발생한다.
    AcceptPaths {
        /// 풀 이름
        pool: String,
        /// 처리할 노드(여러 번). 생략하면 끊긴 경로가 있는 모든 노드
        #[arg(long = "node")]
        nodes: Vec<String>,
    },
}

/// NVMe/TCP 접속. 키는 인자로 받지 않고 파일로만 받는다.
#[derive(Args, Default)]
pub(crate) struct NvmeArgs {
    /// NVMe/TCP 포털 `HOST[:PORT]`(여러 번 — 다중 경로, 기본 포트 4420)
    #[arg(long, value_name = "HOST[:PORT]")]
    pub(crate) nvme_portal: Vec<String>,
    /// NVMe 서브시스템 이름(NQN)
    #[arg(long, value_name = "NQN", requires = "nvme_portal")]
    pub(crate) nvme_nqn: Option<String>,
    #[command(flatten)]
    pub(crate) auth: NvmeAuthArgs,
}

/// DH-HMAC-CHAP 키
#[derive(Args, Default)]
pub(crate) struct NvmeAuthArgs {
    /// 노드의 DH-HMAC-CHAP 키(`DHHC-1:…`)를 담은 파일
    #[arg(long, value_name = "FILE")]
    pub(crate) nvme_key_file: Option<PathBuf>,
    /// 배열의 키를 담은 파일(배열도 자신을 인증한다 — 권장)
    #[arg(long, value_name = "FILE", requires = "nvme_key_file")]
    pub(crate) nvme_mutual_key_file: Option<PathBuf>,
}

impl NvmeAuthArgs {
    /// `{key, mutual?}`. 키 파일이 없으면 없다.
    pub(crate) fn body(&self) -> anyhow::Result<Option<Value>> {
        let Some(file) = &self.nvme_key_file else {
            return Ok(None);
        };
        let mut auth = json!({ "key": read_password(Some(file), "")? });
        if let Some(file) = &self.nvme_mutual_key_file {
            auth["mutual"] = json!({ "key": read_password(Some(file), "")? });
        }
        Ok(Some(auth))
    }
}

impl NvmeArgs {
    /// `{portals, nqn, auth?}`. 포털이 없으면 없다.
    pub(crate) fn body(&self) -> anyhow::Result<Option<Value>> {
        if self.nvme_portal.is_empty() {
            if self.auth.nvme_key_file.is_some() {
                anyhow::bail!("--nvme-key-file needs --nvme-portal and --nvme-nqn");
            }
            return Ok(None);
        }
        let Some(nqn) = &self.nvme_nqn else {
            anyhow::bail!("--nvme-portal needs --nvme-nqn");
        };
        let mut nvme = json!({ "portals": self.nvme_portal, "nqn": nqn });
        if let Some(auth) = self.auth.body()? {
            nvme["auth"] = auth;
        }
        Ok(Some(nvme))
    }
}

#[derive(Args)]
pub(crate) struct ScanArgs {
    #[command(flatten)]
    nvme: NvmeArgs,
    /// iSCSI 포털 `HOST[:PORT]`(여러 번 — 다중 경로)
    #[arg(
        long,
        value_name = "HOST[:PORT]",
        requires = "iscsi_target",
        conflicts_with = "nvme_portal"
    )]
    iscsi_portal: Vec<String>,
    /// iSCSI 타깃 이름(IQN)
    #[arg(long, requires = "iscsi_portal")]
    iscsi_target: Option<String>,
    #[command(flatten)]
    chap: ChapArgs,
    /// 스캔할 노드(여러 번). 생략하면 모든 노드
    #[arg(long = "node")]
    nodes: Vec<String>,
}

fn scan_body(args: &ScanArgs, input: &mut dyn std::io::BufRead) -> anyhow::Result<Value> {
    let mut body = json!({ "nodes": args.nodes });
    if let Some(nvme) = args.nvme.body()? {
        body["nvme"] = nvme;
    }
    let chap = chap_body(&args.chap, input)?;
    match (args.iscsi_portal.split_first(), &args.iscsi_target) {
        (Some((portal, more)), Some(target)) => {
            let mut iscsi = json!({ "portal": portal, "target": target });
            if !more.is_empty() {
                iscsi["portals"] = json!(more);
            }
            if let Some(chap) = chap {
                iscsi["chap"] = chap;
            }
            body["iscsi"] = iscsi;
        }
        _ if chap.is_some() => anyhow::bail!("--chap-user needs --iscsi-portal and --iscsi-target"),
        _ => {}
    }
    Ok(body)
}

/// LUN에 담긴 것 한 마디
fn content(lun: &Value) -> String {
    let c = &lun["content"];
    match c["kind"].as_str() {
        Some("empty") => "empty".into(),
        Some("shared_vg") if lun["growable_bytes"].as_u64().is_some_and(|n| n > 0) => format!(
            "shared volume group {} (can grow by {})",
            cell(&c["name"]),
            bytes(&lun["growable_bytes"])
        ),
        Some("shared_vg") => format!("shared volume group {}", cell(&c["name"])),
        _ => cell(&c["what"]),
    }
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn write_ports(out: &mut dyn Write, nodes: &[Value]) -> anyhow::Result<()> {
    let mut rows = Vec::new();
    for node in nodes {
        for port in list(&node["status"]["san"]["fc"]) {
            let targets = list(&port["targets"]);
            let online = targets.iter().filter(|t| t["state"] == "online").count();
            // 노드는 포트마다 대상을 정한 수까지만 알린다.
            let more = if port["truncated"] == true { "+" } else { "" };
            rows.push(vec![
                cell(&node["name"]),
                cell(&port["wwpn"]),
                cell(&port["state"]),
                cell(&port["speed"]),
                format!("{online}/{}{more}", targets.len()),
            ]);
        }
    }
    if rows.is_empty() {
        writeln!(out, "no node reports an FC port")?;
        return Ok(());
    }
    let head = ["NODE", "WWPN", "STATE", "SPEED", "TARGETS"];
    table(out, &head, &rows)?;
    Ok(())
}

fn write_accepted(out: &mut dyn Write, pool: &str, done: &Value) -> anyhow::Result<()> {
    let row = |n: &Value| {
        let paths = list(&n["paths"]).iter();
        let paths = paths.map(|p| format!("{}>{}", cell(&p["port"]), cell(&p["target"])));
        let mut paths = paths.collect::<Vec<_>>().join(",");
        if paths.is_empty() {
            paths = "-".into();
        }
        vec![cell(&n["name"]), paths, cell(&n["error"])]
    };
    let rows: Vec<_> = list(&done["nodes"]).iter().map(row).collect();
    if rows.is_empty() {
        writeln!(out, "no lost FC path to pool {pool}")?;
        return Ok(());
    }
    table(out, &["NODE", "ACCEPTED", "ERROR"], &rows)?;
    Ok(())
}

fn write_scan(out: &mut dyn Write, scan: &Value) -> anyhow::Result<()> {
    let nodes = list(&scan["nodes"]);
    let luns: Vec<Vec<String>> = list(&scan["luns"])
        .iter()
        .map(|l| {
            let seen = l["nodes"].as_array().map_or(0, Vec::len);
            vec![
                cell(&l["wwid"]),
                bytes(&l["size_bytes"]),
                cell(&l["product"]),
                cell(&l["paths"]),
                format!("{seen}/{}", nodes.len()),
                content(l),
            ]
        })
        .collect();
    if luns.is_empty() {
        writeln!(out, "no LUN is visible")?;
    } else {
        table(
            out,
            &["LUN", "SIZE", "PRODUCT", "PATHS", "NODES", "CONTENT"],
            &luns,
        )?;
    }
    writeln!(out)?;
    let rows: Vec<Vec<String>> = nodes
        .iter()
        .map(|n| {
            vec![
                cell(&n["name"]),
                if n["locking"] == true { "yes" } else { "no" }.into(),
                cell(&n["initiator"]),
                list(&n["fc"])
                    .iter()
                    .map(|p| cell(&p["wwpn"]))
                    .collect::<Vec<_>>()
                    .join(","),
                cell(&n["error"]),
            ]
        })
        .collect();
    let head = ["NODE", "PREPARED", "INITIATOR", "WWPN", "ERROR"];
    table(out, &head, &rows)?;
    Ok(())
}

/// 준비 Task를 기다린다. 우리가 붙은 노드의 orbivisord가 다시 시작할 수 있으므로 그동안 끊긴 연결은 다시 해 본다.
async fn wait_restart(
    client: &Client,
    task: &Value,
    node: &str,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        let e = match wait(client, task, node, err).await {
            Ok(_) => return Ok(()),
            Err(e) => e,
        };
        let lost = e.chain().any(|c| c.is::<reqwest::Error>());
        if !lost || Instant::now() > deadline {
            return Err(e);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

pub(crate) async fn san(
    client: &Client,
    cmd: SanCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        SanCmd::Prepare {
            nodes,
            host_id,
            no_wait,
        } => {
            if nodes.len() > 1 && (host_id.is_some() || no_wait) {
                anyhow::bail!("give one node with --host-id or --no-wait");
            }
            // 하나씩: 여러 노드의 orbivisord가 함께 멈추면 과반수를 잃는다.
            for node in &nodes {
                let mut body = json!({ "node": node });
                if let Some(id) = host_id {
                    body["host_id"] = json!(id);
                }
                let task = client.post("/san/prepare", &body).await?;
                if no_wait {
                    return started(out, &task);
                }
                wait_restart(client, &task, node, err).await?;
                writeln!(
                    out,
                    "{node}: ready for shared volume groups (host_id {})",
                    cell(&task["spec"]["op"]["host_id"])
                )?;
            }
        }
        SanCmd::Scan(args) => {
            let body = scan_body(&args, &mut std::io::stdin().lock())?;
            let scan = client.post("/san/scan", &body).await?;
            if json_out {
                print_json(out, &scan)?;
            } else {
                write_scan(out, &scan)?;
            }
        }
        SanCmd::CreateVg {
            vg,
            lun,
            node,
            no_wait,
        } => {
            let body = json!({ "node": node, "wwid": lun, "vg": vg });
            let task = client.post("/san/volume-groups", &body).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &node, err).await?;
            writeln!(
                out,
                "volume group {vg} created; make a pool on it with `orbivisorctl pool create NAME --lvm-shared {vg}` and the same connection options"
            )?;
        }
        SanCmd::Ports { nodes: wanted } => {
            let nodes = if wanted.is_empty() {
                items(&client.get("/nodes").await?)
            } else {
                let mut nodes = Vec::new();
                for node in &wanted {
                    nodes.push(client.get(&format!("/nodes/{}", seg(node))).await?);
                }
                nodes
            };
            if json_out {
                let ports: Vec<Value> = nodes
                    .iter()
                    .map(|n| json!({ "node": n["name"], "ports": list(&n["status"]["san"]["fc"]) }))
                    .collect();
                print_json(out, &json!(ports))?;
            } else {
                write_ports(out, &nodes)?;
            }
        }
        SanCmd::Grow { pool, no_wait } => {
            let path = format!("/san/volume-groups/{}/grow", seg(&pool));
            let task = client.post(&path, &json!({})).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &pool, err).await?;
            writeln!(out, "pool {pool} now uses the full size of its LUNs")?;
        }
        SanCmd::AddLun { pool, lun, no_wait } => {
            let path = format!("/san/volume-groups/{}/luns", seg(&pool));
            let task = client.post(&path, &json!({ "wwid": lun })).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &pool, err).await?;
            writeln!(out, "LUN {lun} added to pool {pool}")?;
        }
        SanCmd::AcceptPaths { pool, nodes } => {
            let path = format!("/san/volume-groups/{}/accept-paths", seg(&pool));
            let done = client.post(&path, &json!({ "nodes": nodes })).await?;
            if json_out {
                print_json(out, &done)?;
            } else {
                write_accepted(out, &pool, &done)?;
            }
            if list(&done["nodes"]).iter().any(|n| n["error"].is_string()) {
                anyhow::bail!("some nodes did not accept their lost paths");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        cmd: SanCmd,
    }

    fn scan(argv: &[&str]) -> anyhow::Result<Value> {
        let argv = ["san", "scan"].iter().chain(argv);
        match Cli::try_parse_from(argv)?.cmd {
            SanCmd::Scan(args) => scan_body(&args, &mut "from-stdin-1\n".as_bytes()),
            _ => unreachable!(),
        }
    }

    #[test]
    fn scan_args_build_the_body() {
        assert_eq!(scan(&[]).unwrap(), json!({ "nodes": [] }));
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("key");
        std::fs::write(&key, "DHHC-1:00:k:\n").unwrap();
        let key = key.to_str().unwrap();
        let nvme = [
            "--nvme-portal",
            "10.0.0.5",
            "--nvme-portal",
            "10.0.1.5",
            "--nvme-nqn",
            "nqn.x",
        ];
        let with_key = [&nvme[..], &["--nvme-key-file", key, "--node", "a"]].concat();
        assert_eq!(
            scan(&with_key).unwrap(),
            json!({ "nodes": ["a"], "nvme": { "portals": ["10.0.0.5", "10.0.1.5"], "nqn": "nqn.x",
                    "auth": { "key": "DHHC-1:00:k:" } } })
        );
        let iscsi = [
            "--iscsi-portal",
            "10.0.0.5",
            "--iscsi-portal",
            "10.0.1.5",
            "--iscsi-target",
            "iqn.x",
        ];
        let chap = [&iscsi[..], &["--chap-user", "u", "--chap-secret-stdin"]].concat();
        assert_eq!(
            scan(&chap).unwrap(),
            json!({ "nodes": [], "iscsi": { "portal": "10.0.0.5", "portals": ["10.0.1.5"],
                    "target": "iqn.x", "chap": { "user": "u", "secret": "from-stdin-1" } } })
        );
        for bad in [
            &["--nvme-portal", "10.0.0.5"][..],
            &["--nvme-key-file", key],
            &["--iscsi-portal", "10.0.0.5"],
            &["--chap-user", "u", "--chap-secret-stdin"],
            &[&nvme[..], &iscsi[..]].concat(),
        ] {
            assert!(scan(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_scan_names_what_is_on_each_lun_and_why_a_node_failed() {
        let scan = json!({
            "luns": [
                { "wwid": "uuid.1", "size_bytes": 1073741824, "paths": 2, "nodes": ["a", "b"],
                  "product": "Linux", "content": { "kind": "empty" } },
                { "wwid": "uuid.2", "size_bytes": 1073741824, "paths": 1, "nodes": ["a"],
                  "content": { "kind": "shared_vg", "name": "san", "uuid": "u" } },
                { "wwid": "uuid.4", "size_bytes": 2147483648u64, "paths": 1, "nodes": ["a"],
                  "growable_bytes": 1073741824,
                  "content": { "kind": "shared_vg", "name": "big", "uuid": "v" } },
                { "wwid": "uuid.3", "size_bytes": 1073741824, "paths": 1, "nodes": ["a"],
                  "content": { "kind": "other", "what": "xfs" } }
            ],
            "nodes": [
                { "id": "a", "name": "n1", "locking": true, "initiator": "nqn.h1",
                  "fc": [{ "wwpn": "50:01" }, { "wwpn": "50:02" }] },
                { "id": "b", "name": "n2", "locking": false, "error": "refused" }
            ]
        });
        let mut out = Vec::new();
        write_scan(&mut out, &scan).unwrap();
        let text = String::from_utf8(out).unwrap();
        let line = |k: &str| text.lines().find(|l| l.starts_with(k)).unwrap().to_string();
        assert!(
            line("uuid.1").contains("2/2") && line("uuid.1").ends_with("empty"),
            "{text}"
        );
        assert!(
            line("uuid.2").ends_with("shared volume group san"),
            "{text}"
        );
        assert!(line("uuid.3").ends_with("xfs"), "{text}");
        assert!(line("uuid.4").contains("big (can grow by "), "{text}");
        assert!(line("n1").contains("nqn.h1"), "{text}");
        assert!(line("n1").contains("50:01,50:02"), "{text}");
        assert!(
            line("n2").contains("no") && line("n2").ends_with("refused"),
            "{text}"
        );
    }

    #[test]
    fn accepted_paths_are_listed_per_node() {
        let text = |done: Value| {
            let mut out = Vec::new();
            write_accepted(&mut out, "san1", &done).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert!(text(json!({ "nodes": [] })).contains("no lost FC path to pool san1"));
        let shown = text(json!({ "nodes": [
            { "id": "a", "name": "n1", "paths": [
                { "port": "50:01", "target": "50:06" }, { "port": "50:02", "target": "50:07" }] },
            { "id": "b", "name": "n2", "paths": [], "error": "the node is offline" }
        ] }));
        let line = |k: &str| shown.lines().find(|l| l.starts_with(k)).unwrap();
        let n1: Vec<_> = line("n1").split_whitespace().collect();
        assert_eq!(n1, ["n1", "50:01>50:06,50:02>50:07", "-"]);
        assert!(line("n2").ends_with("the node is offline"), "{shown}");
    }

    #[test]
    fn ports_are_listed_per_node() {
        let text = |nodes: Value| {
            let mut out = Vec::new();
            write_ports(&mut out, nodes.as_array().unwrap()).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert!(text(json!([{ "name": "n1", "status": {} }])).contains("no node reports"));
        let port = json!({ "wwpn": "50:01", "state": "online", "speed": "32 Gbit", "truncated": true,
            "targets": [{ "wwpn": "50:06", "state": "online" }, { "wwpn": "50:07", "state": "lost" }] });
        let shown = text(json!([{ "name": "n1", "status": { "san": { "fc": [port] } } }]));
        let line = shown.lines().last().unwrap();
        assert!(line.starts_with("n1") && line.ends_with("1/2+"), "{shown}");
        assert!(
            line.contains("50:01") && line.contains("32 Gbit"),
            "{shown}"
        );
    }
}
