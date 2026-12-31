//! 복구 증명(계획 202): `recovery-proof create|list|get|set|run|delete|reports|report|verify`.
//!
//! `verify`는 서버에 닿지 않고 받아 둔 보고서 파일만으로 서명과 이어짐을 확인한다.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{ArgGroup, Args, Subcommand, ValueEnum};
use orbivisor_types::recovery_check::CheckWait;
use orbivisor_types::recovery_proof::ProofResult;
use orbivisor_types::recovery_proof::report::{MAX_REPORT, OpenReport, SignedReport, check_chain};
use reqwest::Method;
use reqwest::header::IF_MATCH;
use serde_json::{Map, Value, json};

use crate::cli::{Day, VmsArgs, days_value, print_list, unix_time, vms_value};
use crate::client::{Client, seg};
use crate::declarative::Exit;
use crate::output::{cell, json as print_json, table};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Level {
    /// VM마다 가능한 단계까지: 앱 상태 검사, 없으면 게스트 에이전트, 채널도 없으면 실행 지속
    Auto,
    /// VM이 계속 실행됨
    Running,
    /// 추가로 게스트 에이전트가 응답함
    Agent,
    /// 추가로 게스트의 앱 상태 검사가 모두 통과함(검사가 없으면 실패)
    App,
}

/// 일정의 값. `set`은 지정한 것만 바꾼다.
#[derive(Args)]
#[command(group(ArgGroup::new("selector").args(["all", "vms", "labels"])))]
pub(crate) struct ProofOpts {
    #[command(flatten)]
    vms: VmsArgs,
    /// 회차를 시작할 시각(UTC)
    #[arg(long, value_name = "HH:MM")]
    at: Option<String>,
    /// 실행할 요일(쉼표로 구분). 생성할 때 생략하면 매일.
    #[arg(long, value_enum, value_delimiter = ',', value_name = "mon,tue,...")]
    days: Vec<Day>,
    /// 테스트 VM 디스크를 저장할 풀
    #[arg(long)]
    pool: Option<String>,
    /// 원본 네트워크 → 격리 네트워크(여러 번). 지정하지 않은 네트워크는 격리된 네트워크를 자동으로 만든다.
    #[arg(long = "network", value_name = "SOURCE=TARGET", value_parser = crate::vmware::parse_pair)]
    networks: Vec<(String, String)>,
    /// 확인할 단계(기본 auto)
    #[arg(long, value_enum)]
    level: Option<Level>,
    /// 회차마다 테스트할 VM 수(1~100, 기본 10)
    #[arg(long, value_name = "N")]
    per_run: Option<u32>,
    /// 이 기간 안에 증명하지 못한 VM은 기한 초과이다(1~365일, 기본 30).
    #[arg(long, value_name = "DAYS")]
    max_age_days: Option<u32>,
    /// 시작한 뒤 확인을 기다리는 최대 시간(60~3600초, 기본 900)
    #[arg(long, value_name = "SECS")]
    timeout: Option<u64>,
    /// 실행이 이만큼 지속되어야 통과(0~600초, 기본 60)
    #[arg(long, value_name = "SECS")]
    settle: Option<u64>,
    /// 복구 목표 시간(초). 넘으면 보고서에 표시한다.
    #[arg(long, value_name = "SECS")]
    target_rto: Option<u64>,
    /// 예약 실행을 활성화하거나 비활성화한다. 비활성화하면 진행 중인 테스트까지만 하고 회차를 끝낸다.
    #[arg(long, value_name = "true|false")]
    enabled: Option<bool>,
}

impl ProofOpts {
    /// 지정한 값을 `spec`에 덮어쓴다.
    fn apply(&self, spec: &mut Value) {
        if let Some(vms) = vms_value(&self.vms) {
            spec["vms"] = vms;
        }
        if let Some(at) = &self.at {
            spec["schedule"]["at"] = json!(at);
        }
        if !self.days.is_empty() {
            spec["schedule"]["days"] = days_value(&self.days);
        }
        if !self.networks.is_empty() {
            let map: Map<String, Value> = (self.networks.iter())
                .map(|(from, to)| (from.clone(), json!(to)))
                .collect();
            spec["networks"] = Value::Object(map);
        }
        if let Some(level) = self.level {
            let name = level.to_possible_value().expect("no skipped level");
            spec["level"] = json!(name.get_name());
        }
        let values = [
            ("pool", self.pool.as_ref().map(|v| json!(v))),
            ("per_run", self.per_run.map(|v| json!(v))),
            ("max_age_days", self.max_age_days.map(|v| json!(v))),
            ("timeout_secs", self.timeout.map(|v| json!(v))),
            ("settle_secs", self.settle.map(|v| json!(v))),
            ("target_rto_secs", self.target_rto.map(|v| json!(v))),
            ("enabled", self.enabled.map(|v| json!(v))),
        ];
        for (key, value) in values {
            if let Some(value) = value {
                spec[key] = value;
            }
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum RecoveryProofCmd {
    /// 일정을 생성한다. `--all`·`--vm`·`--label` 중 하나와 `--at`, `--pool`이 필요하다.
    Create {
        name: String,
        #[command(flatten)]
        opts: ProofOpts,
    },
    /// `NAME ENABLED PROVEN REPORTS NEXT RUNNING`
    List,
    /// 일정이 담당하는 VM마다 마지막 증명과 마지막 결과(`-o json`이면 리소스 그대로)
    Get { proof: String },
    /// 지정한 값만 변경한다.
    Set {
        proof: String,
        #[command(flatten)]
        opts: ProofOpts,
    },
    /// 회차를 지금 시작한다. 완료를 기다리지 않는다.
    Run {
        proof: String,
        /// 순서와 관계없이 테스트할 VM(여러 번). 생략하면 오래 증명하지 않은 VM부터 고른다.
        #[arg(long = "vm", value_name = "NAME")]
        vms: Vec<String>,
    },
    /// 일정과 그 보고서를 삭제한다. 필요한 보고서는 먼저 `report --out`으로 받는다.
    Delete { proof: String },
    /// 보고서 목록(최신순)
    Reports { proof: String },
    /// 서명한 보고서 하나를 보거나 파일로 받는다.
    Report {
        proof: String,
        number: u64,
        /// 이 파일에 저장한다. 다른 곳에서 `recovery-proof verify`로 확인할 수 있다.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// 서버에 연결하지 않고 보고서 파일의 서명과 순서를 확인한다. 문제가 있으면 종료 코드 1이다.
    Verify {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// 클러스터 CA 인증서(PEM). 지정하지 않으면 보고서에 담긴 CA로 확인하고 그 지문을 표시한다.
        #[arg(long, value_name = "FILE")]
        ca: Option<PathBuf>,
    },
}

pub(crate) async fn recovery_proof(
    client: &Client,
    cmd: RecoveryProofCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |p: &str| format!("/recovery-proofs/{}", seg(p));
    match cmd {
        RecoveryProofCmd::Create { name, opts } => {
            if vms_value(&opts.vms).is_none() || opts.at.is_none() || opts.pool.is_none() {
                bail!("give --all, --vm or --label, and --at and --pool");
            }
            let mut spec = json!({ "schedule": {} });
            opts.apply(&mut spec);
            let body = json!({ "name": name, "spec": spec });
            let made = client.post("/recovery-proofs", &body).await?;
            writeln!(out, "recovery proof {} created", cell(&made["name"]))?;
        }
        RecoveryProofCmd::List => {
            let list = client.get("/recovery-proofs").await?;
            print_list(out, json_out, &list, PROOF_HEADERS, proof_row)?;
        }
        RecoveryProofCmd::Get { proof } => {
            if json_out {
                print_json(out, &client.get(&path(&proof)).await?)?;
            } else {
                let cover = client.get(&format!("{}/coverage", path(&proof))).await?;
                print_coverage(out, &cover)?;
            }
        }
        RecoveryProofCmd::Set { proof, opts } => {
            let current = client.get(&path(&proof)).await?;
            let mut spec = current["spec"].clone();
            opts.apply(&mut spec);
            if spec == current["spec"] {
                bail!("nothing to change");
            }
            let body = json!({ "labels": current["labels"], "spec": spec });
            let request = client
                .request(Method::PUT, &path(&proof))
                .header(IF_MATCH, cell(&current["revision"]))
                .json(&body);
            client.send(request).await?;
            writeln!(out, "recovery proof {proof} updated")?;
        }
        RecoveryProofCmd::Run { proof, vms } => {
            let run = format!("{}/actions/run", path(&proof));
            client.post(&run, &json!({ "vms": vms })).await?;
            writeln!(
                out,
                "recovery proof {proof} starts now; see `orbivisorctl recovery-proof get {proof}`"
            )?;
        }
        RecoveryProofCmd::Delete { proof } => {
            client.delete(&path(&proof)).await?;
            writeln!(out, "recovery proof {proof} and its reports deleted")?;
        }
        RecoveryProofCmd::Reports { proof } => {
            let list = client.get(&format!("{}/reports", path(&proof))).await?;
            if json_out {
                print_json(out, &list)?;
            } else {
                let rows: Vec<_> = (list.as_array().into_iter().flatten())
                    .map(report_row)
                    .collect();
                table(out, REPORT_HEADERS, &rows)?;
            }
        }
        RecoveryProofCmd::Report {
            proof,
            number,
            out: file,
        } => {
            let report = client
                .get(&format!("{}/reports/{number}", path(&proof)))
                .await?;
            if let Some(file) = file {
                std::fs::write(&file, serde_json::to_vec(&report)?)
                    .with_context(|| format!("cannot write {}", file.display()))?;
                writeln!(out, "report {number} saved to {}", file.display())?;
            } else if json_out {
                print_json(out, &report)?;
            } else {
                let signed: SignedReport = serde_json::from_value(report)?;
                print_report(out, &signed.open(None)?)?;
            }
        }
        RecoveryProofCmd::Verify { .. } => unreachable!("handled without a server"),
    }
    Ok(())
}

/// 보고서 파일들을 확인한다(서버 없이).
pub(crate) fn verify(
    files: &[PathBuf],
    ca: Option<&Path>,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let ca = ca
        .map(|f| std::fs::read_to_string(f).with_context(|| format!("cannot read {}", f.display())))
        .transpose()?;
    let mut reports = Vec::new();
    let mut cas = std::collections::BTreeSet::new();
    let mut bad = false;
    for file in files {
        match open(file, ca.as_deref()) {
            Ok(report) => {
                writeln!(out, "{}: signature ok", file.display())?;
                print_report(out, &report)?;
                writeln!(out)?;
                cas.insert(report.ca.clone());
                reports.push(report);
            }
            Err(e) => {
                bad = true;
                let why = plain(&format!("{e:#}"));
                writeln!(out, "{}: NOT VALID: {why}", file.display())?;
            }
        }
    }
    for fault in check_chain(&mut reports) {
        bad = true;
        writeln!(out, "NOT VALID: {fault}")?;
    }
    if ca.is_none() {
        for fp in cas {
            writeln!(
                out,
                "signed under the cluster CA {fp}. A copied report carries its own CA, so compare this fingerprint with the one of your cluster (`orbivisorctl cluster info`) or give --ca"
            )?;
        }
    }
    if bad {
        return Err(Exit {
            code: 1,
            message: Some("some reports could not be verified".into()),
        }
        .into());
    }
    Ok(())
}

/// 파일 하나를 읽어 확인한다. 크기를 알리지 않는 파일(파이프, 장치)도 한도까지만 읽는다.
fn open(file: &Path, ca: Option<&str>) -> anyhow::Result<OpenReport> {
    let mut bytes = Vec::new();
    std::fs::File::open(file)?
        .take(MAX_REPORT as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(SignedReport::parse(&bytes)?.open(ca)?)
}

fn result_name(result: ProofResult) -> &'static str {
    match result {
        ProofResult::Proven => "proven",
        ProofResult::Failed => "FAILED",
        ProofResult::NoPoint => "no backup",
        ProofResult::Skipped => "skipped",
    }
}

fn level_name(level: CheckWait) -> &'static str {
    match level {
        CheckWait::Running => "running",
        CheckWait::Agent => "agent",
        CheckWait::Ip => "ip",
        CheckWait::App => "app",
    }
}

fn print_report(out: &mut (dyn Write + Send), report: &OpenReport) -> anyhow::Result<()> {
    let b = &report.body;
    writeln!(
        out,
        "report {} of {} in cluster {}, {} to {}: {} of {} VMs tested, {} proven, {} overdue",
        b.number,
        plain(&b.proof_name),
        plain(&b.cluster),
        unix_time(b.started_at as i64),
        unix_time(b.finished_at as i64),
        b.items.len(),
        b.covered,
        b.count(ProofResult::Proven),
        b.overdue.len()
    )?;
    let rows: Vec<Vec<String>> = (b.items.iter())
        .map(|item| {
            let outcome = item.outcome.as_ref();
            let secs = outcome.and_then(|o| o.secs);
            vec![
                plain(&item.name),
                outcome.map_or("-", |o| result_name(o.result)).into(),
                outcome.and_then(|o| o.level).map_or("-", level_name).into(),
                item.point.as_ref().map_or("-".into(), |p| plain(&p.name)),
                secs.map_or("-".into(), |s| format!("{s}s")),
                outcome.map_or("-".into(), |o| plain(&o.detail)),
            ]
        })
        .collect();
    let headers = ["VM", "RESULT", "CHECKED", "BACKUP", "TOOK", "DETAIL"];
    table(out, &headers, &rows)?;
    if !b.overdue.is_empty() {
        writeln!(out, "overdue: {}", plain(&b.overdue.join(", ")))?;
    }
    Ok(())
}

/// 믿지 않는 파일의 글에서 단말을 움직일 수 있는 제어 문자를 뺀다.
fn plain(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

const PROOF_HEADERS: &[&str] = &["NAME", "ENABLED", "PROVEN", "REPORTS", "NEXT", "RUNNING"];

fn proof_row(p: &Value) -> Vec<String> {
    let s = &p["status"];
    let run = s["run"]["items"].as_array().map(|items| {
        let done = items.iter().filter(|i| i["outcome"].is_object()).count();
        format!("{done}/{}", items.len())
    });
    vec![
        cell(&p["name"]),
        cell(&p["spec"]["enabled"]),
        s["proven"].as_object().map_or(0, Map::len).to_string(),
        cell(&s["runs"]),
        s["next_run"].as_i64().map_or("-".into(), unix_time),
        run.unwrap_or_else(|| "-".into()),
    ]
}

fn print_coverage(out: &mut (dyn Write + Send), cover: &Value) -> anyhow::Result<()> {
    let vms = cover["vms"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    writeln!(
        out,
        "{} VMs: {} proven, {} overdue",
        vms.len(),
        cell(&cover["proven"]),
        cell(&cover["overdue"])
    )?;
    let rows: Vec<Vec<String>> = (vms.iter())
        .map(|vm| {
            let (proven, last) = (&vm["proven"], &vm["last"]);
            vec![
                cell(&vm["name"]),
                proven["at"].as_i64().map_or("never".into(), unix_time),
                proven["level"].as_str().unwrap_or("-").into(),
                if vm["overdue"] == true { "yes" } else { "-" }.into(),
                last["result"].as_str().unwrap_or("not tested yet").into(),
                last["detail"].as_str().unwrap_or("-").into(),
            ]
        })
        .collect();
    let headers = ["VM", "PROVEN", "LEVEL", "OVERDUE", "LAST RESULT", "DETAIL"];
    table(out, &headers, &rows)?;
    for name in cover["missing"].as_array().into_iter().flatten() {
        writeln!(out, "no VM named {}", cell(name))?;
    }
    Ok(())
}

const REPORT_HEADERS: &[&str] = &[
    "NUMBER",
    "FINISHED",
    "PROVEN",
    "FAILED",
    "NO BACKUP",
    "SKIPPED",
];

fn report_row(r: &Value) -> Vec<String> {
    vec![
        cell(&r["number"]),
        r["finished_at"].as_i64().map_or("-".into(), unix_time),
        cell(&r["proven"]),
        cell(&r["failed"]),
        cell(&r["no_point"]),
        cell(&r["skipped"]),
    ]
}

#[cfg(test)]
mod tests;
