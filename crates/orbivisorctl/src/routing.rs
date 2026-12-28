//! `orbivisorctl router …`·`fip …`·`node sdn …`(계획 66 §13): SDN 라우터, 유동 IP, 노드의 physnet·게이트웨이. 바꾸는 명령은
//! 리소스를 읽어 고친 뒤 리비전 확인(`If-Match`)으로 쓴다.

use std::io::Write;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::{Value, json};

use crate::cli::SpecRetries;
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum RouterCmd {
    List,
    /// 라우터와 게이트웨이 표(노드·우선순위·현재 활성 노드), 물리 라우터에 설정할 경로
    Get {
        router: String,
    },
    /// 라우터를 생성한다(네트워크 폴더의 network.config).
    Create {
        name: String,
        /// 외부 게이트웨이 `NET[,ip=A[+B]][,snat=on|off]`(공급자 네트워크, 주소는 없으면 서버가 선택한다)
        #[arg(long, value_name = "NET[,ip=A[+B]][,snat=on|off]", value_parser = parse_external)]
        external: Option<Value>,
        /// 연결할 오버레이 SDN 네트워크(여러 번)
        #[arg(long = "interface", value_name = "NET")]
        interfaces: Vec<String>,
        #[arg(long)]
        description: Option<String>,
        /// 배치할 네트워크 폴더(경로나 id)
        #[arg(long)]
        folder: Option<String>,
    },
    /// 라우터를 삭제한다(인터페이스가 없어야 한다).
    Delete {
        router: String,
    },
    /// 내 네트워크를 이 네트워크가 인터페이스인 라우터에서 분리한다(네트워크의 network.config — 라우터를 읽을 수 없어도)
    Detach {
        network: String,
    },
    /// 인터페이스(오버레이 SDN 네트워크 — 해당 서브넷 게이트웨이가 라우터 주소)
    Interface {
        #[command(subcommand)]
        cmd: InterfaceCmd,
    },
    /// 정적 경로
    Route {
        #[command(subcommand)]
        cmd: RouteCmd,
    },
    /// 외부 게이트웨이(공급자 네트워크)
    External {
        #[command(subcommand)]
        cmd: ExternalCmd,
    },
    /// BGP(물리 라우터에 유동 IP·부하 분산 주소·내부 네트워크를 알리고 경로를 받는다)
    Bgp {
        #[command(subcommand)]
        cmd: BgpCmd,
    },
    /// 정책(인바운드 네트워크·주소·프로토콜로 선택한 트래픽의 다음 홉 변경·폐기·허용)
    Policy {
        #[command(subcommand)]
        cmd: PolicyCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum BgpCmd {
    /// 설정, 세션 상태, 알리는 접두사
    Show { router: String },
    /// BGP 설정 전체를 교체한다(루트 cluster.admin). 같은 이웃의 비밀번호는 지정하지 않으면 유지한다.
    Set(BgpSetArgs),
    /// BGP를 끈다.
    Clear { router: String },
}

#[derive(Args)]
pub(crate) struct BgpSetArgs {
    router: String,
    /// 이 라우터의 AS 번호
    #[arg(long)]
    asn: u32,
    /// 물리 라우터 `IP,asn=N[,bfd=off][,password-env=VAR|password-file=PATH|password=none]`(1-4번)
    #[arg(long = "neighbor", required = true, value_parser = parse_neighbor,
          value_name = "IP,asn=N[,bfd=off][,password-env=VAR|password-file=PATH|password=none]")]
    neighbors: Vec<Value>,
    /// 알릴 내부 서브넷(여러 번, 인터페이스 네트워크의 서브넷, SNAT를 끈 라우터만)
    #[arg(long = "advertise-subnet", value_name = "CIDR")]
    subnets: Vec<String>,
    /// 유동 IP를 알리지 않는다.
    #[arg(long)]
    no_floating_ips: bool,
    /// 부하 분산 주소를 알리지 않는다.
    #[arg(long)]
    no_load_balancers: bool,
    /// 받을 접두사(여러 번). 0.0.0.0/0은 기본 경로 하나만 뜻한다.
    #[arg(long, value_name = "CIDR")]
    accept: Vec<String>,
}

/// `--neighbor`로 받은 이웃들에 저장된 것(`old`의 같은 주소·AS)의 설명과, 비밀번호를 지정하지 않았으면 그것도 잇는다.
pub(crate) fn with_kept(neighbors: &[Value], old: &Value) -> Vec<Value> {
    let mut neighbors = neighbors.to_vec();
    for n in &mut neighbors {
        let was = arr(&old["neighbors"])
            .into_iter()
            .find(|o| o["address"] == n["address"] && o["asn"] == n["asn"]);
        let keep = n["keep_password"] == true;
        if let Some(m) = n.as_object_mut() {
            m.remove("keep_password");
            for key in ["password", "description"] {
                let hidden = was.as_ref().and_then(|w| w.get(key));
                if let Some(v) = hidden.filter(|_| keep || key == "description") {
                    m.insert(key.into(), v.clone());
                }
            }
        }
    }
    neighbors
}

/// `--neighbor`를 `BgpNeighbor` 꼴로. 비밀번호는 명령줄에 남지 않게 환경 변수나 파일에서만 읽는다. 지정하지 않으면
/// `keep_password`를 두어 보낼 때 저장된 것을 잇는다.
pub(crate) fn parse_neighbor(s: &str) -> Result<Value, String> {
    let mut parts = s.split(',');
    let mut n = json!({ "address": parts.next().unwrap_or_default(), "keep_password": true });
    for part in parts {
        let (k, v) = part
            .split_once('=')
            .ok_or_else(|| format!("expected KEY=VALUE, got {part:?}"))?;
        let password = match k {
            "asn" => {
                n["asn"] = json!(v.parse::<u32>().map_err(|e| format!("asn {v:?}: {e}"))?);
                continue;
            }
            "bfd" => {
                n["bfd"] = json!(match v {
                    "on" => true,
                    "off" => false,
                    _ => return Err(format!("bfd is on or off, not {v:?}")),
                });
                continue;
            }
            "password-env" => std::env::var(v).map_err(|e| format!("{v}: {e}"))?,
            "password-file" => std::fs::read_to_string(v)
                .map_err(|e| format!("{v}: {e}"))?
                .trim_end_matches(['\r', '\n'])
                .to_string(),
            "password" if v == "none" => String::new(),
            "password" => {
                return Err("give the password with password-env or password-file".into());
            }
            _ => return Err(format!("unknown key {k:?}")),
        };
        n["keep_password"] = json!(false);
        if !password.is_empty() {
            n["password"] = json!(password);
        }
    }
    if n["asn"].is_null() {
        return Err("asn=N is required".into());
    }
    Ok(n)
}

impl BgpSetArgs {
    /// `RouterBgp` 꼴. `old`는 지금 설정(비밀번호는 가려져 있고, 그대로 보내면 서버가 저장한 것을 둔다)
    fn bgp(&self, old: &Value) -> Value {
        json!({
            "asn": self.asn,
            "neighbors": with_kept(&self.neighbors, old),
            "advertise": {
                "floating_ips": !self.no_floating_ips,
                "load_balancers": !self.no_load_balancers,
                "subnets": self.subnets,
            },
            "accept": self.accept,
        })
    }
}

const SESSION_HEADERS: &[&str] = &[
    "NEIGHBOR", "AS", "BFD", "PASSWORD", "STATE", "SINCE", "RECEIVED", "SENT",
];

/// `router bgp show`의 사람용 출력
fn print_bgp(
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
    r: &Value,
) -> anyhow::Result<()> {
    let bgp = &r["spec"]["bgp"];
    if bgp.is_null() {
        writeln!(out, "router {}: BGP is off", cell(&r["name"]))?;
        return Ok(());
    }
    let state = &r["bgp_state"];
    let node = match state["node"].as_str() {
        Some("") => "-".into(),
        Some(n) => n.to_string(),
        None => "no gateway node has reported yet".into(),
    };
    writeln!(out, "router {}: AS {}", cell(&r["name"]), cell(&bgp["asn"]))?;
    writeln!(out, "gateway node: {node}")?;
    if let Some(e) = state["error"].as_str() {
        writeln!(err, "warning: {e}")?;
    }
    let sessions = arr(&state["sessions"]);
    let rows: Vec<Vec<String>> = arr(&bgp["neighbors"])
        .iter()
        .map(|n| {
            let s = sessions.iter().find(|s| s["neighbor"] == n["address"]);
            let of = |k: &str| s.map_or("-".into(), |s| cell(&s[k]));
            vec![
                cell(&n["address"]),
                cell(&n["asn"]),
                if n["bfd"] == false { "off" } else { "on" }.into(),
                if n["password"].is_string() {
                    "set"
                } else {
                    "-"
                }
                .into(),
                match s.map(|s| s["established"] == true) {
                    Some(true) => "established",
                    Some(false) => "down",
                    None => "-",
                }
                .into(),
                s.and_then(|s| s["since"].as_i64())
                    .map_or("-".into(), crate::cli::unix_time),
                of("received"),
                of("sent"),
            ]
        })
        .collect();
    table(out, SESSION_HEADERS, &rows)?;
    for (what, list) in [
        ("advertised", &r["advertised"]),
        ("accepted", &bgp["accept"]),
    ] {
        let list: Vec<String> = arr(list).iter().map(cell).collect();
        let list = if list.is_empty() {
            "-".into()
        } else {
            list.join(", ")
        };
        writeln!(out, "{what}: {list}")?;
    }
    Ok(())
}

#[derive(Subcommand)]
pub(crate) enum PolicyCmd {
    /// 정책을 추가한다(조건 하나 이상과 동작 하나).
    Add(PolicyAddArgs),
    /// 우선순위로 정책을 제거한다.
    Remove { router: String, priority: u16 },
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("action").required(true).args(["reroute", "drop", "allow"])))]
pub(crate) struct PolicyAddArgs {
    router: String,
    /// 1-32767, 클수록 먼저
    #[arg(long)]
    priority: u16,
    /// 이 인터페이스 네트워크에서 들어온 트래픽만 적용
    #[arg(long = "from", value_name = "NET")]
    from_network: Option<String>,
    #[arg(long, value_name = "CIDR")]
    source: Option<String>,
    #[arg(long, value_name = "CIDR")]
    destination: Option<String>,
    #[arg(long, value_parser = ["tcp", "udp", "icmp"])]
    protocol: Option<String>,
    /// 목적지 포트 `A` 또는 `A-B`(tcp·udp)
    #[arg(long, value_name = "A[-B]")]
    ports: Option<String>,
    /// 이 다음 홉(연결된 서브넷 내의 주소)으로 경로를 변경한다.
    #[arg(long, value_name = "IP")]
    reroute: Option<String>,
    /// 폐기한다.
    #[arg(long)]
    drop: bool,
    /// 일반 경로로 보낸다.
    #[arg(long)]
    allow: bool,
    #[arg(long)]
    description: Option<String>,
}

impl PolicyAddArgs {
    /// `RouterPolicy` 꼴(검증은 서버가 한다)
    fn policy(&self) -> Value {
        let action = match &self.reroute {
            Some(hop) => json!({ "type": "reroute", "nexthop": hop }),
            None if self.drop => json!({ "type": "drop" }),
            None => json!({ "type": "allow" }),
        };
        let mut p = json!({ "priority": self.priority, "action": action });
        for (key, v) in [
            ("from_network", &self.from_network),
            ("source", &self.source),
            ("destination", &self.destination),
            ("protocol", &self.protocol),
            ("ports", &self.ports),
            ("description", &self.description),
        ] {
            if let Some(v) = v {
                p[key] = json!(v);
            }
        }
        p
    }
}

#[derive(Subcommand)]
pub(crate) enum InterfaceCmd {
    Add { router: String, network: String },
    Remove { router: String, network: String },
}

#[derive(Subcommand)]
pub(crate) enum RouteCmd {
    Add {
        router: String,
        destination: String,
        nexthop: String,
    },
    Remove {
        router: String,
        destination: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ExternalCmd {
    /// 외부 게이트웨이를 설정한다. 같은 네트워크에 ip를 지정하지 않으면 현재 주소를 유지한다.
    Set {
        router: String,
        #[arg(value_name = "NET[,ip=A[+B]][,snat=on|off]", value_parser = parse_external)]
        external: Value,
    },
    /// 외부 게이트웨이를 제거한다.
    Clear { router: String },
}

#[derive(Subcommand)]
pub(crate) enum FipCmd {
    List,
    Get {
        fip: String,
    },
    /// 공급자 네트워크에서 유동 IP를 할당받는다(주소는 없으면 유동 IP 풀에서).
    Create {
        #[arg(long)]
        network: String,
        #[arg(long = "ip")]
        address: Option<String>,
        /// 이름(없으면 주소의 점을 -로 변환한 이름)
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        folder: Option<String>,
        /// 즉시 연결할 VM NIC `VM[:NIC]`(NIC는 순번 0부터나 MAC, 없으면 0)
        #[arg(long, value_name = "VM[:NIC]")]
        attach: Option<String>,
    },
    /// 유동 IP를 VM NIC에 연결한다(NIC의 네트워크가 외부 네트워크로 나가는 라우터의 인터페이스여야 한다).
    Attach {
        fip: String,
        #[arg(value_name = "VM[:NIC]")]
        target: String,
    },
    Detach {
        fip: String,
    },
    Delete {
        fip: String,
    },
}

/// `node sdn NODE …`
#[derive(Args)]
pub(crate) struct NodeSdnArgs {
    pub(crate) node: String,
    /// physnet NAME을 이 노드의 Linux 브리지 BRIDGE에 연결한다(여러 번).
    #[arg(long = "physnet", value_name = "NAME=BRIDGE")]
    physnets: Vec<String>,
    /// physnet을 제거한다(여러 번).
    #[arg(long = "no-physnet", value_name = "NAME")]
    no_physnets: Vec<String>,
    /// 게이트웨이 노드 후보로 지정(우선순위 1-1000, 클수록 먼저, 기본 100)
    #[arg(long, value_name = "PRIORITY", num_args = 0..=1, default_missing_value = "100",
        conflicts_with = "no_gateway")]
    gateway: Option<u16>,
    #[arg(long)]
    no_gateway: bool,
}

impl NodeSdnArgs {
    fn given(&self) -> bool {
        !self.physnets.is_empty()
            || !self.no_physnets.is_empty()
            || self.gateway.is_some()
            || self.no_gateway
    }
}

/// `NET[,ip=A[+B]][,snat=on|off]`의 `RouterExternal`(검증은 서버가 한다)
pub(crate) fn parse_external(s: &str) -> Result<Value, String> {
    let bad =
        |why: &str| format!("invalid external {s:?}: {why}; use NET[,ip=A[+B]][,snat=on|off]");
    let mut parts = s.split(',');
    let network = parts.next().unwrap_or_default();
    if network.is_empty() {
        return Err(bad("no network"));
    }
    let mut v = json!({ "network": network });
    for part in parts {
        match part.split_once('=').ok_or_else(|| bad("missing '='"))? {
            ("ip", ips) => v["ips"] = json!(ips.split('+').collect::<Vec<_>>()),
            ("snat", "on" | "true") => v["snat"] = json!(true),
            ("snat", "off" | "false") => v["snat"] = json!(false),
            ("snat", _) => return Err(bad("snat is on or off")),
            (k, _) => return Err(bad(&format!("unknown option {k:?}"))),
        }
    }
    Ok(v)
}

fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// 응답 헤더 `orbivisor-warning`을 알린다.
fn warn(err: &mut (dyn Write + Send), headers: &reqwest::header::HeaderMap) -> anyhow::Result<()> {
    if let Some(w) = headers
        .get("orbivisor-warning")
        .and_then(|v| v.to_str().ok())
    {
        writeln!(err, "warning: {w}")?;
    }
    Ok(())
}

const ROUTER_HEADERS: &[&str] = &["NAME", "EXTERNAL", "SNAT", "INTERFACES", "GATEWAY"];
const GATEWAY_HEADERS: &[&str] = &["NODE", "PRIORITY", "NODE-PRIORITY", "ACTIVE"];
const POLICY_HEADERS: &[&str] = &[
    "PRIORITY",
    "FROM",
    "SOURCE",
    "DESTINATION",
    "PROTOCOL",
    "ACTION",
];
const FIP_HEADERS: &[&str] = &["NAME", "ADDRESS", "NETWORK", "VM", "STATE"];

/// `router get`의 정책 한 줄
fn policy_row(p: &Value) -> Vec<String> {
    let or_any = |v: &Value| if v.is_null() { "-".into() } else { cell(v) };
    let protocol = match (p["protocol"].as_str(), p["ports"].as_str()) {
        (Some(proto), Some(ports)) => format!("{proto}/{ports}"),
        (Some(proto), None) => proto.to_string(),
        _ => "-".into(),
    };
    let action = match p["action"]["type"].as_str() {
        Some("reroute") => format!("reroute {}", cell(&p["action"]["nexthop"])),
        Some(a) => a.to_string(),
        None => "-".into(),
    };
    vec![
        cell(&p["priority"]),
        or_any(&p["from_network"]),
        or_any(&p["source"]),
        or_any(&p["destination"]),
        protocol,
        action,
    ]
}

fn router_row(r: &Value) -> Vec<String> {
    let s = &r["spec"];
    let ext = &s["external"];
    let interfaces: Vec<String> = arr(&s["interfaces"])
        .iter()
        .map(|i| cell(&i["network"]))
        .collect();
    vec![
        cell(&r["name"]),
        if ext.is_object() {
            let ips: Vec<String> = arr(&ext["ips"]).iter().map(cell).collect();
            format!("{} {}", cell(&ext["network"]), ips.join(","))
        } else {
            "-".into()
        },
        match ext.is_object() {
            false => "-".into(),
            true if ext["snat"] == false => "off".into(),
            true => "on".into(),
        },
        if interfaces.is_empty() {
            "-".into()
        } else {
            interfaces.join(",")
        },
        match (r["hosting"].as_str(), r["gateway_error"].as_str()) {
            (Some(h), _) => h.to_string(),
            (None, Some(_)) => "none".into(),
            (None, None) => "-".into(),
        },
    ]
}

/// `fip list`의 STATE 칸(`distributed n2`·`centralized`·`unrouted`·`unattached`)
fn fip_state(f: &Value) -> String {
    let s = &f["state"];
    match s["kind"].as_str() {
        Some("distributed") => format!("distributed {}", cell(&s["node"])),
        Some(k) => k.to_string(),
        None => "-".into(),
    }
}

fn fip_row(f: &Value) -> Vec<String> {
    let t = &f["spec"]["target"];
    vec![
        cell(&f["name"]),
        cell(&f["spec"]["address"]),
        cell(&f["spec"]["network"]),
        if t.is_object() {
            match f["vm_name"].as_str() {
                Some(n) => format!("{n}/{}", cell(&t["mac"])),
                None => format!("{}/{}", cell(&t["vm"]), cell(&t["mac"])),
            }
        } else {
            "-".into()
        },
        fip_state(f),
    ]
}

/// 라우터를 읽어 `change`로 스펙을 고치고 `PATCH`로 쓴다(바뀐 칸만, 리비전 확인).
async fn patch_router(
    client: &Client,
    router: &str,
    change: impl FnOnce(&Value) -> anyhow::Result<Value>,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = format!("/routers/{}", seg(router));
    let current = client.get(&format!("{path}?live=false")).await?;
    let body = change(&current["spec"])?;
    let r = client
        .request(Method::PATCH, &path)
        .header("if-match", cell(&current["revision"]))
        .json(&body);
    let (headers, _) = client.send_with_headers(r).await?;
    warn(err, &headers)
}

pub(crate) async fn router(
    client: &Client,
    cmd: RouterCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        RouterCmd::List => {
            let list = client.get("/routers").await?;
            if json_out {
                return Ok(print_json(out, &list["items"])?);
            }
            if let Some(e) = arr(&list["items"])
                .iter()
                .find_map(|r| r["live_error"].as_str().map(str::to_string))
            {
                writeln!(err, "warning: cannot read the gateway owners from OVN: {e}")?;
            }
            let rows: Vec<_> = arr(&list["items"]).iter().map(router_row).collect();
            table(out, ROUTER_HEADERS, &rows)?;
        }
        RouterCmd::Get { router } => {
            let r = client.get(&format!("/routers/{}", seg(&router))).await?;
            if json_out {
                return Ok(print_json(out, &r)?);
            }
            print_router(out, err, &r)?;
        }
        RouterCmd::Create {
            name,
            external,
            interfaces,
            description,
            folder,
        } => {
            let mut spec = json!({});
            if let Some(e) = external {
                spec["external"] = e;
            }
            if !interfaces.is_empty() {
                spec["interfaces"] = json!(
                    interfaces
                        .iter()
                        .map(|n| json!({ "network": n }))
                        .collect::<Vec<_>>()
                );
            }
            if let Some(d) = description {
                spec["description"] = json!(d);
            }
            if let Some(f) = &folder
                && let Some(id) = crate::access::resolve_folder(client, "network", f).await?
            {
                spec["folder"] = json!(id);
            }
            let r = client
                .request(Method::POST, "/routers")
                .json(&json!({ "name": name, "spec": spec }));
            let (headers, created) = client.send_with_headers(r).await?;
            warn(err, &headers)?;
            let ips: Vec<String> = arr(&created["spec"]["external"]["ips"])
                .iter()
                .map(cell)
                .collect();
            if ips.is_empty() {
                writeln!(out, "router {name} created")?;
            } else {
                writeln!(out, "router {name} created (external {})", ips.join(", "))?;
            }
        }
        RouterCmd::Delete { router } => {
            client.delete(&format!("/routers/{}", seg(&router))).await?;
            writeln!(out, "router {router} deleted")?;
        }
        RouterCmd::Detach { network } => {
            client
                .delete(&format!("/networks/{}/router", seg(&network)))
                .await?;
            writeln!(out, "network {network} detached from its router")?;
        }
        RouterCmd::Interface { cmd } => {
            let (router, network, add) = match cmd {
                InterfaceCmd::Add { router, network } => (router, network, true),
                InterfaceCmd::Remove { router, network } => (router, network, false),
            };
            patch_router(
                client,
                &router,
                |spec| {
                    let mut list = arr(&spec["interfaces"]);
                    let pos = list.iter().position(|i| i["network"] == network.as_str());
                    match (add, pos) {
                        (true, Some(_)) => bail!("{network} is already an interface of {router}"),
                        (true, None) => list.push(json!({ "network": network })),
                        (false, None) => bail!("{network} is not an interface of {router}"),
                        (false, Some(i)) => {
                            list.remove(i);
                        }
                    }
                    Ok(json!({ "interfaces": list }))
                },
                err,
            )
            .await?;
            let what = if add { "added to" } else { "removed from" };
            writeln!(out, "interface {network} {what} router {router}")?;
        }
        RouterCmd::Route { cmd } => {
            let (router, destination, nexthop) = match cmd {
                RouteCmd::Add {
                    router,
                    destination,
                    nexthop,
                } => (router, destination, Some(nexthop)),
                RouteCmd::Remove {
                    router,
                    destination,
                } => (router, destination, None),
            };
            let add = nexthop.is_some();
            patch_router(
                client,
                &router,
                |spec| {
                    let mut list = arr(&spec["routes"]);
                    let pos = list
                        .iter()
                        .position(|r| r["destination"] == destination.as_str());
                    match (nexthop, pos) {
                        (Some(_), Some(_)) => {
                            bail!("{router} already has a route to {destination}")
                        }
                        (Some(hop), None) => {
                            list.push(json!({ "destination": destination, "nexthop": hop }))
                        }
                        (None, None) => bail!("{router} has no route to {destination}"),
                        (None, Some(i)) => {
                            list.remove(i);
                        }
                    }
                    Ok(json!({ "routes": list }))
                },
                err,
            )
            .await?;
            let what = if add { "added to" } else { "removed from" };
            writeln!(out, "route {destination} {what} router {router}")?;
        }
        RouterCmd::Bgp { cmd } => match cmd {
            BgpCmd::Show { router } => {
                let r = client
                    .get(&format!("/routers/{}?live=false", seg(&router)))
                    .await?;
                if json_out {
                    print_json(out, &r)?;
                } else {
                    print_bgp(out, err, &r)?;
                }
            }
            BgpCmd::Set(a) => {
                let router = a.router.clone();
                patch_router(
                    client,
                    &router,
                    |spec| Ok(json!({ "bgp": a.bgp(&spec["bgp"]) })),
                    err,
                )
                .await?;
                writeln!(out, "router {router}: BGP set")?;
            }
            BgpCmd::Clear { router } => {
                patch_router(client, &router, |_| Ok(json!({ "bgp": null })), err).await?;
                writeln!(out, "router {router}: BGP is off")?;
            }
        },
        RouterCmd::Policy { cmd } => {
            let (router, priority, add) = match &cmd {
                PolicyCmd::Add(a) => (a.router.clone(), a.priority, Some(a.policy())),
                PolicyCmd::Remove { router, priority } => (router.clone(), *priority, None),
            };
            let adding = add.is_some();
            patch_router(
                client,
                &router,
                |spec| {
                    let mut list = arr(&spec["policies"]);
                    let pos = list.iter().position(|p| p["priority"] == priority);
                    match (add, pos) {
                        (Some(_), Some(_)) => {
                            bail!("{router} already has a policy with priority {priority}")
                        }
                        (Some(p), None) => list.push(p),
                        (None, None) => bail!("{router} has no policy with priority {priority}"),
                        (None, Some(i)) => {
                            list.remove(i);
                        }
                    }
                    Ok(json!({ "policies": list }))
                },
                err,
            )
            .await?;
            let what = if adding { "added to" } else { "removed from" };
            writeln!(out, "policy {priority} {what} router {router}")?;
        }
        RouterCmd::External { cmd } => {
            let (router, external) = match cmd {
                ExternalCmd::Set { router, external } => (router, external),
                ExternalCmd::Clear { router } => (router, Value::Null),
            };
            let cleared = external.is_null();
            let network = cell(&external["network"]);
            patch_router(
                client,
                &router,
                |_| Ok(json!({ "external": external })),
                err,
            )
            .await?;
            if cleared {
                writeln!(out, "router {router}: external gateway removed")?;
            } else {
                writeln!(out, "router {router}: external gateway {network}")?;
            }
        }
    }
    Ok(())
}

/// `router get`의 사람용 출력
fn print_router(
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
    r: &Value,
) -> anyhow::Result<()> {
    let s = &r["spec"];
    writeln!(out, "router {}", cell(&r["name"]))?;
    let interfaces: Vec<String> = arr(&s["interfaces"])
        .iter()
        .map(|i| cell(&i["network"]))
        .collect();
    writeln!(
        out,
        "interfaces: {}",
        if interfaces.is_empty() {
            "-".into()
        } else {
            interfaces.join(", ")
        }
    )?;
    let ext = &s["external"];
    if ext.is_object() {
        let ips: Vec<String> = arr(&ext["ips"]).iter().map(cell).collect();
        let snat = if ext["snat"] == false { "off" } else { "on" };
        writeln!(
            out,
            "external: {} {} (snat {snat})",
            cell(&ext["network"]),
            ips.join(", ")
        )?;
    } else {
        writeln!(out, "external: -")?;
    }
    for route in arr(&s["routes"]) {
        writeln!(
            out,
            "route: {} via {}",
            cell(&route["destination"]),
            cell(&route["nexthop"])
        )?;
    }
    let policies: Vec<Vec<String>> = arr(&s["policies"]).iter().map(policy_row).collect();
    if !policies.is_empty() {
        writeln!(out)?;
        table(out, POLICY_HEADERS, &policies)?;
        writeln!(out)?;
    }
    if let Some(e) = r["gateway_error"].as_str() {
        writeln!(err, "warning: {e}; the external gateway is off")?;
    }
    if let Some(e) = r["live_error"].as_str() {
        writeln!(err, "warning: cannot read the gateway owner from OVN: {e}")?;
    }
    let gateways: Vec<Vec<String>> = arr(&r["gateways"])
        .iter()
        .map(|g| {
            vec![
                cell(&g["node"]),
                cell(&g["priority"]),
                cell(&g["node_priority"]),
                if g["active"] == true { "yes" } else { "-" }.to_string(),
            ]
        })
        .collect();
    if !gateways.is_empty() {
        writeln!(out)?;
        table(out, GATEWAY_HEADERS, &gateways)?;
    }
    let upstream: Vec<String> = arr(&r["upstream_routes"]).iter().map(cell).collect();
    if !upstream.is_empty() {
        writeln!(out)?;
        writeln!(out, "routes the physical router needs (no NAT):")?;
        for u in upstream {
            writeln!(out, "  {u}")?;
        }
    }
    Ok(())
}

/// `VM[:NIC]`의 대상 `{vm, mac}`: NIC는 순번(0부터)이나 MAC, 없으면 0
async fn fip_target(client: &Client, s: &str) -> anyhow::Result<Value> {
    // VM 이름에는 `:`가 없다: 첫 `:` 뒤 전체가 NIC(MAC에도 `:`가 있다).
    let (vm, nic) = s.split_once(':').unwrap_or((s, "0"));
    let found = client.get(&format!("/vms/{}", seg(vm))).await?;
    pick_nic(&found, nic)
}

/// VM의 NIC(순번이나 MAC)를 `{vm, mac}`로
fn pick_nic(vm: &Value, nic: &str) -> anyhow::Result<Value> {
    let nics = arr(&vm["spec"]["nics"]);
    let found = match nic.parse::<usize>() {
        Ok(i) => nics.get(i),
        Err(_) => nics.iter().find(|n| {
            n["mac"]
                .as_str()
                .is_some_and(|m| m.eq_ignore_ascii_case(nic))
        }),
    };
    let found = found.with_context(|| format!("VM {} has no NIC {nic}", cell(&vm["name"])))?;
    Ok(json!({ "vm": vm["id"], "mac": found["mac"] }))
}

pub(crate) async fn fip(
    client: &Client,
    cmd: FipCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        FipCmd::List => {
            let list = client.get("/floating-ips").await?;
            if json_out {
                return Ok(print_json(out, &list["items"])?);
            }
            let rows: Vec<_> = arr(&list["items"]).iter().map(fip_row).collect();
            table(out, FIP_HEADERS, &rows)?;
        }
        FipCmd::Get { fip } => {
            let f = client.get(&format!("/floating-ips/{}", seg(&fip))).await?;
            if json_out {
                return Ok(print_json(out, &f)?);
            }
            table(out, FIP_HEADERS, &[fip_row(&f)])?;
            if let Some(reason) = f["state"]["reason"].as_str() {
                writeln!(out, "{}: {reason}", fip_state(&f))?;
            }
        }
        FipCmd::Create {
            network,
            address,
            name,
            description,
            folder,
            attach,
        } => {
            let mut spec = json!({ "network": network });
            if let Some(a) = address {
                spec["address"] = json!(a);
            }
            if let Some(d) = description {
                spec["description"] = json!(d);
            }
            if let Some(f) = &folder
                && let Some(id) = crate::access::resolve_folder(client, "network", f).await?
            {
                spec["folder"] = json!(id);
            }
            if let Some(t) = &attach {
                spec["target"] = fip_target(client, t).await?;
            }
            let mut body = json!({ "spec": spec });
            if let Some(n) = name {
                body["name"] = json!(n);
            }
            let created = client.post("/floating-ips", &body).await?;
            writeln!(
                out,
                "floating IP {} created ({})",
                cell(&created["name"]),
                cell(&created["spec"]["address"])
            )?;
        }
        FipCmd::Attach { fip, target } => {
            let target = fip_target(client, &target).await?;
            client
                .patch(
                    &format!("/floating-ips/{}", seg(&fip)),
                    &json!({ "target": target }),
                )
                .await?;
            writeln!(out, "floating IP {fip} attached")?;
        }
        FipCmd::Detach { fip } => {
            client
                .patch(
                    &format!("/floating-ips/{}", seg(&fip)),
                    &json!({ "target": null }),
                )
                .await?;
            writeln!(out, "floating IP {fip} detached")?;
        }
        FipCmd::Delete { fip } => {
            client
                .delete(&format!("/floating-ips/{}", seg(&fip)))
                .await?;
            writeln!(out, "floating IP {fip} deleted")?;
        }
    }
    Ok(())
}

/// 지금 `sdn`(없으면 빈 것)에 인자를 적용한 노드 SDN 설정(비면 `{}` — 서버가 지운다)
fn node_sdn_after(current: &Value, args: &NodeSdnArgs) -> anyhow::Result<Value> {
    let mut sdn = if current.is_object() {
        current.clone()
    } else {
        json!({})
    };
    let mut physnets = sdn["physnets"].as_object().cloned().unwrap_or_default();
    for p in &args.physnets {
        let (name, bridge) = p
            .split_once('=')
            .with_context(|| format!("invalid --physnet {p:?}; use NAME=BRIDGE"))?;
        physnets.insert(name.to_string(), json!(bridge));
    }
    for name in &args.no_physnets {
        if physnets.remove(name).is_none() {
            bail!("the node has no physnet {name}");
        }
    }
    let obj = sdn.as_object_mut().context("node sdn is not an object")?;
    if physnets.is_empty() {
        obj.remove("physnets");
    } else {
        obj.insert("physnets".into(), Value::Object(physnets));
    }
    if let Some(g) = args.gateway {
        obj.insert("gateway".into(), json!(g));
    }
    if args.no_gateway {
        obj.remove("gateway");
    }
    Ok(sdn)
}

/// 노드 SDN 설정과 상태 한 줄(`node get`·`node sdn`)
pub(crate) fn node_sdn_line(node: &Value) -> Option<String> {
    let spec = &node["spec"]["sdn"];
    let status = &node["status"]["sdn"];
    let physnets: Vec<String> = arr(&status["physnets"])
        .iter()
        .map(|p| {
            let state = if p["ready"] == true {
                "ready".to_string()
            } else {
                format!("not ready: {}", cell(&p["error"]))
            };
            format!("{}={} ({state})", cell(&p["name"]), cell(&p["bridge"]))
        })
        .collect();
    let physnets = if physnets.is_empty() {
        spec["physnets"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| format!("{k}={}", cell(v)))
            .collect()
    } else {
        physnets
    };
    if physnets.is_empty() && spec["gateway"].is_null() {
        return None;
    }
    Some(format!(
        "sdn: physnets {}; gateway {}",
        if physnets.is_empty() {
            "-".into()
        } else {
            physnets.join(", ")
        },
        match spec["gateway"].as_u64() {
            Some(p) => format!("priority {p}"),
            None => "no".into(),
        }
    ))
}

pub(crate) async fn node_sdn(
    client: &Client,
    args: &NodeSdnArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = format!("/nodes/{}", seg(&args.node));
    let mut node = client.get(&path).await?;
    // 읽은 뒤 status만 바뀌어도(에이전트가 SDN 상태를 쓴다) revision이 달라지므로 `revision_mismatch`면 다시 읽어 쓴다.
    let mut retries = SpecRetries::default();
    while args.given() {
        let current = node;
        let mut spec = current["spec"].clone();
        spec["sdn"] = node_sdn_after(&current["spec"]["sdn"], args)?;
        // GET은 빈 레이블을 빼므로 그대로 옮기면 `null`이다.
        let labels = current.get("labels").cloned().unwrap_or_else(|| json!({}));
        let req = client
            .request(Method::PUT, &path)
            .header("if-match", current["revision"].to_string())
            .json(&json!({ "spec": spec, "labels": labels }));
        match client.send_with_headers(req).await {
            Ok((headers, updated)) => {
                warn(err, &headers)?;
                node = updated;
                break;
            }
            Err(e) => match retries.next(&e.to_string()) {
                Some(delay) => {
                    tokio::time::sleep(delay).await;
                    node = client.get(&path).await?;
                }
                None => return Err(e),
            },
        }
    }
    if json_out {
        return Ok(print_json(out, &node["spec"]["sdn"])?);
    }
    writeln!(
        out,
        "node {}: {}",
        cell(&node["name"]),
        node_sdn_line(&node).unwrap_or_else(|| "sdn: no physnets, not a gateway".into())
    )?;
    Ok(())
}

/// `network topology`의 글: 라우터마다 바깥·인터페이스 네트워크와 그 VM·부하 분산기, 라우터 없는 네트워크는 뒤에
fn topology_lines(t: &Value) -> Vec<String> {
    let networks = arr(&t["networks"]);
    let vms = arr(&t["vms"]);
    let lbs = arr(&t["load_balancers"]);
    let fips = arr(&t["floating_ips"]);
    let net_name = |id: &Value| {
        networks
            .iter()
            .find(|n| n["id"] == *id || n["name"] == *id)
            .map_or_else(|| cell(id), |n| cell(&n["name"]))
    };
    let vm_name = |id: &Value| {
        vms.iter()
            .find(|v| v["id"] == *id)
            .map_or_else(|| cell(id), |v| cell(&v["name"]))
    };
    let network_lines = |n: &Value, indent: &str, out: &mut Vec<String>| {
        let cidrs: Vec<String> = arr(&n["cidrs"]).iter().map(cell).collect();
        let mut line = format!("{indent}network {} ({}", cell(&n["name"]), cell(&n["kind"]));
        if !cidrs.is_empty() {
            line.push_str(&format!(", {}", cidrs.join(" ")));
        }
        line.push(')');
        if let Some(m) = n["migration"].as_str() {
            line.push_str(&format!(" migrating: {m}"));
        }
        out.push(line);
        for l in lbs
            .iter()
            .filter(|l| net_name(&l["network"]) == cell(&n["name"]))
        {
            let members: Vec<String> = arr(&l["members"])
                .iter()
                .map(|m| {
                    let who = if m["vm"].is_null() {
                        cell(&m["ip"])
                    } else {
                        vm_name(&m["vm"])
                    };
                    format!("{who} {}", cell(&m["health"]))
                })
                .collect();
            let mut line = format!("{indent}  lb {} vip {}", cell(&l["name"]), cell(&l["vip"]));
            if let Some(e) = l["external_ip"].as_str() {
                line.push_str(&format!(" external {e}"));
            }
            if !members.is_empty() {
                line.push_str(&format!(" → {}", members.join(", ")));
            }
            out.push(line);
        }
        for v in &vms {
            for nic in arr(&v["nics"]) {
                if net_name(&nic["network"]) != cell(&n["name"]) {
                    continue;
                }
                let mut line = format!(
                    "{indent}  vm {} ({}) {}",
                    cell(&v["name"]),
                    cell(&v["power"]),
                    arr(&nic["ips"])
                        .iter()
                        .map(cell)
                        .collect::<Vec<_>>()
                        .join(",")
                );
                for f in fips.iter().filter(|f| f["vm"] == v["id"]) {
                    line.push_str(&format!(" fip {}", cell(&f["address"])));
                }
                out.push(line.trim_end().to_string());
            }
        }
    };
    let mut out = Vec::new();
    let mut routed = std::collections::BTreeSet::new();
    for r in arr(&t["routers"]) {
        let g = &r["gateway"];
        let mut line = format!("router {} (gateway {}", cell(&r["name"]), cell(&g["state"]));
        if let Some(node) = g["node"].as_str().filter(|n| !n.is_empty()) {
            line.push_str(&format!(" on {node}"));
        }
        line.push(')');
        if r["external"].is_object() {
            let ips: Vec<String> = arr(&r["external"]["ips"]).iter().map(cell).collect();
            line.push_str(&format!(
                " → {} {}",
                net_name(&r["external"]["network"]),
                ips.join(",")
            ));
        }
        out.push(line);
        for i in arr(&r["interfaces"]) {
            if let Some(n) = networks.iter().find(|n| n["id"] == i || n["name"] == i) {
                routed.insert(cell(&n["name"]));
                network_lines(n, "  ", &mut out);
            }
        }
    }
    for n in networks
        .iter()
        .filter(|n| !routed.contains(&cell(&n["name"])))
    {
        network_lines(n, "", &mut out);
    }
    let hidden = &t["hidden"];
    let parts: Vec<String> = [
        "networks",
        "routers",
        "load_balancers",
        "floating_ips",
        "vms",
    ]
    .iter()
    .filter_map(|k| {
        let n = hidden[*k].as_u64().unwrap_or(0);
        (n > 0).then(|| format!("{n} {}", k.replace('_', " ")))
    })
    .collect();
    if !parts.is_empty() {
        out.push(format!("not shown (no permission): {}", parts.join(", ")));
    }
    out
}

/// `network topology [--folder F]`
pub(crate) async fn topology(
    client: &Client,
    folder: Option<&str>,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let mut path = "/network-topology".to_string();
    if let Some(f) = folder
        && let Some(id) = crate::access::resolve_folder(client, "network", f).await?
    {
        path.push_str(&format!("?folder={id}"));
    }
    let t = client.get(&path).await?;
    if json_out {
        return Ok(print_json(out, &t)?);
    }
    for line in topology_lines(&t) {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(flatten)]
        args: NodeSdnArgs,
    }

    #[derive(Parser)]
    struct P {
        #[command(flatten)]
        args: PolicyAddArgs,
    }

    #[test]
    fn policy_flags_parse() {
        let parse = |argv: &[&str]| {
            let mut all = vec!["t", "r1"];
            all.extend_from_slice(argv);
            P::try_parse_from(all).map(|p| p.args.policy())
        };
        assert_eq!(
            parse(&[
                "--priority",
                "100",
                "--from",
                "t1",
                "--destination",
                "0.0.0.0/0",
                "--protocol",
                "tcp",
                "--ports",
                "80-443",
                "--reroute",
                "10.30.0.5",
            ])
            .unwrap(),
            json!({ "priority": 100, "from_network": "t1", "destination": "0.0.0.0/0",
                "protocol": "tcp", "ports": "80-443",
                "action": { "type": "reroute", "nexthop": "10.30.0.5" } })
        );
        assert_eq!(
            parse(&[
                "--priority",
                "5",
                "--source",
                "10.0.0.0/8",
                "--drop",
                "--description",
                "x"
            ])
            .unwrap(),
            json!({ "priority": 5, "source": "10.0.0.0/8", "action": { "type": "drop" }, "description": "x" })
        );
        assert_eq!(
            parse(&["--priority", "5", "--protocol", "icmp", "--allow"]).unwrap()["action"],
            json!({ "type": "allow" })
        );
        // 동작은 꼭 하나
        assert!(parse(&["--priority", "5", "--protocol", "tcp"]).is_err());
        assert!(parse(&["--priority", "5", "--drop", "--allow"]).is_err());
        assert!(parse(&["--priority", "5", "--protocol", "sctp", "--drop"]).is_err());
        assert_eq!(
            policy_row(&json!({ "priority": 5, "protocol": "tcp", "ports": "22",
                "action": { "type": "reroute", "nexthop": "10.0.0.9" } })),
            ["5", "-", "-", "-", "tcp/22", "reroute 10.0.0.9"]
        );
    }

    #[test]
    fn external_flags_parse() {
        assert_eq!(parse_external("ext").unwrap(), json!({ "network": "ext" }));
        assert_eq!(
            parse_external("ext,ip=203.0.113.5+2001:db8::5,snat=off").unwrap(),
            json!({ "network": "ext", "ips": ["203.0.113.5", "2001:db8::5"], "snat": false })
        );
        assert!(parse_external("ext,snat=maybe").is_err());
        assert!(parse_external("ext,foo=1").is_err());
        assert!(parse_external(",ip=1.2.3.4").is_err());
    }

    #[test]
    fn node_sdn_flags_change_only_what_is_given() {
        let parse = |argv: &[&str]| {
            let mut all = vec!["t", "n1"];
            all.extend_from_slice(argv);
            T::try_parse_from(all).unwrap().args
        };
        let now = json!({ "physnets": { "ext": "vmbr1" }, "gateway": 200 });
        assert_eq!(
            node_sdn_after(&now, &parse(&["--physnet", "dmz=vmbr2"])).unwrap(),
            json!({ "physnets": { "ext": "vmbr1", "dmz": "vmbr2" }, "gateway": 200 })
        );
        assert_eq!(
            node_sdn_after(&now, &parse(&["--no-physnet", "ext", "--no-gateway"])).unwrap(),
            json!({})
        );
        // `--gateway`만 주면 100
        assert_eq!(
            node_sdn_after(&Value::Null, &parse(&["--gateway"])).unwrap(),
            json!({ "gateway": 100 })
        );
        assert!(node_sdn_after(&now, &parse(&["--no-physnet", "lab"])).is_err());
        assert!(node_sdn_after(&now, &parse(&["--physnet", "ext"])).is_err());
        assert!(!parse(&[]).given());
    }

    /// 읽은 뒤 status만 바뀌어 PUT이 `revision_mismatch`면 다시 읽어 쓴다(에이전트가 SDN 상태를 쓰는 사이).
    #[tokio::test]
    async fn node_sdn_retries_a_revision_mismatch() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let (client, seen) = crate::fake_api::fake_api(move |_, _| {
            // GET, PUT(409), GET, PUT 차례다.
            match calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                1 => (
                    409,
                    json!({ "code": "revision_mismatch", "message": "node n1 changed" }),
                ),
                n => (
                    200,
                    json!({ "id": "id-1", "name": "n1", "revision": n,
                        "spec": { "sdn": { "gateway": 100 } } }),
                ),
            }
        })
        .await;
        let args = T::try_parse_from(["t", "n1", "--gateway"]).unwrap().args;
        let mut out = Vec::new();
        node_sdn(&client, &args, false, &mut out, &mut Vec::new())
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        let lines: Vec<_> = seen.iter().map(|s| s.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "GET /api/v1/nodes/n1 HTTP/1.1",
                "PUT /api/v1/nodes/n1 HTTP/1.1",
                "GET /api/v1/nodes/n1 HTTP/1.1",
                "PUT /api/v1/nodes/n1 HTTP/1.1",
            ]
        );
        // 다시 쓸 때는 새로 읽은 revision으로
        assert_eq!(seen[3].if_match.as_deref(), Some("2"));
    }

    #[test]
    fn nics_are_picked_by_index_or_mac() {
        let vm = json!({ "id": "v1", "name": "web", "spec": { "nics": [
            { "mac": "52:54:00:00:00:01" }, { "mac": "52:54:00:00:00:02" }
        ] } });
        assert_eq!(
            pick_nic(&vm, "1").unwrap(),
            json!({ "vm": "v1", "mac": "52:54:00:00:00:02" })
        );
        assert_eq!(
            pick_nic(&vm, "52:54:00:00:00:01").unwrap(),
            json!({ "vm": "v1", "mac": "52:54:00:00:00:01" })
        );
        assert!(pick_nic(&vm, "2").is_err());
    }

    #[test]
    fn rows_show_gateways_and_states() {
        let r = json!({ "name": "r1", "hosting": "n2", "spec": {
            "external": { "network": "ext", "ips": ["203.0.113.50"], "snat": false },
            "interfaces": [{ "network": "t1" }, { "network": "t2" }]
        } });
        assert_eq!(
            router_row(&r),
            ["r1", "ext 203.0.113.50", "off", "t1,t2", "n2"]
        );
        let lonely = json!({ "name": "r2", "gateway_error": "no gateway", "spec": {
            "external": { "network": "ext" }
        } });
        assert_eq!(router_row(&lonely), ["r2", "ext ", "on", "-", "none"]);
        let f = json!({ "name": "203-0-113-120", "vm_name": "web",
            "spec": { "network": "ext", "address": "203.0.113.120",
                      "target": { "vm": "v1", "mac": "52:54:00:00:00:01" } },
            "state": { "kind": "distributed", "node": "n1" } });
        assert_eq!(
            fip_row(&f),
            [
                "203-0-113-120",
                "203.0.113.120",
                "ext",
                "web/52:54:00:00:00:01",
                "distributed n1"
            ]
        );
        let line = node_sdn_line(&json!({
            "spec": { "sdn": { "physnets": { "ext": "vmbr1" }, "gateway": 100 } },
            "status": { "sdn": { "physnets": [{ "name": "ext", "bridge": "vmbr1", "ready": true }] } }
        }))
        .unwrap();
        assert_eq!(
            line,
            "sdn: physnets ext=vmbr1 (ready); gateway priority 100"
        );
        assert_eq!(node_sdn_line(&json!({ "spec": {}, "status": {} })), None);
    }

    #[test]
    fn topology_groups_networks_under_routers() {
        let t = json!({
            "networks": [
                { "id": "n1", "name": "t1", "kind": "sdn", "cidrs": ["10.10.0.0/24"] },
                { "id": "n2", "name": "lan", "kind": "bridge", "cidrs": [], "migration": "lan-to-t1" }
            ],
            "routers": [{ "id": "r1", "name": "r1", "interfaces": ["n1"],
                "external": { "network": "ext", "ips": ["203.0.113.5"] },
                "gateway": { "node": "n2", "state": "active" } }],
            "load_balancers": [{ "id": "l1", "name": "web", "network": "n1", "vip": "10.10.0.50",
                "members": [{ "vm": "v1", "ip": "10.10.0.11", "health": "online" }] }],
            "floating_ips": [{ "id": "f1", "address": "203.0.113.9", "network": "ext", "vm": "v1", "state": "distributed" }],
            "vms": [{ "id": "v1", "name": "web1", "power": "running",
                "nics": [{ "network": "n1", "ips": ["10.10.0.11"] }] }],
            "hidden": { "vms": 2 }
        });
        assert_eq!(
            topology_lines(&t),
            [
                "router r1 (gateway active on n2) → ext 203.0.113.5",
                "  network t1 (sdn, 10.10.0.0/24)",
                "    lb web vip 10.10.0.50 → web1 online",
                "    vm web1 (running) 10.10.0.11 fip 203.0.113.9",
                "network lan (bridge) migrating: lan-to-t1",
                "not shown (no permission): 2 vms",
            ]
        );
    }

    /// 비밀번호는 명령줄로 받지 않고, 지정하지 않은 이웃은 가려진 값을 그대로 보내 서버가 저장된 것을 잇게 한다.
    #[test]
    fn bgp_neighbors_keep_or_replace_their_password() {
        assert!(parse_neighbor("172.24.4.1").is_err());
        assert!(parse_neighbor("172.24.4.1,asn=65000,password=secret").is_err());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pw");
        std::fs::write(&file, "new secret\n").unwrap();
        let file = format!(
            "172.24.4.3,asn=65000,bfd=off,password-file={}",
            file.display()
        );
        let args = BgpSetArgs {
            router: "r1".into(),
            asn: 65010,
            neighbors: [
                "172.24.4.1,asn=65000",
                "172.24.4.2,asn=65000,password=none",
                &file,
            ]
            .map(|s| parse_neighbor(s).unwrap())
            .to_vec(),
            subnets: vec!["10.10.0.0/24".into()],
            no_floating_ips: true,
            no_load_balancers: false,
            accept: vec!["0.0.0.0/0".into()],
        };
        let old = json!({ "neighbors": [
            { "address": "172.24.4.1", "asn": 65000, "password": "***", "description": "tor1" },
            { "address": "172.24.4.2", "asn": 65000, "password": "***" },
        ]});
        assert_eq!(
            args.bgp(&old),
            json!({
                "asn": 65010,
                "neighbors": [
                    { "address": "172.24.4.1", "asn": 65000, "password": "***", "description": "tor1" },
                    { "address": "172.24.4.2", "asn": 65000 },
                    { "address": "172.24.4.3", "asn": 65000, "bfd": false, "password": "new secret" },
                ],
                "advertise": { "floating_ips": false, "load_balancers": true, "subnets": ["10.10.0.0/24"] },
                "accept": ["0.0.0.0/0"],
            })
        );
    }
}
