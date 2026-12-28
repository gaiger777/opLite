//! `orbivisorctl lb …`(계획 67 §7·§14): OVN 부하 분산기. VIP 네트워크는 라우터 인터페이스인 오버레이 SDN 네트워크이고,
//! 멤버는 VM NIC나 주소다. 바꾸는 명령은 부하 분산기를 읽어 고친 뒤 리비전 확인(`If-Match`)으로 `PATCH`한다.

use std::io::Write;

use anyhow::{Context, bail};
use clap::Subcommand;
use reqwest::Method;
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum LbCmd {
    List,
    /// 로드 밸런서와 리스너, 멤버 표(주소·포트·상태·경고)
    Get {
        lb: String,
    },
    /// 로드 밸런서를 생성한다(네트워크 폴더의 network.config, VIP 네트워크의 network.assign). 멤버는 `lb member add`로 추가한다.
    Create {
        name: String,
        /// VIP 네트워크(라우터 인터페이스인 오버레이 SDN 네트워크)
        #[arg(long)]
        network: String,
        /// VIP(IPv4). 없으면 서버가 해당 서브넷 풀에서 선택한다.
        #[arg(long)]
        vip: Option<String>,
        /// 외부 VIP `NET[,ip=A]`(VIP 네트워크 라우터의 외부 공급자 네트워크)
        #[arg(long, value_name = "NET[,ip=A]", value_parser = parse_external)]
        external: Option<Value>,
        /// 리스너 `tcp/80`·`udp/53`(여러 번, 하나 이상)
        #[arg(long = "listener", value_name = "PROTO/PORT", required = true, value_parser = parse_listener)]
        listeners: Vec<(String, u16)>,
        /// 같은 클라이언트를 이 시간(초) 동안 같은 멤버로 연결
        #[arg(long, value_name = "SECS")]
        affinity: Option<u32>,
        #[arg(long)]
        description: Option<String>,
        /// 배치할 네트워크 폴더(경로나 id)
        #[arg(long)]
        folder: Option<String>,
    },
    Delete {
        lb: String,
    },
    /// 리스너의 멤버(VM NIC `VM[:NIC]`나 주소 `IP`, 뒤에 `:PORT` — 없으면 리스너 포트)
    Member {
        #[command(subcommand)]
        cmd: MemberCmd,
    },
    /// 리스너의 상태 검사(OVN 서비스 모니터 — NIC 멤버만 검사한다)
    Health {
        #[command(subcommand)]
        cmd: HealthCmd,
    },
    /// 외부 VIP(라우터 외부 공급자 네트워크의 유동 IP 범위에서 할당)
    External {
        #[command(subcommand)]
        cmd: LbExternalCmd,
    },
    /// 자동 확장·축소: 멤버 VM의 부하가 높으면 선택한 멤버를 복제해 연결하고, 부하가 낮으면 그 복제만 분리하고 삭제한다. 상태는 `lb get`이 표시한다.
    Autoscale {
        #[command(subcommand)]
        cmd: AutoscaleCmd,
    },
    /// 프록시 VM으로 분산: 호스트·경로로 분산하는 HTTP 규칙을 사용할 수 있다. 상태는 `lb get`이 표시한다.
    Proxy {
        #[command(subcommand)]
        cmd: ProxyCmd,
    },
    /// 리스너의 HTTP 규칙(프록시를 활성화한 로드 밸런서만). 순서대로 확인해 처음 일치하는 규칙의 멤버로 보내며, 일치하는 규칙이 없으면
    /// 리스너의 멤버로 보낸다.
    Rule {
        #[command(subcommand)]
        cmd: RuleCmd,
    },
    /// 리스너의 TLS(프록시를 활성화한 로드 밸런서만): 인증서와 최소 버전, http를 https로 리디렉트
    Tls {
        #[command(subcommand)]
        cmd: TlsCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum TlsCmd {
    /// TLS로 수신한다. 지정하지 않은 값은 현재 값을 유지한다.
    Set {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
        /// 인증서(여러 번, 처음 것이 기본). `NAME`은 업로드한 인증서(`cert uploaded`), `acme:NAME`은 `install`이 load_balancer인 ACME
        /// 인증서. 지정하면 현재 목록 전체를 교체한다.
        #[arg(long = "cert", value_name = "NAME|acme:NAME")]
        certs: Vec<String>,
        /// 허용하는 최소 버전(기본 1.2)
        #[arg(long, value_name = "VERSION", value_parser = ["1.2", "1.3"])]
        min_version: Option<String>,
    },
    /// 암호화를 해제하지 않고 그대로 분산한다.
    Clear {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
    },
    /// 이 리스너의 모든 요청을 https로 리디렉트한다(308). 리스너에 멤버·규칙이 없어야 하고 tcp/443이 TLS로 수신해야 한다.
    Redirect {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
        /// 리디렉트하지 않는다.
        #[arg(long)]
        off: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum ProxyCmd {
    /// 활성화하거나 변경한다(지정하지 않은 값은 현재 값, 없으면 기본: 2대, 1 vCPU, 256 MiB). 프록시 폴더의 vm.create가 있어야 한다.
    Set {
        lb: String,
        /// 프록시 VM 수(2~4)
        #[arg(long, value_name = "N")]
        count: Option<u8>,
        /// 프록시 하나의 vCPU(1~8)
        #[arg(long, value_name = "N")]
        vcpus: Option<u16>,
        /// 프록시 하나의 메모리(MiB, 256~8192)
        #[arg(long, value_name = "MIB")]
        memory: Option<u32>,
        /// 프록시 VM을 둘 VM 폴더(경로나 id, `/`는 루트)
        #[arg(long)]
        folder: Option<String>,
    },
    /// 비활성화한다. 멤버로 직접 보내고 프록시 VM을 삭제한다. HTTP 규칙이 있으면 먼저 `lb rule clear`로 삭제한다.
    Clear { lb: String },
}

#[derive(Subcommand)]
pub(crate) enum RuleCmd {
    /// 규칙을 마지막에(또는 `--at` 위치에) 추가한다. TCP로 분산하던 리스너는 HTTP로 전환된다.
    Add {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
        /// 일치시킬 호스트(여러 번, `*.example.com`은 그 하위 모든 이름)
        #[arg(long = "host", value_name = "HOST", required_unless_present = "path")]
        hosts: Vec<String>,
        /// 일치시킬 경로와 그 하위 경로(`/api`)
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        /// 요청을 받을 멤버(여러 번). 없으면 503으로 응답한다.
        #[arg(long = "member", value_name = "VM[:NIC][@PORT]|IP[:PORT]")]
        members: Vec<String>,
        /// 추가할 위치(1부터)
        #[arg(long, value_name = "N")]
        at: Option<usize>,
    },
    /// 규칙 하나를 제거한다(번호는 `lb get`이 표시한다).
    Remove {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
        #[arg(value_name = "N")]
        rule: usize,
    },
    /// 규칙을 모두 삭제하고 리스너를 TCP로 되돌린다.
    Clear {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
    },
}

#[derive(Subcommand)]
pub(crate) enum AutoscaleCmd {
    /// 활성화하거나 변경한다(지정하지 않은 값은 현재 값, 없으면 기본: 최대 3대, CPU 90% 5분이면 확장, 50% 10분이면 축소).
    Set {
        lb: String,
        /// 복제할 VM(이 로드 밸런서의 멤버). 처음 활성화할 때는 필수이다.
        #[arg(long, value_name = "VM")]
        source: Option<String>,
        /// 복제 VM 최대 수(0~32). 현재 수보다 낮추면 하나씩 삭제한다.
        #[arg(long, value_name = "N")]
        max: Option<u8>,
        /// 평균 CPU가 이 % 이상이면 확장한다. `off`는 CPU를 확인하지 않는다.
        #[arg(long, value_name = "PERCENT|off", value_parser = parse_percent)]
        out_cpu: Option<Value>,
        /// 게스트 메모리 평균이 이 % 이상이면 확장한다(원본에 Orbivisor 게스트 에이전트가 있어야 한다). `off`는 확인하지 않는다.
        #[arg(long, value_name = "PERCENT|off", value_parser = parse_percent)]
        out_memory: Option<Value>,
        /// 확장하기까지 지속되어야 하는 시간(분)
        #[arg(long, value_name = "MIN")]
        out_minutes: Option<u8>,
        /// 활성화한 지표가 모두 이 % 이하이면 축소한다.
        #[arg(long, value_name = "PERCENT")]
        in_percent: Option<u8>,
        /// 축소하기까지 지속되어야 하는 시간(분)
        #[arg(long, value_name = "MIN")]
        in_minutes: Option<u8>,
        /// 일시 중지: 생성한 복제는 그대로 두고 확장하거나 축소하지 않는다.
        #[arg(long, conflicts_with = "resume")]
        pause: bool,
        /// 일시 중지한 자동 확장·축소를 재개한다.
        #[arg(long)]
        resume: bool,
    },
    /// 설정을 삭제한다. 생성한 복제는 일반 VM과 멤버로 남는다(삭제하려면 먼저 `set --max 0`).
    Clear { lb: String },
}

/// `90` 또는 `off`(null)
fn parse_percent(s: &str) -> Result<Value, String> {
    if s == "off" {
        return Ok(Value::Null);
    }
    let n: u8 = s
        .trim_end_matches('%')
        .parse()
        .map_err(|_| format!("invalid percent {s:?}: use 1-100 or off"))?;
    Ok(json!(n))
}

#[derive(Subcommand)]
pub(crate) enum MemberCmd {
    /// 멤버를 추가한다. VM NIC 멤버는 해당 VM의 vm.config가 있어야 한다.
    Add {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
        /// `VM[:NIC][@PORT]`(NIC는 순번 0부터나 MAC, 없으면 0)나 `IP[:PORT]`
        #[arg(value_name = "VM[:NIC][@PORT]|IP[:PORT]")]
        member: String,
    },
    Remove {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
        #[arg(value_name = "VM[:NIC][@PORT]|IP[:PORT]")]
        member: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum HealthCmd {
    /// 상태 검사를 활성화하거나 변경한다(지정하지 않은 값은 현재 값, 없으면 기본 5초·3초·2·3). `--off`는 비활성화한다.
    Set {
        lb: String,
        #[arg(value_name = "PROTO/PORT", value_parser = parse_listener)]
        listener: (String, u16),
        #[arg(long, value_name = "SECS")]
        interval: Option<u16>,
        #[arg(long, value_name = "SECS")]
        timeout: Option<u16>,
        #[arg(long, value_name = "N")]
        rise: Option<u8>,
        #[arg(long, value_name = "N")]
        fall: Option<u8>,
        /// 연결만 확인하지 않고 이 경로를 GET해 2xx·3xx인지 확인한다(프록시를 활성화한 로드 밸런서만). `off`는 연결만 확인한다.
        #[arg(long, value_name = "PATH|off")]
        http_path: Option<String>,
        #[arg(long, conflicts_with_all = ["interval", "timeout", "rise", "fall", "http_path"])]
        off: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum LbExternalCmd {
    /// 외부 VIP를 설정한다(ip가 없으면 서버가 선택한다).
    Set {
        lb: String,
        #[arg(value_name = "NET[,ip=A]", value_parser = parse_external)]
        external: Value,
    },
    Clear {
        lb: String,
    },
}

/// `tcp/80`의 (프로토콜, 포트)
pub(crate) fn parse_listener(s: &str) -> Result<(String, u16), String> {
    let bad = || format!("invalid listener {s:?}: use tcp/PORT or udp/PORT");
    let (proto, port) = s.split_once('/').ok_or_else(bad)?;
    let proto = proto.to_ascii_lowercase();
    if proto != "tcp" && proto != "udp" {
        return Err(bad());
    }
    let port: u16 = port.parse().map_err(|_| bad())?;
    if port == 0 {
        return Err(bad());
    }
    Ok((proto, port))
}

/// `NET[,ip=A]`의 `LbExternal`
pub(crate) fn parse_external(s: &str) -> Result<Value, String> {
    let bad = |why: &str| format!("invalid external {s:?}: {why}; use NET[,ip=A]");
    let mut parts = s.split(',');
    let network = parts.next().unwrap_or_default();
    if network.is_empty() {
        return Err(bad("no network"));
    }
    let mut v = json!({ "network": network });
    for part in parts {
        match part.split_once('=').ok_or_else(|| bad("missing '='"))? {
            ("ip", ip) => v["ip"] = json!(ip),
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
    if let Some(w) = crate::client::warning_header(headers) {
        writeln!(err, "warning: {w}")?;
    }
    Ok(())
}

const LB_HEADERS: &[&str] = &["NAME", "NETWORK", "VIP", "EXTERNAL", "LISTENERS", "MEMBERS"];
const MEMBER_HEADERS: &[&str] = &["LISTENER", "MEMBER", "ADDRESS", "PORT", "HEALTH", "WARNING"];

/// VIP 상태(`ready`가 아니면 그 까닭과 함께)
fn state_text(s: &Value) -> Option<String> {
    match s["state"].as_str()? {
        "ready" => None,
        other => Some(match s["reason"].as_str() {
            Some(r) => format!("{other}: {r}"),
            None => other.to_string(),
        }),
    }
}

fn listener_names(spec: &Value) -> Vec<String> {
    arr(&spec["listeners"])
        .iter()
        .map(|l| format!("{}/{}", cell(&l["protocol"]), cell(&l["port"])))
        .collect()
}

fn lb_row(l: &Value) -> Vec<String> {
    let s = &l["spec"];
    let members = arr(&l["members"]);
    let up = members.iter().filter(|m| m["health"] == "online").count();
    let checked = members
        .iter()
        .filter(|m| m["health"] != "unchecked")
        .count();
    let mut vip = cell(&s["vip"]);
    if state_text(&l["vip_state"]).is_some() {
        vip.push_str(" (unrouted)");
    }
    vec![
        cell(&l["name"]),
        cell(&s["network"]),
        vip,
        if s["external"].is_object() {
            format!(
                "{} {}",
                cell(&s["external"]["network"]),
                cell(&s["external"]["ip"])
            )
        } else {
            "-".into()
        },
        listener_names(s).join(","),
        if checked == 0 {
            members.len().to_string()
        } else {
            format!("{} ({up}/{checked} up)", members.len())
        },
    ]
}

fn member_row(m: &Value, proxied: bool) -> Vec<String> {
    let who = match (m["vm_name"].as_str(), m["vm"].as_str()) {
        (Some(n), _) => format!("{n}/{}", cell(&m["mac"])),
        (None, Some(id)) => format!("{id}/{}", cell(&m["mac"])),
        _ => "address".into(),
    };
    let mut health = match m["health"].as_str() {
        // 프록시의 검사 결과는 아직 여기까지 오지 않는다.
        Some("unchecked") if proxied => "by proxy".into(),
        _ => cell(&m["health"]),
    };
    if let Some(r) = m["reason"].as_str() {
        health.push_str(&format!(" ({r})"));
    }
    let mut listener = cell(&m["listener"]);
    if let Some(n) = m["rule"].as_u64() {
        listener.push_str(&format!(" rule {n}"));
    }
    vec![
        listener,
        who,
        cell(&m["ip"]),
        cell(&m["port"]),
        health,
        cell(&m["warning"]),
    ]
}

/// `lb get`의 사람용 출력
fn print_lb(
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
    l: &Value,
) -> anyhow::Result<()> {
    let s = &l["spec"];
    writeln!(out, "load balancer {}", cell(&l["name"]))?;
    writeln!(out, "vip: {} on {}", cell(&s["vip"]), cell(&s["network"]))?;
    if let Some(t) = state_text(&l["vip_state"]) {
        writeln!(err, "warning: the VIP is {t}")?;
    }
    if s["external"].is_object() {
        writeln!(
            out,
            "external: {} on {}",
            cell(&s["external"]["ip"]),
            cell(&s["external"]["network"])
        )?;
        if let Some(t) = l.get("external_state").and_then(state_text) {
            writeln!(err, "warning: the external VIP is {t}")?;
        }
    }
    if let Some(a) = s["affinity_secs"].as_u64() {
        writeln!(out, "affinity: {a}s")?;
    }
    for li in arr(&s["listeners"]) {
        let h = &li["health"];
        let health = if h.is_object() {
            let path = h["http_path"].as_str().map(|p| format!(" GET {p}"));
            format!(
                "health{} every {}s, timeout {}s, rise {}, fall {}",
                path.unwrap_or_default(),
                cell(&h["interval_secs"]),
                cell(&h["timeout_secs"]),
                cell(&h["rise"]),
                cell(&h["fall"])
            )
        } else {
            "no health check".into()
        };
        writeln!(
            out,
            "listener {}/{}: {} members, {}{health}",
            cell(&li["protocol"]),
            cell(&li["port"]),
            arr(&li["members"]).len(),
            match (&li["http"], &li["tls"]) {
                (Value::Object(_), Value::Object(_)) => "HTTPS, ",
                (Value::Object(h), _) if h.get("redirect_https") == Some(&json!(true)) => {
                    "HTTP to https, "
                }
                (Value::Object(_), _) => "HTTP, ",
                (_, Value::Object(_)) => "TLS, ",
                _ => "",
            }
        )?;
        let name = format!("{}/{}", cell(&li["protocol"]), cell(&li["port"]));
        for c in arr(&l["certificates"]) {
            if c["listener"] != name.as_str() {
                continue;
            }
            let who = c["name"].as_str().unwrap_or("(hidden)");
            let until = crate::cert::when(&c["not_after"]);
            writeln!(
                out,
                "  certificate {who}: {}, until {until}",
                cell(&c["state"])
            )?;
        }
        for (i, r) in arr(&li["http"]["rules"]).iter().enumerate() {
            let hosts: Vec<String> = arr(&r["hosts"]).iter().map(cell).collect();
            let mut when = Vec::new();
            if !hosts.is_empty() {
                when.push(format!("host {}", hosts.join(",")));
            }
            if let Some(p) = r["path_prefix"].as_str() {
                when.push(format!("path {p}"));
            }
            writeln!(
                out,
                "  rule {}: {}, {} members",
                i + 1,
                when.join(" and "),
                arr(&r["members"]).len()
            )?;
        }
    }
    print_autoscale(out, l)?;
    print_proxy(out, l)?;
    if let Some(e) = l["live_error"].as_str() {
        writeln!(err, "warning: cannot read member health from OVN: {e}")?;
    }
    let serving = l["status"]["proxy"]["serving"] == true;
    let checked: Vec<Value> = (arr(&s["listeners"]).iter())
        .filter(|l| l["health"].is_object())
        .map(|l| json!(format!("{}/{}", cell(&l["protocol"]), cell(&l["port"]))))
        .collect();
    let rows: Vec<_> = (arr(&l["members"]).iter())
        .map(|m| member_row(m, serving && checked.contains(&m["listener"])))
        .collect();
    if !rows.is_empty() {
        writeln!(out)?;
        table(out, MEMBER_HEADERS, &rows)?;
    }
    Ok(())
}

/// 지금 설정 `v`에 `path`의 값을 넣는다(`None`은 그대로, `null`은 뺀다).
fn put(v: &mut Value, path: [&str; 2], value: Option<Value>) {
    let Some(value) = value else { return };
    let [outer, key] = path;
    let target = if outer.is_empty() { v } else { &mut v[outer] };
    if value.is_null() {
        if let Some(o) = target.as_object_mut() {
            o.remove(key);
        }
    } else {
        target[key] = value;
    }
}

/// `lb get`의 자동 확장 부분
fn print_autoscale(out: &mut (dyn Write + Send), l: &Value) -> anyhow::Result<()> {
    let a = &l["spec"]["autoscale"];
    if !a.is_object() {
        return Ok(());
    }
    let name = arr(&l["members"])
        .iter()
        .find(|m| m["vm"] == a["source"])
        .and_then(|m| m["vm_name"].as_str().map(str::to_string));
    let metric = |k: &str, label: &str| {
        a["scale_out"][k]
            .as_u64()
            .map(|p| format!("{label} >= {p}%"))
    };
    let high: Vec<String> = [
        metric("cpu_percent", "CPU"),
        metric("memory_percent", "memory"),
    ]
    .into_iter()
    .flatten()
    .collect();
    writeln!(
        out,
        "autoscale: {}, source {}, up to {} clones, out at {} for {}m, in at <= {}% for {}m",
        if a["enabled"] == false {
            "paused"
        } else {
            "on"
        },
        name.unwrap_or_else(|| cell(&a["source"])),
        cell(&a["max_clones"]),
        high.join(" or "),
        cell(&a["scale_out"]["minutes"]),
        cell(&a["scale_in"]["percent"]),
        cell(&a["scale_in"]["minutes"]),
    )?;
    let state = &l["status"]["autoscale"];
    for c in arr(&state["clones"]) {
        let why = c["reason"].as_str().map(|r| format!(" ({r})"));
        writeln!(
            out,
            "clone {}: {}{}",
            cell(&c["name"]),
            cell(&c["phase"]),
            why.unwrap_or_default()
        )?;
    }
    if let Some(e) = state["last_error"].as_str() {
        writeln!(out, "autoscale last error: {e}")?;
    }
    Ok(())
}

/// `lb get`의 프록시 부분
fn print_proxy(out: &mut (dyn Write + Send), l: &Value) -> anyhow::Result<()> {
    let p = &l["spec"]["proxy"];
    let state = &l["status"]["proxy"];
    if p.is_object() {
        writeln!(
            out,
            "proxy: {} x {} vCPU, {} MiB, {}",
            cell(&p["count"]),
            cell(&p["vcpus"]),
            cell(&p["memory_mib"]),
            if state["serving"] == true {
                "serving the VIP"
            } else {
                "starting (the VIP still goes straight to the members)"
            }
        )?;
    }
    for v in arr(&state["vms"]) {
        writeln!(out, "proxy VM {}: {}", cell(&v["vm"]), cell(&v["phase"]))?;
    }
    if let Some(e) = state["last_error"].as_str() {
        writeln!(out, "proxy last error: {e}")?;
    }
    Ok(())
}

/// 부하 분산기를 읽어 `change`(지금 스펙 → `PATCH` 본문)로 고쳐 쓴다(리비전 확인).
async fn patch_lb(
    client: &Client,
    lb: &str,
    change: impl FnOnce(&Value) -> anyhow::Result<Value>,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = format!("/load-balancers/{}", seg(lb));
    let current = client.get(&format!("{path}?live=false")).await?;
    let body = change(&current["spec"])?;
    let r = client
        .request(Method::PATCH, &path)
        .header("if-match", cell(&current["revision"]))
        .json(&body);
    let (headers, _) = client.send_with_headers(r).await?;
    warn(err, &headers)
}

/// 리스너 목록에서 (프로토콜, 포트)의 순번
fn listener_index(
    listeners: &[Value],
    lb: &str,
    (proto, port): &(String, u16),
) -> anyhow::Result<usize> {
    listeners
        .iter()
        .position(|l| l["protocol"] == proto.as_str() && l["port"] == *port)
        .with_context(|| format!("load balancer {lb} has no listener {proto}/{port}"))
}

/// 멤버 인자를 스펙의 멤버로: 주소(`IP[:PORT]`)면 그대로, 아니면 `VM[:NIC][@PORT]`의 VM을 읽어 NIC MAC을 찾는다.
async fn member_value(client: &Client, s: &str, default_port: u16) -> anyhow::Result<Value> {
    if let Some((ip, port)) = parse_address_member(s)? {
        return Ok(json!({ "ip": ip, "port": port.unwrap_or(default_port) }));
    }
    let (target, port) = match s.rsplit_once('@') {
        Some((t, p)) => (
            t,
            p.parse::<u16>()
                .with_context(|| format!("invalid member port in {s:?}"))?,
        ),
        None => (s, default_port),
    };
    let (vm, nic) = target.split_once(':').unwrap_or((target, "0"));
    let found = client.get(&format!("/vms/{}", seg(vm))).await?;
    let nics = arr(&found["spec"]["nics"]);
    let picked = match nic.parse::<usize>() {
        Ok(i) => nics.get(i),
        Err(_) => nics.iter().find(|n| {
            n["mac"]
                .as_str()
                .is_some_and(|m| m.eq_ignore_ascii_case(nic))
        }),
    }
    .with_context(|| format!("VM {vm} has no NIC {nic}"))?;
    Ok(json!({ "vm": found["id"], "mac": picked["mac"], "port": port }))
}

/// `IP[:PORT]`(IPv4)면 (주소, 포트)
fn parse_address_member(s: &str) -> anyhow::Result<Option<(std::net::Ipv4Addr, Option<u16>)>> {
    let (ip, port) = s.split_once(':').unwrap_or((s, ""));
    let Ok(ip) = ip.parse::<std::net::Ipv4Addr>() else {
        return Ok(None);
    };
    let port = if port.is_empty() {
        None
    } else {
        Some(
            port.parse::<u16>()
                .with_context(|| format!("invalid member port in {s:?}"))?,
        )
    };
    Ok(Some((ip, port)))
}

/// 같은 멤버인지(VM NIC는 vm·mac, 주소는 ip — 포트도 같아야)
fn same_member(a: &Value, b: &Value) -> bool {
    a["vm"] == b["vm"] && a["mac"] == b["mac"] && a["ip"] == b["ip"] && a["port"] == b["port"]
}

pub(crate) async fn lb(
    client: &Client,
    cmd: LbCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        LbCmd::List => {
            let list = client.get("/load-balancers").await?;
            if json_out {
                return Ok(print_json(out, &list["items"])?);
            }
            if let Some(e) = arr(&list["items"])
                .iter()
                .find_map(|l| l["live_error"].as_str().map(str::to_string))
            {
                writeln!(err, "warning: cannot read member health from OVN: {e}")?;
            }
            let rows: Vec<_> = arr(&list["items"]).iter().map(lb_row).collect();
            table(out, LB_HEADERS, &rows)?;
        }
        LbCmd::Get { lb } => {
            let l = client.get(&format!("/load-balancers/{}", seg(&lb))).await?;
            if json_out {
                return Ok(print_json(out, &l)?);
            }
            print_lb(out, err, &l)?;
        }
        LbCmd::Create {
            name,
            network,
            vip,
            external,
            listeners,
            affinity,
            description,
            folder,
        } => {
            let mut spec = json!({
                "network": network,
                "listeners": listeners
                    .iter()
                    .map(|(p, port)| json!({ "protocol": p, "port": port }))
                    .collect::<Vec<_>>(),
            });
            if let Some(v) = vip {
                spec["vip"] = json!(v);
            }
            if let Some(e) = external {
                spec["external"] = e;
            }
            if let Some(a) = affinity {
                spec["affinity_secs"] = json!(a);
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
                .request(Method::POST, "/load-balancers")
                .json(&json!({ "name": name, "spec": spec }));
            let (headers, created) = client.send_with_headers(r).await?;
            warn(err, &headers)?;
            let mut what = format!("vip {}", cell(&created["spec"]["vip"]));
            if let Some(ip) = created["spec"]["external"]["ip"].as_str() {
                what.push_str(&format!(", external {ip}"));
            }
            writeln!(out, "load balancer {name} created ({what})")?;
        }
        LbCmd::Delete { lb } => {
            client
                .delete(&format!("/load-balancers/{}", seg(&lb)))
                .await?;
            writeln!(out, "load balancer {lb} deleted")?;
        }
        LbCmd::Autoscale {
            cmd: AutoscaleCmd::Clear { lb },
        } => {
            patch_lb(client, &lb, |_| Ok(json!({ "autoscale": null })), err).await?;
            writeln!(
                out,
                "autoscale of load balancer {lb} cleared; its clones were kept"
            )?;
        }
        LbCmd::Autoscale {
            cmd:
                AutoscaleCmd::Set {
                    lb,
                    source,
                    max,
                    out_cpu,
                    out_memory,
                    out_minutes,
                    in_percent,
                    in_minutes,
                    pause,
                    resume,
                },
        } => {
            let source = match source {
                Some(vm) => Some(client.get(&format!("/vms/{}", seg(&vm))).await?["id"].clone()),
                None => None,
            };
            patch_lb(
                client,
                &lb,
                |spec| {
                    let mut a = match &spec["autoscale"] {
                        Value::Object(_) => spec["autoscale"].clone(),
                        _ => json!({ "enabled": true, "max_clones": 3,
                            "scale_out": { "cpu_percent": 90, "minutes": 5 },
                            "scale_in": { "percent": 50, "minutes": 10 } }),
                    };
                    put(&mut a, ["", "source"], source);
                    if a["source"].is_null() {
                        bail!("give --source VM (a member of {lb}) to turn autoscale on");
                    }
                    put(&mut a, ["", "max_clones"], max.map(Value::from));
                    put(
                        &mut a,
                        ["", "enabled"],
                        (pause || resume).then_some(json!(resume)),
                    );
                    put(&mut a, ["scale_out", "cpu_percent"], out_cpu);
                    put(&mut a, ["scale_out", "memory_percent"], out_memory);
                    put(
                        &mut a,
                        ["scale_out", "minutes"],
                        out_minutes.map(Value::from),
                    );
                    put(&mut a, ["scale_in", "percent"], in_percent.map(Value::from));
                    put(&mut a, ["scale_in", "minutes"], in_minutes.map(Value::from));
                    Ok(json!({ "autoscale": a }))
                },
                err,
            )
            .await?;
            writeln!(out, "autoscale of load balancer {lb} saved")?;
        }
        LbCmd::Member { cmd } => {
            let (lb, listener, member, add) = match cmd {
                MemberCmd::Add {
                    lb,
                    listener,
                    member,
                } => (lb, listener, member, true),
                MemberCmd::Remove {
                    lb,
                    listener,
                    member,
                } => (lb, listener, member, false),
            };
            let value = member_value(client, &member, listener.1).await?;
            patch_lb(
                client,
                &lb,
                |spec| {
                    let mut listeners = arr(&spec["listeners"]);
                    let i = listener_index(&listeners, &lb, &listener)?;
                    let mut members = arr(&listeners[i]["members"]);
                    let pos = members.iter().position(|m| same_member(m, &value));
                    match (add, pos) {
                        (true, Some(_)) => bail!(
                            "{member} is already a member of {}/{}",
                            listener.0,
                            listener.1
                        ),
                        (true, None) => members.push(value.clone()),
                        (false, None) => {
                            bail!("{member} is not a member of {}/{}", listener.0, listener.1)
                        }
                        (false, Some(p)) => {
                            members.remove(p);
                        }
                    }
                    listeners[i]["members"] = Value::Array(members);
                    Ok(json!({ "listeners": listeners }))
                },
                err,
            )
            .await?;
            let what = if add { "added to" } else { "removed from" };
            writeln!(
                out,
                "member {member} {what} load balancer {lb} {}/{}",
                listener.0, listener.1
            )?;
        }
        LbCmd::Health {
            cmd:
                HealthCmd::Set {
                    lb,
                    listener,
                    interval,
                    timeout,
                    rise,
                    fall,
                    http_path,
                    off,
                },
        } => {
            patch_lb(
                client,
                &lb,
                |spec| {
                    let mut listeners = arr(&spec["listeners"]);
                    let i = listener_index(&listeners, &lb, &listener)?;
                    if off {
                        if let Some(o) = listeners[i].as_object_mut() {
                            o.remove("health");
                        }
                    } else {
                        let now = &listeners[i]["health"];
                        let pick = |v: Option<u64>, key: &str, default: u64| {
                            v.or_else(|| now[key].as_u64()).unwrap_or(default)
                        };
                        let mut health = json!({
                            "interval_secs": pick(interval.map(u64::from), "interval_secs", 5),
                            "timeout_secs": pick(timeout.map(u64::from), "timeout_secs", 3),
                            "rise": pick(rise.map(u64::from), "rise", 2),
                            "fall": pick(fall.map(u64::from), "fall", 3),
                        });
                        let path = match http_path.as_deref() {
                            Some("off") => Value::Null,
                            Some(p) => json!(p),
                            None => now["http_path"].clone(),
                        };
                        if !path.is_null() {
                            health["http_path"] = path;
                        }
                        listeners[i]["health"] = health;
                    }
                    Ok(json!({ "listeners": listeners }))
                },
                err,
            )
            .await?;
            let state = if off { "off" } else { "on" };
            writeln!(
                out,
                "load balancer {lb} {}/{}: health check {state}",
                listener.0, listener.1
            )?;
        }
        LbCmd::Proxy {
            cmd: ProxyCmd::Clear { lb },
        } => {
            patch_lb(client, &lb, |_| Ok(json!({ "proxy": null })), err).await?;
            writeln!(
                out,
                "load balancer {lb}: proxy off, its proxy VMs are being deleted"
            )?;
        }
        LbCmd::Proxy {
            cmd:
                ProxyCmd::Set {
                    lb,
                    count,
                    vcpus,
                    memory,
                    folder,
                },
        } => {
            let folder = match &folder {
                Some(f) => Some(json!(crate::access::resolve_folder(client, "vm", f).await?)),
                None => None,
            };
            patch_lb(
                client,
                &lb,
                |spec| {
                    let mut p = match &spec["proxy"] {
                        Value::Object(_) => spec["proxy"].clone(),
                        _ => json!({}),
                    };
                    put(&mut p, ["", "count"], count.map(Value::from));
                    put(&mut p, ["", "vcpus"], vcpus.map(Value::from));
                    put(&mut p, ["", "memory_mib"], memory.map(Value::from));
                    put(&mut p, ["", "folder"], folder);
                    Ok(json!({ "proxy": p }))
                },
                err,
            )
            .await?;
            writeln!(out, "proxy of load balancer {lb} saved")?;
        }
        LbCmd::Rule { cmd } => {
            let (lb, listener) = match &cmd {
                RuleCmd::Add { lb, listener, .. }
                | RuleCmd::Remove { lb, listener, .. }
                | RuleCmd::Clear { lb, listener } => (lb.clone(), listener.clone()),
            };
            let mut found = Vec::new();
            if let RuleCmd::Add { members, .. } = &cmd {
                for m in members {
                    found.push(member_value(client, m, listener.1).await?);
                }
            }
            let what = match &cmd {
                RuleCmd::Add { .. } => "HTTP rule added".to_string(),
                RuleCmd::Remove { rule, .. } => format!("HTTP rule {rule} removed"),
                RuleCmd::Clear { .. } => "HTTP rules cleared, back to TCP".to_string(),
            };
            patch_lb(
                client,
                &lb,
                |spec| {
                    let mut listeners = arr(&spec["listeners"]);
                    let i = listener_index(&listeners, &lb, &listener)?;
                    let mut rules = arr(&listeners[i]["http"]["rules"]);
                    match cmd {
                        RuleCmd::Add {
                            hosts, path, at, ..
                        } => {
                            let mut rule = json!({ "members": found });
                            if !hosts.is_empty() {
                                rule["hosts"] = json!(hosts);
                            }
                            if let Some(p) = path {
                                rule["path_prefix"] = json!(p);
                            }
                            let at = at.unwrap_or(rules.len() + 1);
                            if !(1..=rules.len() + 1).contains(&at) {
                                bail!("--at must be 1-{}", rules.len() + 1);
                            }
                            rules.insert(at - 1, rule);
                        }
                        RuleCmd::Remove { rule, .. } => {
                            if !(1..=rules.len()).contains(&rule) {
                                bail!("{}/{} has no rule {rule}", listener.0, listener.1);
                            }
                            rules.remove(rule - 1);
                        }
                        RuleCmd::Clear { .. } => {
                            if let Some(o) = listeners[i].as_object_mut() {
                                o.remove("http");
                            }
                            return Ok(json!({ "listeners": listeners }));
                        }
                    }
                    if !listeners[i]["http"].is_object() {
                        listeners[i]["http"] = json!({});
                    }
                    listeners[i]["http"]["rules"] = json!(rules);
                    Ok(json!({ "listeners": listeners }))
                },
                err,
            )
            .await?;
            writeln!(
                out,
                "load balancer {lb} {}/{}: {what}",
                listener.0, listener.1
            )?;
        }
        LbCmd::Tls { cmd } => {
            let (lb, listener) = match &cmd {
                TlsCmd::Set { lb, listener, .. }
                | TlsCmd::Clear { lb, listener }
                | TlsCmd::Redirect { lb, listener, .. } => (lb.clone(), listener.clone()),
            };
            let mut found = Vec::new();
            if let TlsCmd::Set { certs, .. } = &cmd {
                for c in certs {
                    let (kind, path, name) = match c.strip_prefix("acme:") {
                        Some(name) => ("acme", "certificates", name),
                        None => ("uploaded", "tls-certificates", c.as_str()),
                    };
                    let got = client.get(&format!("/{path}/{}", seg(name))).await?;
                    found.push(json!({ kind: got["id"] }));
                }
            }
            let what = match &cmd {
                TlsCmd::Set { .. } => "TLS saved",
                TlsCmd::Clear { .. } => "TLS off",
                TlsCmd::Redirect { off: false, .. } => "sends every request to https",
                TlsCmd::Redirect { off: true, .. } => "no longer sends requests to https",
            };
            patch_lb(
                client,
                &lb,
                |spec| {
                    let mut listeners = arr(&spec["listeners"]);
                    let i = listener_index(&listeners, &lb, &listener)?;
                    let l = &mut listeners[i];
                    match cmd {
                        TlsCmd::Set { min_version, .. } => {
                            if !l["tls"].is_object() {
                                if found.is_empty() {
                                    bail!("give at least one --cert");
                                }
                                l["tls"] = json!({});
                            }
                            let certs = (!found.is_empty()).then(|| json!(found));
                            put(l, ["tls", "certificates"], certs);
                            put(l, ["tls", "min_version"], min_version.map(Value::from));
                        }
                        TlsCmd::Clear { .. } => put(l, ["", "tls"], Some(Value::Null)),
                        TlsCmd::Redirect { off: true, .. } => {
                            if l["http"].is_object() {
                                put(l, ["http", "redirect_https"], Some(Value::Null));
                            }
                        }
                        TlsCmd::Redirect { .. } => {
                            if !l["http"].is_object() {
                                l["http"] = json!({});
                            }
                            l["http"]["redirect_https"] = json!(true);
                        }
                    }
                    Ok(json!({ "listeners": listeners }))
                },
                err,
            )
            .await?;
            writeln!(
                out,
                "load balancer {lb} {}/{}: {what}",
                listener.0, listener.1
            )?;
        }
        LbCmd::External { cmd } => {
            let (lb, external) = match cmd {
                LbExternalCmd::Set { lb, external } => (lb, external),
                LbExternalCmd::Clear { lb } => (lb, Value::Null),
            };
            let cleared = external.is_null();
            patch_lb(client, &lb, |_| Ok(json!({ "external": external })), err).await?;
            if cleared {
                writeln!(out, "load balancer {lb}: external VIP removed")?;
            } else {
                let l = client
                    .get(&format!("/load-balancers/{}?live=false", seg(&lb)))
                    .await?;
                writeln!(
                    out,
                    "load balancer {lb}: external VIP {} on {}",
                    cell(&l["spec"]["external"]["ip"]),
                    cell(&l["spec"]["external"]["network"])
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::fake_api;

    #[test]
    fn listeners_and_externals_parse() {
        assert_eq!(parse_listener("TCP/80").unwrap(), ("tcp".into(), 80));
        assert!(parse_listener("sctp/80").is_err());
        assert!(parse_listener("tcp/0").is_err());
        assert!(parse_listener("80").is_err());
        assert_eq!(
            parse_external("ext,ip=203.0.113.130").unwrap(),
            json!({ "network": "ext", "ip": "203.0.113.130" })
        );
        assert!(parse_external("ext,foo=1").is_err());
        assert_eq!(
            parse_address_member("10.0.0.9:8080").unwrap(),
            Some(("10.0.0.9".parse().unwrap(), Some(8080)))
        );
        assert_eq!(parse_address_member("web:1").unwrap(), None);
    }

    #[test]
    fn rows_show_health_and_reasons() {
        let l = json!({ "name": "web-lb", "spec": {
            "network": "t1", "vip": "10.10.0.50",
            "external": { "network": "ext", "ip": "203.0.113.130" },
            "listeners": [{ "protocol": "tcp", "port": 80 }] },
            "vip_state": { "state": "ready" },
            "members": [
                { "listener": "tcp/80", "vm": "v1", "vm_name": "web1", "mac": "52:54:00:00:00:01",
                  "ip": "10.10.0.11", "port": 80, "health": "online" },
                { "listener": "tcp/80", "ip": "10.10.0.12", "port": 80, "health": "missing",
                  "reason": "VM gone", "warning": "blocked by groups" }
            ] });
        assert_eq!(
            lb_row(&l),
            [
                "web-lb",
                "t1",
                "10.10.0.50",
                "ext 203.0.113.130",
                "tcp/80",
                "2 (1/2 up)"
            ]
        );
        assert_eq!(
            member_row(&arr(&l["members"])[1], false),
            [
                "tcp/80",
                "address",
                "10.10.0.12",
                "80",
                "missing (VM gone)",
                "blocked by groups"
            ]
        );
    }

    #[tokio::test]
    async fn create_and_member_add_send_the_spec() {
        let (client, seen) = fake_api(|method, path| match (method, path) {
            ("GET", "/api/v1/vms/web1") => (
                200,
                json!({ "id": "v1", "name": "web1", "spec": { "nics": [{ "mac": "52:54:00:00:00:01" }] } }),
            ),
            ("GET", "/api/v1/load-balancers/web-lb?live=false") => (
                200,
                json!({ "name": "web-lb", "revision": 7, "spec": { "network": "t1",
                    "listeners": [{ "protocol": "tcp", "port": 80 }] } }),
            ),
            ("POST", "/api/v1/load-balancers") => (
                201,
                json!({ "name": "web-lb", "spec": { "vip": "10.10.0.50" } }),
            ),
            _ => (200, json!({})),
        })
        .await;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        lb(
            &client,
            LbCmd::Create {
                name: "web-lb".into(),
                network: "t1".into(),
                vip: None,
                external: None,
                listeners: vec![("tcp".into(), 80)],
                affinity: Some(60),
                description: None,
                folder: None,
            },
            false,
            &mut out,
            &mut err,
        )
        .await
        .unwrap();
        lb(
            &client,
            LbCmd::Member {
                cmd: MemberCmd::Add {
                    lb: "web-lb".into(),
                    listener: ("tcp".into(), 80),
                    member: "web1@8080".into(),
                },
            },
            false,
            &mut out,
            &mut err,
        )
        .await
        .unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen[0].body,
            json!({ "name": "web-lb", "spec": { "network": "t1", "affinity_secs": 60,
                "listeners": [{ "protocol": "tcp", "port": 80 }] } })
        );
        let patch = seen.iter().find(|s| s.line.starts_with("PATCH")).unwrap();
        assert_eq!(patch.if_match.as_deref(), Some("7"));
        assert_eq!(
            patch.body,
            json!({ "listeners": [{ "protocol": "tcp", "port": 80, "members": [
                { "vm": "v1", "mac": "52:54:00:00:00:01", "port": 8080 }] }] })
        );
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("load balancer web-lb created (vip 10.10.0.50)"),
            "{text}"
        );
    }

    /// 프록시 설정과 규칙은 지금 스펙에 더해 보내고, 건강 검사를 바꿔도 경로가 남는다.
    #[tokio::test]
    async fn proxy_and_rules_keep_the_rest_of_the_spec() {
        let (client, seen) = fake_api(|method, path| match (method, path) {
            ("GET", "/api/v1/load-balancers/front?live=false") => (
                200,
                json!({ "name": "front", "revision": 7, "spec": { "network": "t1",
                    "proxy": { "count": 2, "vcpus": 1, "memory_mib": 256 },
                    "listeners": [{ "protocol": "tcp", "port": 80,
                        "health": { "interval_secs": 5, "timeout_secs": 3, "rise": 2, "fall": 3, "http_path": "/ok" },
                        "http": { "rules": [{ "hosts": ["a.test"] }] } }] } }),
            ),
            _ => (200, json!({})),
        })
        .await;
        let listener = || ("tcp".to_string(), 80);
        let front = || "front".to_string();
        let cmds = [
            LbCmd::Proxy {
                cmd: ProxyCmd::Set {
                    lb: front(),
                    count: Some(3),
                    vcpus: None,
                    memory: None,
                    folder: None,
                },
            },
            LbCmd::Rule {
                cmd: RuleCmd::Add {
                    lb: front(),
                    listener: listener(),
                    hosts: vec![],
                    path: Some("/api".into()),
                    members: vec!["10.0.0.9:8080".into()],
                    at: Some(1),
                },
            },
            LbCmd::Rule {
                cmd: RuleCmd::Clear {
                    lb: front(),
                    listener: listener(),
                },
            },
            LbCmd::Health {
                cmd: HealthCmd::Set {
                    lb: front(),
                    listener: listener(),
                    interval: Some(9),
                    timeout: None,
                    rise: None,
                    fall: None,
                    http_path: None,
                    off: false,
                },
            },
        ];
        let (mut out, mut err) = (Vec::new(), Vec::new());
        for cmd in cmds {
            lb(&client, cmd, false, &mut out, &mut err).await.unwrap();
        }
        let seen = seen.lock().unwrap().clone();
        let sent: Vec<&Value> = (seen.iter())
            .filter(|s| s.line.starts_with("PATCH"))
            .map(|s| &s.body)
            .collect();
        assert_eq!(
            sent[0],
            &json!({ "proxy": { "count": 3, "vcpus": 1, "memory_mib": 256 } })
        );
        assert_eq!(
            sent[1]["listeners"][0]["http"]["rules"],
            json!([
                { "path_prefix": "/api", "members": [{ "ip": "10.0.0.9", "port": 8080 }] },
                { "hosts": ["a.test"] }
            ])
        );
        assert_eq!(sent[2]["listeners"][0].get("http"), None);
        assert_eq!(sent[2]["listeners"][0]["health"]["http_path"], "/ok");
        let health = &sent[3]["listeners"][0]["health"];
        assert_eq!(
            (&health["interval_secs"], &health["http_path"]),
            (&json!(9), &json!("/ok"))
        );
    }

    /// 이름을 id로 바꿔 보내고, 규칙을 더해도 다른 HTTP 칸이 남는다.
    #[tokio::test]
    async fn tls_sends_certificate_ids_and_keeps_the_rest() {
        let (client, seen) = fake_api(|method, path| match (method, path) {
            ("GET", "/api/v1/tls-certificates/web") => (200, json!({ "id": "c1" })),
            ("GET", "/api/v1/certificates/pub") => (200, json!({ "id": "c2" })),
            ("GET", "/api/v1/load-balancers/front?live=false") => (
                200,
                json!({ "name": "front", "revision": 7, "spec": { "network": "t1", "proxy": {},
                    "listeners": [{ "protocol": "tcp", "port": 443,
                        "tls": { "certificates": [{ "uploaded": "c0" }], "min_version": "1.2" },
                        "http": { "rules": [], "redirect_https": true } }] } }),
            ),
            _ => (200, json!({})),
        })
        .await;
        let listener = || ("tcp".to_string(), 443);
        let front = || "front".to_string();
        let set = |certs: &[&str], min_version: Option<&str>| LbCmd::Tls {
            cmd: TlsCmd::Set {
                lb: front(),
                listener: listener(),
                certs: certs.iter().map(|c| c.to_string()).collect(),
                min_version: min_version.map(Into::into),
            },
        };
        let cmds = [
            set(&["web", "acme:pub"], None),
            set(&[], Some("1.3")),
            LbCmd::Tls {
                cmd: TlsCmd::Clear {
                    lb: front(),
                    listener: listener(),
                },
            },
            LbCmd::Tls {
                cmd: TlsCmd::Redirect {
                    lb: front(),
                    listener: listener(),
                    off: true,
                },
            },
            LbCmd::Rule {
                cmd: RuleCmd::Add {
                    lb: front(),
                    listener: listener(),
                    hosts: vec![],
                    path: Some("/api".into()),
                    members: vec![],
                    at: None,
                },
            },
        ];
        let (mut out, mut err) = (Vec::new(), Vec::new());
        for cmd in cmds {
            lb(&client, cmd, false, &mut out, &mut err).await.unwrap();
        }
        let seen = seen.lock().unwrap().clone();
        let sent: Vec<&Value> = (seen.iter())
            .filter(|s| s.line.starts_with("PATCH"))
            .map(|s| &s.body["listeners"][0])
            .collect();
        assert_eq!(
            sent[0]["tls"],
            json!({ "certificates": [{ "uploaded": "c1" }, { "acme": "c2" }], "min_version": "1.2" })
        );
        assert_eq!(
            sent[1]["tls"],
            json!({ "certificates": [{ "uploaded": "c0" }], "min_version": "1.3" })
        );
        assert_eq!(sent[2].get("tls"), None);
        assert_eq!(sent[3]["http"], json!({ "rules": [] }));
        assert_eq!(sent[4]["http"]["redirect_https"], true);
    }
}
