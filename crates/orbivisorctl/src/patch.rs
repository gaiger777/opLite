//! 보안 패치(계획 199): `patch status|nodes|vms|check|install|source|script`. 노드에 설치하는 것은 롤링 업그레이드
//! (`cluster upgrade start --packages os`)다.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::{Args, Subcommand, ValueEnum};
use orbivisor_types::os_patch::old_file;
use serde_json::{Value, json};

use crate::cli::unix_time;
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

/// 설치를 기다리는 한도(VM 하나의 패치가 한 시간까지 걸릴 수 있고, 여럿이면 차례로 한다)
const INSTALL_WAIT: Duration = Duration::from_secs(24 * 3600);
/// 확인을 기다리는 한도
const CHECK_WAIT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum Scope {
    /// 보안 공지가 있는 패키지만
    #[default]
    Security,
    /// 업데이트가 있는 모든 패키지
    All,
}

impl Scope {
    pub(crate) fn api(self) -> &'static str {
        match self {
            Self::Security => "security",
            Self::All => "all",
        }
    }
}

/// `patch`
#[derive(Subcommand)]
pub(crate) enum PatchCmd {
    /// 노드와 VM의 보안 공지 요약, 사용 중인 패치 원본, 다음에 할 일
    Status,
    /// 노드별 보안 공지 수. 노드를 지정하면 공지 목록(심각도, 패키지)과 CVE별 설명
    Nodes { node: Option<String> },
    /// VM별 게스트 OS의 보안 공지 수. VM을 지정하면 공지 목록과 CVE별 설명
    Vms { vm: Option<String> },
    /// 지금 다시 확인한다(평소에는 하루에 한 번 자동으로 확인한다).
    Check(CheckArgs),
    /// 실행 중인 VM의 게스트 OS에 패치를 설치한다: 스냅샷 → 설치 → 확인 → 재부팅(`--reboot`). 하나가 실패하면 나머지는 시작하지 않는다.
    Install(InstallArgs),
    /// 노드가 사용할 패치 원본을 표시하거나 변경한다(admin). 폐쇄망에서는 업로드한 패치 파일(ISO)을 지정한다.
    Source {
        /// ISO 저장소에 있는 패치 파일
        #[arg(conflicts_with = "repositories")]
        iso: Option<String>,
        /// 각 노드의 저장소(인터넷 또는 사내 미러)로 되돌린다.
        #[arg(long)]
        repositories: bool,
    },
    /// 폐쇄망에 가져갈 패치 파일을 생성하는 스크립트를 받는다(admin). 인터넷이 되는, 같은 OS의 PC에서 실행한다.
    Script {
        /// OS 이름(`patch nodes`와 `patch vms`의 OS 열, 예: rocky-10-x86_64)
        #[arg(long)]
        os: String,
        /// 저장할 파일(없으면 표준 출력, `-o`는 전역 출력 형식이라 `-O` 사용)
        #[arg(short = 'O', long, value_name = "FILE")]
        out_file: Option<PathBuf>,
    },
}

#[derive(Debug, Args)]
pub(crate) struct CheckArgs {
    /// 확인할 노드
    #[arg(long, required_unless_present = "vm", conflicts_with = "vm")]
    node: Option<String>,
    /// 게스트 OS를 확인할 VM(실행 중이고 게스트 에이전트가 있어야 한다)
    #[arg(long)]
    vm: Option<String>,
    /// VM을 이 패치 파일(ISO)로 확인한다(네트워크가 없는 게스트). 노드는 `patch source`의 설정을 사용한다.
    #[arg(long, value_name = "ISO", conflicts_with = "node")]
    source: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct InstallArgs {
    /// VM의 이름이나 id. 지정한 순서로 설치한다.
    #[arg(required = true)]
    vms: Vec<String>,
    #[arg(long, value_enum, default_value = "security")]
    scope: Scope,
    /// 게스트의 저장소 대신 사용할 패치 파일(ISO). VM에 읽기 전용 디스크로 잠시 연결하므로 네트워크가 필요 없다.
    #[arg(long, value_name = "ISO")]
    source: Option<String>,
    /// 패치를 적용하려면 재부팅이 필요한 VM을 다시 시작한다.
    #[arg(long)]
    reboot: bool,
    /// 설치 전 스냅샷을 이 일수(1~30) 동안 보관한다. 0이면 스냅샷을 생성하지 않는다.
    #[arg(long, value_name = "DAYS", default_value_t = 7)]
    snapshot_days: u8,
    /// 동시에 패치할 VM 수(1~10). 같은 로드 밸런서의 VM은 동시에 패치하지 않는다.
    #[arg(long, default_value_t = 1)]
    parallel: u8,
    /// Task만 만들고 기다리지 않는다.
    #[arg(long)]
    no_wait: bool,
}

/// 확인하지 못한 까닭마다의 할 일
fn advice(problem: &Value) -> Option<&'static str> {
    Some(match problem.as_str()? {
        "unreachable" => {
            "no internet: use a patch file (`patch script`, then `patch source <iso>`)"
        }
        "source" => "the patch file does not fit this OS or cannot be read; choose another one",
        "agent_missing" => "install or start the Orbivisor guest agent in the guest",
        "agent_old" => "update the guest agent (web UI: the VM's Guest tab)",
        "agent_denied" => {
            "allow orbivisor-patch-check and orbivisor-patch-apply in the guest's policy.toml"
        }
        "unsupported" => "neither dnf nor apt; patch it with its own tools (Windows: WSUS)",
        _ => return None,
    })
}

/// 상태 한 낱말
fn state(r: &Value) -> &'static str {
    if r["problem"].is_string() || r["error"].is_string() {
        return "not checked";
    }
    if r["checked_at"].is_null() {
        return "never checked";
    }
    let counts = r["counts"].as_object();
    let waiting: u64 = (counts.into_iter().flat_map(|c| c.values()))
        .filter_map(Value::as_u64)
        .sum();
    let now = jiff::Timestamp::now().as_second() as u64;
    match (waiting > 0, r["reboot_required"] == true) {
        (true, _) => "patches available",
        (false, true) => "reboot needed",
        (false, false) if r["advisories_missing"] == true => "unknown (no advisories)",
        (false, false) if r["source_made"].as_str().is_some_and(|m| old_file(m, now)) => {
            "unknown (old patch file)"
        }
        (false, false) => "up to date",
    }
}

const HEADERS: &[&str] = &[
    "NAME",
    "STATE",
    "CRITICAL",
    "IMPORTANT",
    "OTHER",
    "REBOOT",
    "OS",
    "CHECKED",
];

fn row(name: &Value, r: &Value) -> Vec<String> {
    let c = |key: &str| r["counts"][key].as_u64().unwrap_or(0);
    let when = r["checked_at"].as_i64();
    vec![
        cell(name),
        state(r).into(),
        c("critical").to_string(),
        c("high").to_string(),
        (c("medium") + c("low") + c("unrated")).to_string(),
        match r["reboot_required"] == true {
            true => "yes",
            false => "-",
        }
        .into(),
        cell(&r["os"]),
        when.map_or_else(|| "-".into(), unix_time),
    ]
}

/// 확인하지 못한 줄마다 까닭과 할 일
fn problems<'a>(
    out: &mut (dyn Write + Send),
    items: impl Iterator<Item = (&'a Value, &'a Value)>,
) -> anyhow::Result<()> {
    for (name, r) in items {
        let Some(error) = r["error"].as_str() else {
            continue;
        };
        writeln!(out, "{}: {}", cell(name), error.replace('\n', " "))?;
        if let Some(what) = advice(&r["problem"]) {
            writeln!(out, "  -> {what}")?;
        }
    }
    Ok(())
}

fn severity(v: &Value) -> String {
    match v.as_str() {
        Some("high") => "important".into(),
        Some(s) => s.into(),
        None => "-".into(),
    }
}

fn list(v: &Value, total: &Value, text: impl Fn(&Value) -> String) -> String {
    let shown: Vec<String> = v.as_array().into_iter().flatten().map(text).collect();
    let more = (total.as_u64().unwrap_or(0) as usize).saturating_sub(shown.len());
    match (shown.is_empty(), more) {
        (true, _) => "-".into(),
        (false, 0) => shown.join(", "),
        (false, n) => format!("{} (+{n})", shown.join(", ")),
    }
}

/// 노드나 VM 하나: 상태 줄과 공지 목록
fn detail(out: &mut (dyn Write + Send), name: &Value, r: &Value) -> anyhow::Result<()> {
    table(out, HEADERS, &[row(name, r)])?;
    problems(out, [(name, r)].into_iter())?;
    let advisories = r["advisories"].as_array().into_iter().flatten();
    let rows: Vec<_> = advisories
        .map(|a| {
            let fixed = |p: &Value| format!("{} {}", cell(&p["name"]), cell(&p["fixed"]));
            vec![
                cell(&a["id"]),
                severity(&a["severity"]),
                cell(&a["issued"]),
                list(&a["cves"], &a["cves_total"], cell),
                list(&a["packages"], &a["packages_total"], fixed),
            ]
        })
        .collect();
    if !rows.is_empty() {
        writeln!(out)?;
        table(
            out,
            &["ADVISORY", "SEVERITY", "ISSUED", "CVES", "PACKAGES"],
            &rows,
        )?;
    }
    if r["truncated"] == true {
        writeln!(out, "(the list is not complete)")?;
    }
    // 취약점마다 한 줄: CVE 번호로 찾기(grep) 쉽게 한다.
    let advisories = r["advisories"].as_array().into_iter().flatten();
    let flaws: Vec<_> = advisories
        .flat_map(|a| {
            let of = a["flaws"].as_array().into_iter().flatten();
            of.map(|f| vec![cell(&f["cve"]), cell(&a["id"]), cell(&f["summary"])])
        })
        .collect();
    if !flaws.is_empty() {
        writeln!(out)?;
        table(out, &["CVE", "ADVISORY", "DESCRIPTION"], &flaws)?;
    }
    Ok(())
}

fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v["items"].as_array().into_iter().flatten()
}

/// 원본 설정의 한 줄. ISO를 읽을 수 없으면(지웠음) id를 보인다.
async fn source_line(client: &Client) -> anyhow::Result<String> {
    let settings = client.get("/settings").await?;
    let Some(id) = settings["spec"]["os_patches"]["source"].as_str() else {
        return Ok("source: the repositories of each node".into());
    };
    let name = match client.get(&format!("/volumes/{}", seg(id))).await {
        Ok(v) => cell(&v["name"]),
        Err(_) => format!("{id} (not found)"),
    };
    Ok(format!("source: patch file {name}"))
}

/// 노드(위트니스 빼고)나 VM(컨테이너 빼고)의 상태 줄
async fn rows_of(client: &Client, path: &str) -> anyhow::Result<Vec<(Value, Value)>> {
    let list = client.get(path).await?;
    let ours =
        items(&list).filter(|i| i["spec"]["witness"] != true && i["spec"]["container"].is_null());
    Ok(ours
        .map(|i| (i["name"].clone(), i["status"]["os_patches"].clone()))
        .collect())
}

fn count(rows: &[(Value, Value)], what: &str) -> usize {
    rows.iter().filter(|(_, r)| state(r) == what).count()
}

/// 패치가 필요한지 모르는 것
fn unknown(rows: &[(Value, Value)]) -> usize {
    let known = ["patches available", "reboot needed", "up to date"];
    rows.iter()
        .filter(|(_, r)| !known.contains(&state(r)))
        .count()
}

async fn status(
    client: &Client,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let nodes = rows_of(client, "/nodes").await?;
    let vms = rows_of(client, "/vms").await?;
    let source = source_line(client).await?;
    if json_out {
        let named = |rows: &[(Value, Value)]| -> Vec<Value> {
            (rows.iter())
                .map(|(n, r)| json!({ "name": n, "state": state(r), "os_patches": r }))
                .collect()
        };
        let all = json!({ "source": source, "nodes": named(&nodes), "vms": named(&vms) });
        return Ok(print_json(out, &all)?);
    }
    for (what, rows) in [("nodes", &nodes), ("VMs", &vms)] {
        writeln!(
            out,
            "{what}: {} of {} have patches available, {} need a reboot, {} unknown",
            count(rows, "patches available"),
            rows.len(),
            count(rows, "reboot needed"),
            unknown(rows),
        )?;
    }
    writeln!(out, "{source}")?;
    if count(&nodes, "patches available") + count(&nodes, "reboot needed") > 0 {
        writeln!(
            out,
            "next: `cluster upgrade preview --packages os` shows what moves and what stops; `cluster upgrade start --packages os` patches the nodes one at a time"
        )?;
    }
    if count(&vms, "patches available") > 0 {
        writeln!(out, "next: `patch install <vm>... --reboot` patches guests")?;
    }
    Ok(())
}

fn install_body(a: &InstallArgs) -> Value {
    let mut body = json!({
        "vms": a.vms,
        "scope": a.scope.api(),
        "reboot": a.reboot,
        "snapshot_days": a.snapshot_days,
        "parallel": a.parallel,
    });
    if let Some(iso) = &a.source {
        body["source"] = json!(iso);
    }
    body
}

pub(crate) async fn patch(
    client: &Client,
    cmd: PatchCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        PatchCmd::Status => status(client, json_out, out).await?,
        PatchCmd::Nodes { node: Some(node) } => {
            let r = client
                .get(&format!("/nodes/{}/os-patches", seg(&node)))
                .await?;
            match json_out {
                true => print_json(out, &r)?,
                false => detail(out, &json!(node), &r)?,
            }
        }
        PatchCmd::Vms { vm: Some(vm) } => {
            let r = client.get(&format!("/vms/{}/os-patches", seg(&vm))).await?;
            match json_out {
                true => print_json(out, &r)?,
                false => detail(out, &json!(vm), &r)?,
            }
        }
        PatchCmd::Nodes { node: None } | PatchCmd::Vms { vm: None } => {
            let path = match cmd {
                PatchCmd::Nodes { .. } => "/nodes",
                _ => "/vms",
            };
            let rows = rows_of(client, path).await?;
            if json_out {
                let all: Vec<Value> = (rows.iter())
                    .map(|(n, r)| json!({ "name": n, "os_patches": r }))
                    .collect();
                return Ok(print_json(out, &json!({ "items": all }))?);
            }
            let lines: Vec<_> = rows.iter().map(|(n, r)| row(n, r)).collect();
            table(out, HEADERS, &lines)?;
            problems(out, rows.iter().map(|(n, r)| (n, r)))?;
        }
        PatchCmd::Check(a) => {
            let (task, show) = match (&a.node, &a.vm) {
                (Some(node), _) => {
                    let path = format!("/nodes/{}/os-patches/check", seg(node));
                    let show = PatchCmd::Nodes { node: a.node };
                    (client.post(&path, &json!({})).await?, show)
                }
                (None, Some(vm)) => {
                    let path = format!("/vms/{}/os-patches/check", seg(vm));
                    let body = match &a.source {
                        Some(iso) => json!({ "source": iso }),
                        None => json!({}),
                    };
                    let show = PatchCmd::Vms { vm: a.vm };
                    (client.post(&path, &body).await?, show)
                }
                (None, None) => bail!("give --node or --vm"),
            };
            client.wait_task_for(&task, CHECK_WAIT).await?;
            Box::pin(patch(client, show, json_out, out, err)).await?;
        }
        PatchCmd::Install(a) => {
            let task = client.post("/os-patches/vms", &install_body(&a)).await?;
            if a.no_wait {
                writeln!(out, "task {} started", cell(&task["id"]))?;
                return Ok(());
            }
            let mut last = String::new();
            let watch = |t: &Value| {
                let p = &t["status"]["progress"];
                let line = match (p["phase"].as_str(), &p["done"], &p["total"]) {
                    (Some(phase), done, total) if total.is_u64() => {
                        format!("{phase}: {}/{}", cell(done), cell(total))
                    }
                    (Some(phase), ..) => phase.to_string(),
                    _ => return Ok(()),
                };
                if line != last {
                    writeln!(err, "{line}")?;
                    last = line;
                }
                Ok(())
            };
            let done = client.wait_task_watch(&task, INSTALL_WAIT, watch).await?;
            if json_out {
                return Ok(print_json(out, &done)?);
            }
            writeln!(out, "patched {}", a.vms.join(", "))?;
            // 성공했지만 남은 것(재부팅 대기 등)
            if let Some(note) = done["status"]["error"].as_str() {
                writeln!(out, "{note}")?;
            }
        }
        PatchCmd::Source { iso, repositories } => {
            if iso.is_some() || repositories {
                let source = iso.unwrap_or_default();
                let body = json!({ "os_patches": { "source": source } });
                client.patch("/settings", &body).await?;
            }
            writeln!(out, "{}", source_line(client).await?)?;
        }
        PatchCmd::Script { os, out_file } => {
            let path = format!("/os-patches/script?os={}", seg(&os));
            let script = client.get(&path).await?;
            let script = script.as_str().context("the server sent no script")?;
            let Some(file) = out_file else {
                out.write_all(script.as_bytes())?;
                return Ok(());
            };
            std::fs::write(&file, script)
                .with_context(|| format!("cannot write {}", file.display()))?;
            writeln!(
                out,
                "saved {}; run `sh {}` on a PC with internet access that runs the same OS, upload the ISO it makes (`iso upload`), then `patch source <iso>`",
                file.display(),
                file.display()
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::{Reply, fake_api_with};

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: PatchCmd,
    }

    fn report() -> Value {
        json!({ "checked_at": 1_798_000_000, "manager": "dnf", "os": "rocky-10-x86_64",
            "counts": { "critical": 1, "high": 0, "medium": 0, "low": 0, "unrated": 0 },
            "updates": 9, "security_packages": 1, "reboot_required": false,
            "advisories": [{ "id": "RLSA-2026:1", "severity": "critical", "issued": "2026-12-17",
                "cves": ["CVE-2026-1"], "cves_total": 3,
                "flaws": [{ "cve": "CVE-2026-1", "summary": "kernel: ceph: fix memory leak" },
                    { "cve": "CVE-2026-2" }],
                "packages": [{ "name": "kernel", "fixed": "6.12-2" }], "packages_total": 1 }] })
    }

    fn answer(line: &str) -> Reply {
        let ok = |v| Reply::Json(200, v);
        let blocked = json!({ "checked_at": null, "counts": {}, "problem": "agent_old",
            "error": "The command\nis not known" });
        let node = json!({ "name": "n1", "spec": {}, "status": { "os_patches": report() } });
        let done = json!({ "id": "t1", "status": { "state": "succeeded",
            "error": "web: restart it to apply the kernel" } });
        let (method, path) = line.split_once(' ').unwrap();
        let path = path.split(' ').next().unwrap();
        match (method, path.trim_start_matches("/api/v1")) {
            ("GET", "/nodes") => ok(json!({ "items": [node,
                { "name": "w", "spec": { "witness": true }, "status": {} }] })),
            ("GET", "/nodes/n1/os-patches") => ok(report()),
            ("GET", "/vms") => ok(json!({ "items": [
                { "name": "web", "spec": {}, "status": { "os_patches": blocked } },
                { "name": "box", "spec": { "container": {} }, "status": {} }] })),
            ("GET", "/vms/web/os-patches") => ok(report()),
            ("GET", "/volumes/iso-1") => ok(json!({ "name": "patch-1231" })),
            (_, "/settings") => ok(json!({ "spec": { "os_patches": { "source": "iso-1" } } })),
            ("GET", "/tasks/t1") => ok(done),
            ("GET", "/os-patches/script?os=rocky-10-x86_64") => {
                Reply::Text(200, "text/x-shellscript", "#!/bin/sh\necho hi\n".into())
            }
            ("POST", _) => Reply::Json(202, json!({ "id": "t1" })),
            _ => Reply::Json(
                404,
                json!({ "error": { "code": "not_found", "message": line } }),
            ),
        }
    }

    async fn ran(args: &[&str]) -> (String, Vec<(String, Value)>) {
        let (client, seen) = fake_api_with(|s| answer(&s.line)).await;
        let cmd = T::try_parse_from([&["patch"], args].concat()).unwrap().cmd;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        patch(&client, cmd, false, &mut out, &mut err)
            .await
            .unwrap();
        let sent = (seen.lock().unwrap().iter())
            .filter(|s| s.method() != "GET")
            .map(|s| (s.path().to_string(), s.body.clone()))
            .collect();
        (String::from_utf8(out).unwrap(), sent)
    }

    #[tokio::test]
    async fn status_counts_what_needs_patches_and_says_what_to_do() {
        let (out, _) = ran(&["status"]).await;
        assert!(
            out.contains("nodes: 1 of 1 have patches available, 0 need a reboot, 0 unknown"),
            "{out}"
        );
        assert!(out.contains("VMs: 0 of 1 have") && out.contains("1 unknown"));
        assert!(out.contains("source: patch file patch-1231"), "{out}");
        assert!(out.contains("cluster upgrade start --packages os"), "{out}");
        assert!(!out.contains("patch install"), "{out}");
    }

    /// 확인하지 않았거나 공지 정보가 없는 것도 모르는 것으로 센다: 빼면 모두 최신인 것처럼 보인다.
    #[test]
    fn what_was_not_checked_is_counted_as_unknown() {
        let never = json!({});
        let blind = json!({ "checked_at": 1, "counts": {}, "advisories_missing": true });
        let failed = json!({ "checked_at": 1, "error": "x" });
        let old = json!({ "checked_at": 1, "counts": {}, "source_made": "2026-01-01T00:00:00Z" });
        let fine = json!({ "checked_at": 1, "counts": {} });
        assert_eq!(state(&old), "unknown (old patch file)");
        let rows = [never, blind, failed, old, fine].map(|r| (json!("n"), r));
        assert_eq!(unknown(&rows), 4);
    }

    #[tokio::test]
    async fn the_lists_show_the_reason_and_the_advisories() {
        let (out, _) = ran(&["vms"]).await;
        assert!(out.contains("not checked") && !out.contains("box"), "{out}");
        assert!(out.contains("web: The command is not known\n  -> update the guest agent"));
        let (out, _) = ran(&["nodes", "n1"]).await;
        assert!(out.contains("RLSA-2026:1") && out.contains("CVE-2026-1 (+2)"));
        assert!(out.contains("kernel 6.12-2"), "{out}");
        let line = |cve: &str| {
            let last = out.lines().rfind(|l| l.starts_with(cve)).unwrap();
            last.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let flaw = "CVE-2026-1 RLSA-2026:1 kernel: ceph: fix memory leak";
        assert_eq!(line("CVE-2026-1"), flaw, "{out}");
        assert_eq!(line("CVE-2026-2"), "CVE-2026-2 RLSA-2026:1 -", "{out}");
    }

    #[tokio::test]
    async fn install_sends_the_choices_and_prints_what_is_left() {
        let (out, sent) = ran(&["install", "web", "db", "--reboot", "--source", "p"]).await;
        let body = json!({ "vms": ["web", "db"], "scope": "security", "reboot": true,
            "snapshot_days": 7, "parallel": 1, "source": "p" });
        assert_eq!(sent, [("/api/v1/os-patches/vms".to_string(), body)]);
        assert!(out.contains("patched web, db\nweb: restart it"), "{out}");
    }

    #[tokio::test]
    async fn check_source_and_script() {
        let (out, sent) = ran(&["check", "--vm", "web", "--source", "p"]).await;
        assert_eq!(sent[0].0, "/api/v1/vms/web/os-patches/check");
        assert_eq!(sent[0].1, json!({ "source": "p" }));
        assert!(out.contains("RLSA-2026:1"));
        let (_, sent) = ran(&["source", "--repositories"]).await;
        assert_eq!(sent[0].1, json!({ "os_patches": { "source": "" } }));
        let (_, sent) = ran(&["source"]).await;
        assert!(sent.is_empty());
        let (out, _) = ran(&["script", "--os", "rocky-10-x86_64"]).await;
        assert_eq!(out, "#!/bin/sh\necho hi\n");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.sh");
        let args = [
            "script",
            "--os",
            "rocky-10-x86_64",
            "-O",
            file.to_str().unwrap(),
        ];
        let (out, _) = ran(&args).await;
        assert!(out.starts_with("saved "), "{out}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "#!/bin/sh\necho hi\n"
        );
        assert!(T::try_parse_from(["patch", "check"]).is_err());
        assert!(T::try_parse_from(["patch", "check", "--node", "a", "--vm", "b"]).is_err());
        assert!(T::try_parse_from(["patch", "check", "--node", "a", "--source", "b"]).is_err());
    }
}
