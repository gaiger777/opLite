//! 복구 지점 찾기와 복구 시험(계획 108 설계 §2.2·§3.5): `backup recovery-points`, `backup check`, `backup restore
//! --isolated`(켜 두는 시험), `recovery-check list|get|cancel|cleanup|delete|promote`.
//!
//! 응답은 `Value`로 읽는다(새 서버가 더한 칸은 지나친다). `--wait-done`은 시험이 끝날 때까지 다시 읽으며 시도의 단계가
//! 바뀔 때마다 stderr에 한 줄(`web-20261128-030000: waiting (guest agent)`)을 쓰고, 끝에 결과 한 줄을 쓴다.

use std::io::Write;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand, ValueEnum};
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::cli::{print_list, unix_time};
use crate::client::{BACKUP_WAIT, Client, seg};
use crate::output::{cell, json as print_json, table};

/// 시험을 기다리며 다시 읽는 간격
const POLL_EVERY: Duration = Duration::from_secs(3);
/// `--check`의 기본·최대 후보 수(설계 §2.2)
const DEFAULT_COUNT: usize = 3;
const MAX_COUNT: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum WaitFor {
    /// 실행이 `--settle` 동안 지속됨
    Running,
    /// 추가로 게스트 에이전트가 응답함
    Agent,
    /// 게스트 에이전트가 응답하고 게스트의 앱 상태 검사가 모두 통과함(검사가 없으면 에이전트까지)
    App,
    /// 추가로 게스트가 전역 주소를 보고함
    Ip,
}

impl WaitFor {
    fn api(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Agent => "agent",
            Self::App => "app",
            Self::Ip => "ip",
        }
    }
}

/// 복구 테스트의 설정(`backup check`·`backup recovery-points --check`)
#[derive(Debug, Default, Clone, PartialEq, Eq, Args)]
pub(crate) struct CheckArgs {
    /// 테스트 VM 디스크를 저장할 풀
    #[arg(long)]
    pub pool: Option<String>,
    /// 테스트 VM을 복원할 노드(이름이나 id)
    #[arg(long)]
    pub node: Option<String>,
    /// 원본 네트워크 → 선택한 격리 네트워크(여러 번). 지정하지 않은 원본 네트워크는 버블 네트워크(SDN, 외부와 차단됨)를 생성한다.
    #[arg(long = "network", value_name = "SOURCE=ISOLATED", value_parser = crate::vmware::parse_pair)]
    pub networks: Vec<(String, String)>,
    /// 대기 조건(기본: 게스트 에이전트 채널이 있으면 agent, 없으면 running)
    #[arg(long, value_enum)]
    pub wait: Option<WaitFor>,
    /// 시작한 뒤 최대 대기 시간(예: 15m, 60~3600초)
    #[arg(long, value_name = "DURATION", value_parser = crate::alerts::parse_secs)]
    pub timeout: Option<u32>,
    /// 실행이 이 시간 동안 지속되어야 통과(예: 60s, 0~600초)
    #[arg(long, value_name = "DURATION", value_parser = crate::alerts::parse_secs)]
    pub settle: Option<u32>,
    /// `--network` 대상이 외부와 연결되어도(브리지·공급자·라우터) 진행한다(테스트 VM은 운영 주소·이름으로 실행된다).
    #[arg(long)]
    pub allow_routed_networks: bool,
    /// 테스트가 완료될 때까지 기다린다(시도의 단계가 바뀔 때마다 stderr에 한 줄, 마지막에 결과). 통과하지 못하면 종료 코드 1.
    #[arg(long)]
    pub wait_done: bool,
}

impl CheckArgs {
    /// `POST /recovery-checks` 본문. 주지 않은 칸은 보내지 않는다.
    pub(crate) fn body(&self, backups: &[String], keep: bool) -> anyhow::Result<Value> {
        let Some(pool) = &self.pool else {
            anyhow::bail!("give --pool: the storage pool for the test VM's disks");
        };
        let mut body = json!({ "backups": backups, "pool": pool });
        if let Some(n) = &self.node {
            body["node"] = json!(n);
        }
        if !self.networks.is_empty() {
            let map: Map<String, Value> = self
                .networks
                .iter()
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect();
            body["networks"] = Value::Object(map);
        }
        if let Some(w) = self.wait {
            body["wait"] = json!(w.api());
        }
        if let Some(t) = self.timeout {
            body["timeout_secs"] = json!(t);
        }
        if let Some(s) = self.settle {
            body["settle_secs"] = json!(s);
        }
        if keep {
            body["keep"] = json!(true);
        }
        if self.allow_routed_networks {
            body["allow_routed_networks"] = json!(true);
        }
        Ok(body)
    }
}

#[derive(Subcommand)]
pub(crate) enum RecoveryCheckCmd {
    /// `NAME STATE CANDIDATES PASSED STARTED TOOK`(최신순)
    List,
    /// 테스트 하나: 요약 줄과 시도마다 백업·단계·결과·VM·게스트·사유(`-o json`이면 리소스 그대로)
    Get { check: String },
    /// 실행 중인 테스트를 중지하고 현재 시도를 정리한다(실행 상태로 유지한 테스트면 VM·버블 네트워크를 정리한다). 최종 상태는 `cancelled`.
    Cancel { check: String },
    /// 실행 상태로 유지한(격리 복원) 테스트의 VM·버블 네트워크를 삭제한다. 최종 상태는 `passed`(결과는 이미 백업에 있다).
    Cleanup { check: String },
    /// 완료되었고 남은 VM·버블 네트워크가 없는 테스트 기록을 삭제한다.
    Delete { check: String },
    /// 실행 상태로 유지한 VM을 운영으로 전환한다: VM을 정지하고 NIC를 원본 네트워크(또는 `--network`의 대상)로 되돌리고 테스트 라벨과
    /// 버블 네트워크를 제거한다. VM은 꺼진 상태로 남는다(같은 주소의 원본이 아직 실행 중일 수 있다 — 확인한 뒤 시작한다).
    /// 이름은 테스트 VM 이름 그대로이다.
    Promote {
        check: String,
        /// 원본 네트워크 → 운영으로 전환한 VM을 연결할 네트워크(여러 번)
        #[arg(long = "network", value_name = "SOURCE=TARGET", value_parser = crate::vmware::parse_pair)]
        networks: Vec<(String, String)>,
        /// 운영 전환이 완료될 때까지 기다린다.
        #[arg(long)]
        wait_done: bool,
    },
}

pub(crate) async fn recovery_check(
    client: &Client,
    cmd: RecoveryCheckCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |c: &str| format!("/recovery-checks/{}", seg(c));
    match cmd {
        RecoveryCheckCmd::List => {
            let list = client.get("/recovery-checks").await?;
            print_list(out, json_out, &list, CHECK_HEADERS, check_row)?;
        }
        RecoveryCheckCmd::Get { check } => {
            let c = client.get(&path(&check)).await?;
            if json_out {
                print_json(out, &c)?;
            } else {
                print_check(out, &c)?;
            }
        }
        RecoveryCheckCmd::Cancel { check } => {
            let c = client
                .post(&format!("{}/actions/cancel", path(&check)), &json!({}))
                .await?;
            writeln!(
                out,
                "recovery check {} is being cancelled (state {})",
                cell(&c["name"]),
                cell(&c["status"]["state"])
            )?;
        }
        RecoveryCheckCmd::Cleanup { check } => {
            let c = client
                .post(&format!("{}/actions/cleanup", path(&check)), &json!({}))
                .await?;
            writeln!(
                out,
                "recovery check {}: removing the kept VM and isolated networks",
                cell(&c["name"])
            )?;
        }
        RecoveryCheckCmd::Delete { check } => {
            client
                .send(client.request(Method::DELETE, &path(&check)))
                .await?;
            writeln!(out, "recovery check {check} deleted")?;
        }
        RecoveryCheckCmd::Promote {
            check,
            networks,
            wait_done,
        } => {
            let mut body = json!({});
            if !networks.is_empty() {
                let map: Map<String, Value> =
                    networks.into_iter().map(|(k, v)| (k, json!(v))).collect();
                body["networks"] = Value::Object(map);
            }
            let c = client
                .post(&format!("{}/actions/promote", path(&check)), &body)
                .await?;
            let name = cell(&c["name"]);
            if wait_done {
                let done = follow(client, &name, err).await?;
                finish(out, &done)?;
            } else {
                writeln!(
                    out,
                    "recovery check {name}: promoting the kept VM; follow it with `orbivisorctl recovery-check get {name}`"
                )?;
            }
        }
    }
    Ok(())
}

/// 시험을 만들고(`--wait-done`이면 끝까지 따라가며) 알린다.
pub(crate) async fn start_check(
    client: &Client,
    body: &Value,
    wait_done: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let check = client.post("/recovery-checks", body).await?;
    let name = cell(&check["name"]);
    let candidates = body["backups"]
        .as_array()
        .map(|b| b.iter().map(cell).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    if !wait_done {
        writeln!(
            out,
            "recovery check {name} started (backups {candidates}); follow it with `orbivisorctl recovery-check get {name}`"
        )?;
        return Ok(());
    }
    writeln!(err, "recovery check {name} started (backups {candidates})")?;
    let done = follow(client, &name, err).await?;
    finish(out, &done)
}

/// 시험이 쉬는 상태(`passed`·`failed`·`kept`·`promoted`·`cancelled` — 켜 둔 시험은 사람을 기다린다)에 이를 때까지 다시
/// 읽으며 단계가 바뀔 때마다 stderr에 한 줄을 쓴다. 넘기기를 청한 `kept`는 쉬는 것이 아니다.
async fn follow(
    client: &Client,
    name: &str,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<Value> {
    let deadline = Instant::now() + BACKUP_WAIT;
    let path = format!("/recovery-checks/{}", seg(name));
    let mut seen: Vec<String> = Vec::new();
    loop {
        match client.get(&path).await {
            Ok(c) => {
                for line in progress(&c) {
                    if !seen.contains(&line) {
                        writeln!(err, "{line}")?;
                        seen.push(line);
                    }
                }
                if resting(&c) {
                    return Ok(c);
                }
            }
            Err(e) if !crate::dr::ends_wait(&e) => writeln!(err, "error: {e:#}")?,
            Err(e) => return Err(e),
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "stopped waiting for recovery check {name}; it may still be running, see `orbivisorctl recovery-check get {name}`"
        );
        tokio::time::sleep(POLL_EVERY).await;
    }
}

/// 스케줄러가 더 하지 않는 상태(끝났거나 사람을 기다리는 `kept`)
fn resting(c: &Value) -> bool {
    let s = &c["status"];
    match s["state"].as_str() {
        Some("passed" | "failed" | "promoted" | "cancelled") => true,
        Some("kept") => {
            s["promote"].is_null()
                && s["cleanup_requested"] != true
                && s["cancel_requested"] != true
        }
        _ => false,
    }
}

/// 기다림을 사람 말로(`guest agent`·`running`·`address`)
fn wait_word(w: &Value) -> &'static str {
    match w.as_str() {
        Some("agent") => "guest agent",
        Some("app") => "app health checks",
        Some("ip") => "address",
        _ => "running",
    }
}

/// 시도마다 지금 단계 줄(`<backup>: <phase>[ (…)]`). 같은 줄은 한 번만 쓴다.
fn progress(c: &Value) -> Vec<String> {
    let wait = wait_word(&c["spec"]["wait"]);
    let mut lines = Vec::new();
    for a in c["status"]["attempts"].as_array().into_iter().flatten() {
        let backup = cell(&a["backup_name"]);
        let phase = a["phase"].as_str().unwrap_or("-");
        let line = match phase {
            "waiting" => format!("{backup}: waiting ({wait})"),
            "restoring" | "starting" => format!("{backup}: {phase} {}", cell(&a["vm"])),
            "passed" | "failed" => format!("{backup}: {phase}: {}", cell(&a["detail"])),
            _ => format!("{backup}: {phase}"),
        };
        lines.push(line);
    }
    let s = &c["status"];
    if s["state"] == "kept" && !s["promote"].is_null() {
        lines.push(format!("{}: promoting", cell(&c["name"])));
    }
    lines
}

/// 끝 줄. 통과(`passed`·`kept`·`promoted`)가 아니면 끝 코드 1.
fn finish(out: &mut (dyn Write + Send), c: &Value) -> anyhow::Result<()> {
    let line = result_line(c);
    let ok = matches!(
        c["status"]["state"].as_str(),
        Some("passed" | "kept" | "promoted")
    );
    if ok {
        writeln!(out, "{line}")?;
        Ok(())
    } else {
        anyhow::bail!("{line}")
    }
}

/// 시험 결과 한 줄
fn result_line(c: &Value) -> String {
    let name = cell(&c["name"]);
    let s = &c["status"];
    let attempts = s["attempts"].as_array().cloned().unwrap_or_default();
    let passed = attempts.iter().rev().find(|a| a["result"] == "ok");
    let state = s["state"].as_str().unwrap_or("-");
    match (state, passed) {
        ("passed", Some(a)) => format!(
            "recovery check {name} passed: backup {} booted ({})",
            cell(&a["backup_name"]),
            cell(&a["detail"])
        ),
        ("kept", Some(a)) => format!(
            "recovery check {name}: backup {} booted ({}); VM {} keeps running in isolated network(s) {} — `orbivisorctl recovery-check promote {name}` or `cleanup {name}`",
            cell(&a["backup_name"]),
            cell(&a["detail"]),
            cell(&a["vm"]),
            a["networks"]
                .as_array()
                .map(|n| n.iter().map(cell).collect::<Vec<_>>().join(", "))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "-".into())
        ),
        ("promoted", Some(a)) => format!(
            "recovery check {name} promoted: VM {} is back on its networks, stopped — start it when the original is off",
            cell(&a["vm"])
        ),
        ("failed", _) => {
            let why: Vec<String> = attempts
                .iter()
                .map(|a| format!("{}: {}", cell(&a["backup_name"]), cell(&a["detail"])))
                .collect();
            format!(
                "recovery check {name} failed: no backup passed ({})",
                why.join("; ")
            )
        }
        _ => format!("recovery check {name} ended {state}"),
    }
}

/// `recovery-check list`의 열
const CHECK_HEADERS: &[&str] = &["NAME", "STATE", "CANDIDATES", "PASSED", "STARTED", "TOOK"];

/// 걸린 시간(`45s`·`3m`·`1h5m`)
fn took(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h{}m", s / 3600, (s % 3600) / 60),
    }
}

fn check_row(c: &Value) -> Vec<String> {
    let s = &c["status"];
    let candidates = c["spec"]["backups"].as_array().map_or(0, Vec::len);
    let passed = s["attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["result"] == "ok")
        .map_or_else(|| "-".into(), |a| cell(&a["backup_name"]));
    let started = s["started_at"].as_i64();
    let took = match (s["started_at"].as_u64(), s["finished_at"].as_u64()) {
        (Some(a), Some(b)) => took(b.saturating_sub(a)),
        _ => "-".into(),
    };
    vec![
        cell(&c["name"]),
        cell(&s["state"]),
        candidates.to_string(),
        passed,
        started.map_or_else(|| "-".into(), unix_time),
        took,
    ]
}

/// `recovery-check get`: 머리 줄과 시도 표
fn print_check(out: &mut (dyn Write + Send), c: &Value) -> anyhow::Result<()> {
    let s = &c["status"];
    writeln!(
        out,
        "{} {} (wait {}, pool {}{})",
        cell(&c["name"]),
        cell(&s["state"]),
        wait_word(&c["spec"]["wait"]),
        cell(&c["spec"]["pool"]),
        if c["spec"]["keep"] == true {
            ", keep"
        } else {
            ""
        }
    )?;
    if let Some(b) = s["bubbles"].as_object().filter(|b| !b.is_empty()) {
        let nets: Vec<String> = b.iter().map(|(k, v)| format!("{k}→{}", cell(v))).collect();
        writeln!(out, "isolated networks: {}", nets.join(", "))?;
    }
    if let Some(e) = s["error"].as_str() {
        writeln!(out, "error: {e}")?;
    }
    let rows: Vec<Vec<String>> = s["attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(attempt_row)
        .collect();
    table(
        out,
        &["BACKUP", "PHASE", "RESULT", "VM", "GUEST", "DETAIL"],
        &rows,
    )?;
    Ok(())
}

fn attempt_row(a: &Value) -> Vec<String> {
    let g = &a["guest"];
    let guest = match (g["os"].as_str(), g["ips"].as_array()) {
        (None, None) => "-".to_string(),
        (os, ips) => {
            let ips: Vec<String> = ips.into_iter().flatten().map(cell).collect();
            format!("{} {}", os.unwrap_or("-"), ips.join(","))
                .trim()
                .to_string()
        }
    };
    vec![
        cell(&a["backup_name"]),
        cell(&a["phase"]),
        cell(&a["result"]),
        cell(&a["vm"]),
        guest,
        a["detail"].as_str().unwrap_or("-").to_string(),
    ]
}

// ---- 복구 지점 찾기 ----

/// `backup recovery-points`의 열
const POINT_HEADERS: &[&str] = &[
    "NAME",
    "CREATED",
    "TARGET",
    "VERDICT",
    "CONFIDENCE",
    "REASON",
];

fn point_row(p: &Value) -> Vec<String> {
    vec![
        cell(&p["name"]),
        p["created_at"]
            .as_i64()
            .map_or_else(|| "-".into(), unix_time),
        cell(&p["target"]),
        cell(&p["verdict"]),
        cell(&p["confidence"]),
        cell(&p["reason"]),
    ]
}

/// 표 위의 줄: 권하는 지점과(있으면) 자른 곳
fn points_head(points: &Value) -> Vec<String> {
    let list = points["points"].as_array().cloned().unwrap_or_default();
    let named = |id: &Value| list.iter().find(|p| p["backup"] == *id);
    let mut lines = vec![match named(&points["recommended"]) {
        Some(p) => format!(
            "recommended: {} ({})",
            cell(&p["name"]),
            cell(&p["confidence"])
        ),
        None => "recommended: none (no clean backup before the cut)".into(),
    }];
    let cut = &points["cutoff"];
    if let Some(at) = cut["at"].as_i64() {
        let why = match cut["reason"]["kind"].as_str() {
            Some("suspicion") => format!("suspicious backup {}", cell(&cut["reason"]["name"])),
            _ => "the given time".into(),
        };
        lines.push(format!("cut at {}: {why}", unix_time(at)));
    }
    lines
}

/// 권하는 지점부터 깨끗한(오탐 표시 포함) 백업 `count`개(새것부터)
fn candidates(points: &Value, count: usize) -> Vec<String> {
    let list = points["points"].as_array().cloned().unwrap_or_default();
    let Some(from) = list
        .iter()
        .position(|p| p["backup"] == points["recommended"])
    else {
        return Vec::new();
    };
    list[from..]
        .iter()
        .filter(|p| matches!(p["verdict"].as_str(), Some("clean" | "dismissed")))
        .take(count)
        .map(|p| cell(&p["name"]))
        .collect()
}

/// `backup recovery-points VM`: 판정 표, `--check`면 권하는 지점부터 후보로 복구 시험을 시작한다.
pub(crate) async fn recovery_points(
    client: &Client,
    vm: &str,
    before: Option<u64>,
    check: Option<(usize, &CheckArgs)>,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let mut r = client
        .request(Method::GET, "/backups/recovery-points")
        .query(&[("vm", vm)]);
    if let Some(t) = before {
        r = r.query(&[("before", t)]);
    }
    let points = client.send(r).await?;
    let Some((count, args)) = check else {
        if json_out {
            print_json(out, &points)?;
        } else {
            for line in points_head(&points) {
                writeln!(out, "{line}")?;
            }
            let rows: Vec<Vec<String>> = points["points"]
                .as_array()
                .into_iter()
                .flatten()
                .map(point_row)
                .collect();
            table(out, POINT_HEADERS, &rows)?;
        }
        return Ok(());
    };
    let picked = candidates(&points, count.clamp(1, MAX_COUNT));
    anyhow::ensure!(
        !picked.is_empty(),
        "no clean backup of {vm} to check (see `orbivisorctl backup recovery-points {vm}`)"
    );
    for line in points_head(&points) {
        writeln!(err, "{line}")?;
    }
    let body = args.body(&picked, false)?;
    start_check(client, &body, args.wait_done, out, err).await
}

/// `--count`의 기본값
pub(crate) fn default_count() -> u8 {
    DEFAULT_COUNT as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(state: &str, attempts: Value) -> Value {
        json!({
            "name": "web-20261215-030000",
            "spec": { "backups": ["a", "b"], "pool": "local", "wait": "agent" },
            "status": { "state": state, "started_at": 1_796_000_000u64, "attempts": attempts }
        })
    }

    #[test]
    fn check_bodies_send_only_what_was_given() {
        let args = CheckArgs {
            pool: Some("local".into()),
            ..Default::default()
        };
        assert_eq!(
            args.body(&["web-1".into()], false).unwrap(),
            json!({ "backups": ["web-1"], "pool": "local" })
        );
        let args = CheckArgs {
            pool: Some("local".into()),
            node: Some("n1".into()),
            networks: vec![("lan".into(), "iso".into())],
            wait: Some(WaitFor::Ip),
            timeout: Some(1800),
            settle: Some(0),
            allow_routed_networks: true,
            wait_done: true,
        };
        assert_eq!(
            args.body(&["web-1".into(), "web-2".into()], true).unwrap(),
            json!({ "backups": ["web-1", "web-2"], "pool": "local", "node": "n1",
                    "networks": { "lan": "iso" }, "wait": "ip", "timeout_secs": 1800,
                    "settle_secs": 0, "keep": true, "allow_routed_networks": true })
        );
        assert!(CheckArgs::default().body(&[], false).is_err());
    }

    #[test]
    fn progress_lines_follow_the_attempt_phases() {
        let c = check(
            "running",
            json!([
                { "backup_name": "web-b1", "phase": "cleaned", "result": "failed", "detail": "restore failed: no space" },
                { "backup_name": "web-b2", "phase": "waiting", "vm": "web-chk" }
            ]),
        );
        assert_eq!(
            progress(&c),
            ["web-b1: cleaned", "web-b2: waiting (guest agent)"]
        );
        let c = check(
            "running",
            json!([{ "backup_name": "web-b2", "phase": "restoring", "vm": "web-chk" }]),
        );
        assert_eq!(progress(&c), ["web-b2: restoring web-chk"]);
        assert!(!resting(&c));
        let mut kept = check("kept", json!([]));
        assert!(resting(&kept));
        kept["status"]["promote"] = json!({});
        assert!(!resting(&kept));
        assert_eq!(progress(&kept), ["web-20261215-030000: promoting"]);
    }

    #[test]
    fn result_lines() {
        let passed = check(
            "passed",
            json!([{ "backup_name": "web-b1", "phase": "cleaned", "result": "ok",
                     "detail": "guest agent answered (Rocky Linux 10)" }]),
        );
        assert_eq!(
            result_line(&passed),
            "recovery check web-20261215-030000 passed: backup web-b1 booted (guest agent answered (Rocky Linux 10))"
        );
        let failed = check(
            "failed",
            json!([{ "backup_name": "web-b1", "phase": "cleaned", "result": "failed",
                     "detail": "VM stopped after 12s" }]),
        );
        assert_eq!(
            result_line(&failed),
            "recovery check web-20261215-030000 failed: no backup passed (web-b1: VM stopped after 12s)"
        );
        let mut out = Vec::new();
        assert!(finish(&mut out, &failed).is_err());
        assert!(finish(&mut out, &passed).is_ok());
        let kept = check(
            "kept",
            json!([{ "backup_name": "web-b1", "phase": "passed", "result": "ok", "vm": "web-chk",
                     "networks": ["rc-1a2b3c4d-1"], "detail": "VM kept running for 1m" }]),
        );
        assert!(
            result_line(&kept)
                .contains("VM web-chk keeps running in isolated network(s) rc-1a2b3c4d-1")
        );
    }

    #[test]
    fn check_rows() {
        let mut c = check(
            "passed",
            json!([
                { "backup_name": "web-b1", "phase": "cleaned", "result": "failed" },
                { "backup_name": "web-b2", "phase": "cleaned", "result": "ok" }
            ]),
        );
        c["status"]["finished_at"] = json!(1_796_000_000u64 + 185);
        assert_eq!(
            check_row(&c),
            [
                "web-20261215-030000",
                "passed",
                "2",
                "web-b2",
                "2026-11-30 00:53 UTC",
                "3m"
            ]
        );
        let pending =
            json!({ "name": "x", "spec": { "backups": ["a"] }, "status": { "state": "pending" } });
        assert_eq!(check_row(&pending), ["x", "pending", "1", "-", "-", "-"]);
        assert_eq!(
            attempt_row(
                &json!({ "backup_name": "web-b1", "phase": "waiting", "vm": "web-chk",
                                 "guest": { "os": "Rocky Linux 10", "ips": ["10.0.0.5"] } })
            ),
            [
                "web-b1",
                "waiting",
                "-",
                "web-chk",
                "Rocky Linux 10 10.0.0.5",
                "-"
            ]
        );
    }

    fn points() -> Value {
        json!({
            "points": [
                { "backup": "4", "name": "web-4", "created_at": 1_796_000_400u64, "target": "store:offsite",
                  "verdict": "after-suspicion", "confidence": "unchecked", "reason": "made after suspicious backup web-3" },
                { "backup": "3", "name": "web-3", "created_at": 1_796_000_300u64, "target": "store:offsite",
                  "verdict": "suspicious", "confidence": "unchecked", "reason": "60% of the disk changed" },
                { "backup": "2", "name": "web-2", "created_at": 1_796_000_200u64, "target": "store:offsite",
                  "verdict": "clean", "confidence": "verified", "reason": "clean" },
                { "backup": "1b", "name": "web-1b", "created_at": 1_796_000_150u64, "target": "bk",
                  "verdict": "verify-failed", "confidence": "unchecked", "reason": "chunks are missing" },
                { "backup": "1", "name": "web-1", "created_at": 1_796_000_100u64, "target": "bk",
                  "verdict": "dismissed", "confidence": "boot-checked", "reason": "suspicion dismissed" }
            ],
            "recommended": "2",
            "cutoff": { "at": 1_796_000_300u64, "reason": { "kind": "suspicion", "backup": "3", "name": "web-3" } }
        })
    }

    #[test]
    fn recovery_points_head_rows_and_candidates() {
        assert_eq!(
            points_head(&points()),
            [
                "recommended: web-2 (verified)",
                "cut at 2026-11-30 00:58 UTC: suspicious backup web-3"
            ]
        );
        assert_eq!(
            point_row(&points()["points"][1]),
            [
                "web-3",
                "2026-11-30 00:58 UTC",
                "store:offsite",
                "suspicious",
                "unchecked",
                "60% of the disk changed"
            ]
        );
        // 권하는 지점부터 깨끗한·오탐 표시 백업만
        assert_eq!(candidates(&points(), 3), ["web-2", "web-1"]);
        assert_eq!(candidates(&points(), 1), ["web-2"]);
        let none = json!({ "points": [], "recommended": null });
        assert!(candidates(&none, 3).is_empty());
        assert_eq!(
            points_head(&none),
            ["recommended: none (no clean backup before the cut)"]
        );
    }
}
