//! `orbivisorctl apply·diff·plan·export·set`(계획 73 §9): YAML·JSON 매니페스트 파일을 읽어(여러 문서 `---`, 앵커는 펼친
//! 크기는 파서 예산과 8 MiB 한도) `secretFrom`(환경 변수·파일)을 평문으로 풀고 크기 문자열(`40Gi` — `_bytes`·`_mib` 칸)을 숫자로 바꿔
//! 서버(`POST /apply`)에 보낸다. 계획은 서버가 세운다 — CLI는 보이고 묻고 저장한다. 서버는 YAML을 읽지 않는다.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use orbivisor_types::manifest::{ManifestKind, secret_from_allowed};
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

/// 한 번에 보내는 매니페스트의 최대 크기(서버 한도와 같다)
const MAX_BYTES: usize = 8 << 20;
/// 적용 Task를 기다리는 한도
const APPLY_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// 끝 코드를 정하는 오류(`diff` — 0 같음, 1 다름, 2 오류). `main`이 메시지를 쓰고 그 코드로 끝낸다.
#[derive(Debug)]
pub struct Exit {
    pub code: u8,
    pub message: Option<String>,
}

impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.message {
            Some(m) => f.write_str(m),
            None => write!(f, "exit {}", self.code),
        }
    }
}

impl std::error::Error for Exit {}

/// 매니페스트 파일 인자
#[derive(Args, Clone)]
pub(crate) struct Files {
    /// 매니페스트 파일·디렉터리(`*.yaml`·`*.yml`·`*.json`, 이름순). `-`는 표준 입력
    #[arg(short = 'f', long = "filename", value_name = "PATH")]
    files: Vec<PathBuf>,
    /// 하위 디렉터리까지 포함한다.
    #[arg(short = 'R', long)]
    recursive: bool,
    /// 적용 세트: 마지막 선언을 저장해(3방향 비교) 포함된 리소스에 레이블 `orbivisor.io/apply-set`을 추가한다.
    #[arg(long = "set", value_name = "NAME")]
    set: Option<String>,
    /// 세트에 저장되어 있지만 파일에 없는 리소스를 삭제한다(`--set`이 있어야 한다).
    #[arg(long, requires = "set")]
    prune: bool,
    /// 정리(prune) 때 VM·볼륨·백업 저장소도 삭제한다.
    #[arg(long, requires = "prune")]
    prune_data: bool,
    /// Terraform·다른 적용 세트가 관리하는 객체도 변경하고 관리 소유권을 가져온다.
    #[arg(long)]
    force_conflicts: bool,
}

#[derive(Args)]
pub(crate) struct ApplyArgs {
    #[command(flatten)]
    files: Files,
    /// `orbivisorctl plan --out`이 저장한 계획을 그대로 적용한다(그사이 변경되었으면 거부).
    #[arg(long, value_name = "FILE", conflicts_with = "files")]
    plan: Option<PathBuf>,
    /// 변경 사유(설정 이력에 기록된다)
    #[arg(long)]
    reason: Option<String>,
    /// 확인 없이 적용한다(터미널이 아니면 필수).
    #[arg(short, long)]
    yes: bool,
    /// 적용 Task를 기다리지 않는다.
    #[arg(long)]
    no_wait: bool,
}

#[derive(Args)]
pub(crate) struct PlanArgs {
    #[command(flatten)]
    files: Files,
    /// 계획(id·서버 — 문서·비밀은 포함하지 않는다, 0600)을 이 파일에 저장한다 — `apply --plan FILE`
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
}

/// `export`(하위 명령 없이)의 인자: 현재 클러스터를 매니페스트로
#[derive(Args, Clone, Default)]
pub(crate) struct ExportArgs {
    /// 이 종류만(`vm`·`Volume`… 여러 번 지정 가능)
    #[arg(long = "kind", value_name = "KIND")]
    kinds: Vec<String>,
    /// 이 폴더 경로와 그 하위만(`/prod/web`)
    #[arg(long, value_name = "PATH")]
    folder: Option<String>,
    /// 이 적용 세트에 저장된 것만
    #[arg(long = "set", value_name = "NAME")]
    set: Option<String>,
    /// 기본값과 같은 필드와 서버가 생성한 MAC·주소를 제외한다(사람이 읽을 파일).
    #[arg(long)]
    minimal: bool,
    /// 종류별 파일(`10-folders.yaml`… 적용 순서 번호)을 이 디렉터리에 저장한다. 없으면 표준 출력
    #[arg(long, value_name = "DIR")]
    dir: Option<PathBuf>,
}

#[derive(Subcommand)]
pub(crate) enum SetCmd {
    /// 적용 세트 목록
    List,
    Get {
        name: String,
    },
    /// 세트를 삭제한다(리소스는 그대로, 레이블만 제거한다).
    Delete {
        name: String,
    },
    /// 드리프트를 수용한다: 세트의 선언을 현재 값으로 변경(리소스는 그대로 — 그 뒤 `export --set`으로 파일을 맞춘다)
    Adopt {
        name: String,
        /// 이 객체만(`종류/이름`, 여러 번 지정 가능). 없으면 드리프트 보고의 전체
        #[arg(long = "object", value_name = "KIND/NAME")]
        objects: Vec<String>,
    },
}

/// 파일 하나를 문서들로
pub(crate) fn parse_text(text: &str, path: &Path) -> anyhow::Result<Vec<Value>> {
    let json = path.extension().is_some_and(|e| e == "json");
    if json {
        let v: Value = serde_json::from_str(text).with_context(|| format!("{}", path.display()))?;
        return Ok(match v {
            Value::Array(docs) => docs,
            doc => vec![doc],
        });
    }
    // 별칭 펼침·깊이·크기 한도(빌리언 래프)는 파서의 기본 예산이 막는다. 빈 문서(`---`만)는 건너뛴다.
    serde_saphyr::from_multiple::<Value>(text).with_context(|| format!("{}", path.display()))
}

/// 디렉터리의 매니페스트 파일(이름 차례)
fn files_in(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if recursive {
                files_in(&p, recursive, out)?;
            }
        } else if p
            .extension()
            .is_some_and(|e| e == "yaml" || e == "yml" || e == "json")
        {
            out.push(p);
        }
    }
    Ok(())
}

/// 파일 인자의 모든 문서(크기 문자열·`secretFrom`을 풀고)
pub(crate) fn read_documents(files: &Files) -> anyhow::Result<Vec<Value>> {
    if files.files.is_empty() {
        bail!("give manifest files with -f PATH");
    }
    let mut paths = Vec::new();
    for f in &files.files {
        if f.as_os_str() == "-" || !f.is_dir() {
            paths.push(f.clone());
        } else {
            files_in(f, files.recursive, &mut paths)?;
        }
    }
    let mut docs = Vec::new();
    let mut total = 0;
    for p in paths {
        let text = if p.as_os_str() == "-" {
            let mut s = String::new();
            std::io::stdin()
                .take(MAX_BYTES as u64 + 1)
                .read_to_string(&mut s)?;
            s
        } else {
            std::fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?
        };
        if text.len() > MAX_BYTES {
            bail!("{} is larger than {MAX_BYTES} bytes", p.display());
        }
        for mut doc in parse_text(&text, &p)? {
            resolve_doc(&mut doc, &p)?;
            total += serde_json::to_vec(&doc)?.len();
            if total > MAX_BYTES {
                bail!(
                    "the manifests are larger than {MAX_BYTES} bytes (after expanding anchors); split them"
                );
            }
            docs.push(doc);
        }
    }
    Ok(docs)
}

/// 크기 문자열(`512`·`40Gi`·`1.5G`는 안 됨 — 정수와 `K`·`Ki`·`M`·`Mi`·`G`·`Gi`·`T`·`Ti`)을 바이트로
pub(crate) fn parse_size(s: &str) -> anyhow::Result<u64> {
    let s = s.trim();
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: u64 = num.parse().with_context(|| format!("not a size: {s:?}"))?;
    let mul: u64 = match unit.trim() {
        "" => 1,
        "K" => 1_000,
        "Ki" => 1 << 10,
        "M" => 1_000_000,
        "Mi" => 1 << 20,
        "G" => 1_000_000_000,
        "Gi" => 1 << 30,
        "T" => 1_000_000_000_000,
        "Ti" => 1 << 40,
        other => bail!("unknown size unit {other:?} in {s:?} (use Ki, Mi, Gi, Ti)"),
    };
    n.checked_mul(mul)
        .with_context(|| format!("size {s:?} is too large"))
}

/// 문서를 보내기 전에 푼다: 비밀 칸의 `{"secretFrom": {"env": X}|{"file": P}}` → 평문(다른 칸이면 오류 —
/// [`secret_from_allowed`]), `_bytes`·`_mib` 칸의 크기 문자열 → 숫자.
pub(crate) fn resolve_doc(doc: &mut Value, source: &Path) -> anyhow::Result<()> {
    let kind = doc
        .get("kind")
        .cloned()
        .and_then(|k| serde_json::from_value::<ManifestKind>(k).ok());
    let mut at = SecretAt {
        kind,
        path: Vec::new(),
    };
    resolve(doc, source, &mut at)
}

/// `resolve`가 지나는 곳: 문서 종류와 문서 뿌리에서의 경로
struct SecretAt {
    kind: Option<ManifestKind>,
    path: Vec<String>,
}

impl SecretAt {
    /// 여기 `secretFrom`을 받는지(spec 안의 비밀 칸만)
    fn check(&self) -> anyhow::Result<()> {
        let path: Vec<&str> = self.path.iter().map(String::as_str).collect();
        let ok = match (self.kind, path.split_first()) {
            (Some(kind), Some((&"spec", rest))) => secret_from_allowed(kind, rest),
            _ => false,
        };
        if !ok {
            bail!(
                "secretFrom at {} is not a secret field; use it only for secret fields (passwords, keys, tokens)",
                self.path.join(".")
            );
        }
        Ok(())
    }
}

fn resolve(v: &mut Value, source: &Path, at: &mut SecretAt) -> anyhow::Result<()> {
    match v {
        Value::Object(m) => {
            for (k, child) in m.iter_mut() {
                at.path.push(k.clone());
                if let Some(from) = secret_from(child) {
                    at.check()?;
                    *child = Value::String(read_secret(from, source)?);
                    at.path.pop();
                    continue;
                }
                if let Value::String(s) = child {
                    // 레이블처럼 사용자가 이름을 짓는 칸은 크기가 아니다.
                    let sized = at.path[0] == "spec";
                    if sized && k.ends_with("_bytes") {
                        *child = json!(parse_size(s).with_context(|| k.clone())?);
                    } else if sized && k.ends_with("_mib") {
                        // 단위가 없으면 이미 MiB다.
                        let mib = if s.trim().chars().all(|c| c.is_ascii_digit()) {
                            parse_size(s).with_context(|| k.clone())?
                        } else {
                            let bytes = parse_size(s).with_context(|| k.clone())?;
                            if bytes % (1 << 20) != 0 {
                                bail!("{k}: {s:?} is not a whole number of MiB");
                            }
                            bytes >> 20
                        };
                        *child = json!(mib);
                    }
                    at.path.pop();
                    continue;
                }
                resolve(child, source, at)?;
                at.path.pop();
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter_mut().enumerate() {
                at.path.push(i.to_string());
                if let Some(from) = secret_from(item) {
                    at.check()?;
                    *item = Value::String(read_secret(from, source)?);
                } else {
                    resolve(item, source, at)?;
                }
                at.path.pop();
            }
        }
        _ => {}
    }
    Ok(())
}

fn secret_from(v: &Value) -> Option<&Map<String, Value>> {
    let m = v.as_object()?;
    if m.len() != 1 {
        return None;
    }
    m.get("secretFrom")?.as_object()
}

fn read_secret(from: &Map<String, Value>, source: &Path) -> anyhow::Result<String> {
    if let Some(name) = from.get("env").and_then(Value::as_str) {
        return std::env::var(name)
            .with_context(|| format!("secretFrom: environment variable {name} is not set"));
    }
    if let Some(file) = from.get("file").and_then(Value::as_str) {
        // 상대 경로는 매니페스트 파일 옆
        let path = match source.parent() {
            Some(dir) if !Path::new(file).is_absolute() && source.as_os_str() != "-" => {
                dir.join(file)
            }
            _ => PathBuf::from(file),
        };
        let s = std::fs::read_to_string(&path)
            .with_context(|| format!("secretFrom: cannot read {}", path.display()))?;
        return Ok(s.trim_end_matches(['\n', '\r']).to_string());
    }
    bail!("secretFrom needs env or file")
}

/// `POST /apply` 본문
fn body(files: &Files, documents: Vec<Value>) -> Value {
    let mut b = json!({ "documents": documents });
    if let Some(set) = &files.set {
        b["apply_set"] = json!(set);
    }
    if files.prune {
        b["prune"] = json!(true);
    }
    if files.prune_data {
        b["prune_data"] = json!(true);
    }
    if files.force_conflicts {
        b["force_conflicts"] = json!(true);
    }
    b
}

pub(crate) async fn post(
    client: &Client,
    path: &str,
    body: &Value,
    reason: Option<&str>,
) -> anyhow::Result<Value> {
    let mut r = client.request(Method::POST, path).json(body);
    if let Some(reason) = reason {
        r = r.header("orbivisor-change-reason", reason);
    }
    client.send(r).await
}

pub(crate) fn summary(plan: &Value) -> [u64; 5] {
    let s = &plan["summary"];
    ["create", "update", "delete", "unchanged", "blocked"].map(|k| s[k].as_u64().unwrap_or(0))
}

fn short(v: &Value) -> String {
    let s = match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(59).collect::<String>())
    } else {
        s
    }
}

/// 계획을 사람이 읽는 꼴로(`+` 만들기, `~` 바꾸기, `-` 지우기, `!` 막힘)
pub(crate) fn print_plan(out: &mut dyn Write, plan: &Value) -> std::io::Result<()> {
    for step in plan["steps"].as_array().into_iter().flatten() {
        let mark = match step["action"].as_str() {
            Some("create") => "+",
            Some("update") => "~",
            Some("delete") => "-",
            Some("blocked") => "!",
            _ => continue,
        };
        let folder = step["folder"]
            .as_str()
            .map_or_else(String::new, |f| format!(" ({f})"));
        writeln!(
            out,
            "{mark} {} {}{folder}",
            cell(&step["kind"]),
            cell(&step["name"])
        )?;
        if mark == "~" {
            for c in step["diff"].as_array().into_iter().flatten() {
                let line = match c["op"].as_str() {
                    Some("add") => format!("    + {}: {}", cell(&c["path"]), short(&c["new"])),
                    Some("remove") => format!("    - {}: {}", cell(&c["path"]), short(&c["old"])),
                    _ => format!(
                        "    ~ {}: {} -> {}",
                        cell(&c["path"]),
                        short(&c["old"]),
                        short(&c["new"])
                    ),
                };
                writeln!(out, "{line}")?;
            }
        }
        if step["restart"] == true {
            writeln!(
                out,
                "    note: the VM is running; this hardware change applies by hotplug or at its next restart"
            )?;
        }
        for p in step["problems"].as_array().into_iter().flatten() {
            let level = if p["level"] == "warning" {
                "warning"
            } else {
                "error"
            };
            writeln!(
                out,
                "    {level}: {} ({})",
                cell(&p["message"]),
                cell(&p["code"])
            )?;
        }
    }
    let [c, u, d, k, b] = summary(plan);
    writeln!(
        out,
        "Plan: {c} to create, {u} to update, {d} to delete, {k} unchanged{}.",
        if b > 0 {
            format!(", {b} blocked")
        } else {
            String::new()
        }
    )
}

/// `apply`
pub(crate) async fn apply(
    client: &Client,
    args: ApplyArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let reason = args.reason.as_deref();
    let started = if let Some(file) = &args.plan {
        let saved: Value = serde_json::from_str(
            &std::fs::read_to_string(file)
                .with_context(|| format!("cannot read {}", file.display()))?,
        )
        .with_context(|| format!("{} is not a saved plan", file.display()))?;
        if saved["server"].as_str().map(|s| s.trim_end_matches('/')) != Some(client.base.as_str()) {
            bail!(
                "the plan was made on {}; plans live on the node that made them (use the same --server)",
                cell(&saved["server"])
            );
        }
        // 서버가 계획(문서·묶음·가지치기)을 기억한다 — id만 보낸다.
        post(client, "/apply", &json!({ "plan": saved["plan"] }), reason).await?
    } else {
        let documents = read_documents(&args.files)?;
        let b = body(&args.files, documents);
        // 사유는 계획에 담긴다(서버가 미리 확인 때의 출처·사유로 계획을 세운다) — 미리 확인에도 보낸다.
        let plan = post(client, "/apply?dry_run=true", &b, reason).await?;
        if json_out {
            print_json(out, &plan)?;
        } else {
            print_plan(out, &plan)?;
        }
        let [c, u, d, _, blocked] = summary(&plan);
        if blocked > 0 {
            bail!("{blocked} step(s) are blocked; nothing was applied");
        }
        if c + u + d == 0 {
            if !json_out {
                writeln!(out, "No changes.")?;
            }
            return Ok(());
        }
        if !args.yes {
            if !std::io::stdin().is_terminal() {
                bail!("not a terminal: give --yes to apply");
            }
            eprint!("Apply these changes? [y/N] ");
            let mut answer = String::new();
            std::io::stdin().read_line(&mut answer)?;
            if !matches!(answer.trim(), "y" | "Y" | "yes") {
                bail!("not applied");
            }
        }
        // 보인 계획 그대로(그사이 바뀌었으면 서버가 412로 거절한다)
        let mut b = b;
        b["plan"] = plan["plan"].clone();
        post(client, "/apply", &b, reason).await?
    };
    let task = &started["task"];
    if args.no_wait {
        if json_out {
            print_json(out, &started)?;
        } else {
            writeln!(out, "apply started (task {})", cell(&task["id"]))?;
        }
        return Ok(());
    }
    let done = client.wait_task_for(task, APPLY_WAIT).await?;
    if json_out {
        print_json(out, &done)?;
    } else {
        let s = &started["plan"]["summary"];
        writeln!(
            out,
            "Applied: {} created, {} updated, {} deleted.",
            cell(&s["create"]),
            cell(&s["update"]),
            cell(&s["delete"])
        )?;
    }
    Ok(())
}

/// 주인만 읽을 수 있게(0600) 쓴다(이미 있던 파일도).
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)
}

/// `plan`: 계획을 보이고(`--out`이면 저장한다)
pub(crate) async fn plan(
    client: &Client,
    args: PlanArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let documents = read_documents(&args.files)?;
    let b = body(&args.files, documents);
    let plan = post(client, "/apply?dry_run=true", &b, None).await?;
    if json_out {
        print_json(out, &plan)?;
    } else {
        print_plan(out, &plan)?;
    }
    if let Some(path) = &args.out {
        // 문서는 담지 않는다(`secretFrom`을 푼 평문 비밀이 든다 — 리뷰 1). 서버가 계획을 기억하므로 id면 된다.
        let saved = json!({ "server": client.base, "plan": plan["plan"] });
        write_private(path, &serde_json::to_vec_pretty(&saved)?)
            .with_context(|| format!("cannot write {}", path.display()))?;
        if !json_out {
            writeln!(
                out,
                "Saved the plan to {} (valid 30 minutes on this server).",
                path.display()
            )?;
        }
    }
    Ok(())
}

/// `diff`: 끝 코드 0 같음, 1 다름, 2 오류·막힘(`kubectl diff`와 같은 약속)
pub(crate) async fn diff(
    client: &Client,
    files: Files,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let fail = |e: anyhow::Error| Exit {
        code: 2,
        message: Some(format!("{e:#}")),
    };
    let documents = read_documents(&files).map_err(fail)?;
    let plan = post(
        client,
        "/apply?dry_run=true",
        &body(&files, documents),
        None,
    )
    .await
    .map_err(fail)?;
    if json_out {
        print_json(out, &plan)?;
    } else {
        print_plan(out, &plan)?;
    }
    let [c, u, d, _, blocked] = summary(&plan);
    if blocked > 0 {
        return Err(Exit {
            code: 2,
            message: Some(format!("{blocked} step(s) are blocked")),
        }
        .into());
    }
    if c + u + d > 0 {
        return Err(Exit {
            code: 1,
            message: None,
        }
        .into());
    }
    Ok(())
}

/// 종류의 내보내기 파일 이름(적용 차례 번호)
fn export_file(kind: &str) -> String {
    let order = [
        ("Folder", "folders"),
        ("StoragePool", "storage-pools"),
        ("Network", "networks"),
        ("SecurityGroup", "security-groups"),
        ("Router", "routers"),
        ("HaGroup", "ha-groups"),
        ("Volume", "volumes"),
        ("Vm", "vms"),
        ("FloatingIp", "floating-ips"),
        ("LoadBalancer", "load-balancers"),
        ("PlacementRule", "placement-rules"),
        ("HaCheck", "ha-checks"),
        ("BackupStore", "backup-stores"),
        ("Remote", "remotes"),
        ("BackupJob", "backup-jobs"),
        ("Realm", "realms"),
        ("AccessRole", "access-roles"),
        ("Group", "groups"),
        ("Grant", "grants"),
        ("NotificationTarget", "notification-targets"),
        ("AlertRule", "alert-rules"),
        ("Settings", "settings"),
        ("AcmeAccount", "acme-accounts"),
        ("AcmeDns", "acme-dns"),
        ("Certificate", "certificates"),
        ("NodeHardware", "node-hardware"),
        ("NodePower", "node-power"),
        ("NodeGroup", "node-groups"),
        ("GpuPool", "gpu-pools"),
        ("NetworkZone", "network-zones"),
        ("TlsCertificate", "tls-certificates"),
        ("SharedFolder", "shared-folders"),
        ("S3Bucket", "s3-buckets"),
    ];
    match order.iter().position(|(k, _)| *k == kind) {
        Some(i) => format!("{}-{}.yaml", (i + 1) * 10, order[i].1),
        None => format!("99-{}.yaml", kind.to_lowercase()),
    }
}

/// 문서들을 YAML(`---`로 잇기)로
/// `set adopt` 본문: `--object`가 없으면 `{}`(드리프트 보고의 모두 — 빈 목록은 서버가 400으로 받지 않는다)
fn adopt_body(objects: &[String]) -> Value {
    if objects.is_empty() {
        json!({})
    } else {
        json!({ "objects": objects })
    }
}

pub(crate) fn to_yaml(docs: &[Value]) -> anyhow::Result<String> {
    let mut out = String::new();
    for d in docs {
        out.push_str("---\n");
        out.push_str(&serde_saphyr::to_string(d)?);
    }
    Ok(out)
}

/// `export`(하위 명령 없이)
pub(crate) async fn export(
    client: &Client,
    args: ExportArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let mut query = Vec::new();
    if !args.kinds.is_empty() {
        query.push(format!("kinds={}", seg(&args.kinds.join(","))));
    }
    if let Some(f) = &args.folder {
        query.push(format!("folder={}", seg(f)));
    }
    if let Some(s) = &args.set {
        query.push(format!("apply_set={}", seg(s)));
    }
    if args.minimal {
        query.push("minimal=true".into());
    }
    let path = if query.is_empty() {
        "/manifests".to_string()
    } else {
        format!("/manifests?{}", query.join("&"))
    };
    let list = client.get(&path).await?;
    let docs = list["documents"].as_array().cloned().unwrap_or_default();
    if let Some(dir) = &args.dir {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot make {}", dir.display()))?;
        let mut files: Vec<(String, Vec<Value>)> = Vec::new();
        for d in docs {
            let name = export_file(d["kind"].as_str().unwrap_or_default());
            match files.iter_mut().find(|(n, _)| *n == name) {
                Some((_, list)) => list.push(d),
                None => files.push((name, vec![d])),
            }
        }
        for (name, list) in &files {
            let path = dir.join(name);
            std::fs::write(&path, to_yaml(list)?)
                .with_context(|| format!("cannot write {}", path.display()))?;
            writeln!(out, "{} ({} documents)", path.display(), list.len())?;
        }
        return Ok(());
    }
    if json_out {
        return Ok(print_json(out, &Value::Array(docs))?);
    }
    write!(out, "{}", to_yaml(&docs)?)?;
    Ok(())
}

/// `set …`
pub(crate) async fn set(
    client: &Client,
    cmd: SetCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        SetCmd::List => {
            let list = client.get("/apply-sets").await?;
            let items = list["items"].as_array().cloned().unwrap_or_default();
            if json_out {
                return Ok(print_json(out, &Value::Array(items))?);
            }
            let rows: Vec<Vec<String>> = items
                .iter()
                .map(|s| {
                    let st = &s["status"];
                    vec![
                        cell(&s["name"]),
                        st["objects"].as_array().map_or(0, |o| o.len()).to_string(),
                        cell(&st["applied_by"]),
                        st["last_error"].as_str().unwrap_or("").to_string(),
                    ]
                })
                .collect();
            table(out, &["NAME", "OBJECTS", "APPLIED BY", "ERROR"], &rows)?;
        }
        SetCmd::Get { name } => {
            let set = client.get(&format!("/apply-sets/{}", seg(&name))).await?;
            print_json(out, &set)?;
        }
        SetCmd::Adopt { name, objects } => {
            let set = post(
                client,
                &format!("/apply-sets/{}/adopt", seg(&name)),
                &adopt_body(&objects),
                None,
            )
            .await?;
            if json_out {
                return Ok(print_json(out, &set)?);
            }
            writeln!(
                out,
                "apply-set {name}: the live values are now the declaration; run `orbivisorctl export --set {name}` to update your files"
            )?;
        }
        SetCmd::Delete { name } => {
            client
                .delete(&format!("/apply-sets/{}", seg(&name)))
                .await?;
            writeln!(
                out,
                "apply-set {name} deleted (its resources keep running; the label was removed)"
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 계획 78: `examples/declarative/backup-locks/`의 풀·저장소 문서가 서버의 spec 타입으로 읽히고 정책 날 수가 그대로다.
    #[test]
    fn backup_lock_examples_are_valid_specs() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/declarative/backup-locks");
        let read = |f: &str| {
            let path = dir.join(f);
            let docs = parse_text(&std::fs::read_to_string(&path).unwrap(), &path).unwrap();
            assert_eq!(docs.len(), 1, "{f}");
            docs[0].clone()
        };
        let pool = read("20-storage-pools.yaml");
        assert_eq!(pool["kind"], "StoragePool");
        let spec: orbivisor_types::storage::StoragePoolSpec =
            serde_json::from_value(pool["spec"].clone()).unwrap();
        spec.validate().unwrap();
        assert_eq!(spec.backup_lock_days, Some(14));
        let store = read("130-backup-stores.yaml");
        assert_eq!(store["kind"], "BackupStore");
        let spec: orbivisor_types::backup_store::BackupStoreSpec =
            serde_json::from_value(store["spec"].clone()).unwrap();
        spec.validate().unwrap();
        assert_eq!(spec.immutability.map(|i| i.days), Some(30));
    }

    /// 리뷰 2: `--object` 없는 받아들이기는 `objects`를 빼고 보낸다(빈 목록은 "모두"가 아니다).
    #[test]
    fn adopting_everything_leaves_objects_out() {
        assert_eq!(adopt_body(&[]), json!({}));
        assert_eq!(
            adopt_body(&["Vm/web01".into()]),
            json!({ "objects": ["Vm/web01"] })
        );
    }
    use crate::fake_api::fake_api;

    fn files(paths: &[&Path]) -> Files {
        Files {
            files: paths.iter().map(|p| p.to_path_buf()).collect(),
            recursive: false,
            set: None,
            prune: false,
            prune_data: false,
            force_conflicts: false,
        }
    }

    #[test]
    fn sizes_and_secrets_are_resolved_before_sending() {
        assert_eq!(parse_size("40Gi").unwrap(), 40 << 30);
        assert_eq!(parse_size("512").unwrap(), 512);
        assert_eq!(parse_size("2G").unwrap(), 2_000_000_000);
        assert!(parse_size("1.5Gi").is_err());
        assert!(parse_size("3Qi").is_err());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pw.txt"), "s3cret\n").unwrap();
        let yaml = dir.path().join("web.yaml");
        std::fs::write(
            &yaml,
            "apiVersion: orbivisor.io/v1\nkind: Volume\nmetadata: { name: d, labels: { note_bytes: example } }\nspec: { pool: local, size_bytes: 40Gi }\n---\n\
             apiVersion: orbivisor.io/v1\nkind: Vm\nmetadata: { name: v }\nspec:\n  memory_mib: 2Gi\n  cpu: { cores: 1 }\n\
             \x20 cloud_init: { password: { secretFrom: { file: pw.txt } }, user_data: plain }\n---\n\
             apiVersion: orbivisor.io/v1\nkind: NotificationTarget\nmetadata: { name: hook }\nspec:\n\
             \x20 target: { kind: webhook, url: { secretFrom: { env: PATH } }, headers: { X-Key: { secretFrom: { file: pw.txt } } } }\n",
        )
        .unwrap();
        let docs = read_documents(&files(&[&yaml])).unwrap();
        assert_eq!(docs.len(), 3);
        assert_eq!(docs[0]["spec"]["size_bytes"], json!(40u64 << 30));
        assert_eq!(docs[0]["metadata"]["labels"]["note_bytes"], "example");
        assert_eq!(docs[1]["spec"]["memory_mib"], json!(2048));
        assert_eq!(docs[1]["spec"]["cloud_init"]["password"], "s3cret");
        assert_eq!(
            docs[2]["spec"]["target"]["url"],
            std::env::var("PATH").unwrap()
        );
        assert_eq!(docs[2]["spec"]["target"]["headers"]["X-Key"], "s3cret");
        // 비밀 칸이 아닌 곳(vendor_data·설명·레이블·종류 없는 문서)의 secretFrom은 오류다(리뷰 1). user_data는 계획 88부터
        // 비밀 칸이다.
        for bad in [
            "kind: Vm\nspec: { cloud_init: { vendor_data: { secretFrom: { env: PATH } } } }\n",
            "kind: Vm\nspec: { description: { secretFrom: { file: pw.txt } } }\n",
            "kind: Vm\nmetadata: { labels: { a: { secretFrom: { env: PATH } } } }\n",
            "spec: { token: { secretFrom: { env: PATH } } }\n",
        ] {
            let one = dir.path().join("bad.yaml");
            std::fs::write(&one, bad).unwrap();
            let e = read_documents(&files(&[&one])).unwrap_err();
            assert!(
                format!("{e:#}").contains("not a secret field"),
                "{bad}: {e:#}"
            );
        }
        std::fs::remove_file(dir.path().join("bad.yaml")).unwrap();
        // 디렉터리는 이름 차례로, 다른 확장자는 건너뛴다.
        std::fs::write(dir.path().join("a.json"), r#"[{"kind":"Folder"}]"#).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        let docs = read_documents(&files(&[dir.path()])).unwrap();
        assert_eq!(docs.len(), 4);
        assert_eq!(docs[0]["kind"], "Folder");
        // 없는 환경 변수는 오류
        std::fs::write(
            &yaml,
            "kind: Remote\nspec: { token: { secretFrom: { env: OPLCTL_TEST_UNSET_VAR } } }\n",
        )
        .unwrap();
        let e = read_documents(&files(&[&yaml])).unwrap_err();
        assert!(format!("{e:#}").contains("OPLCTL_TEST_UNSET_VAR"), "{e:#}");
    }

    #[test]
    fn yaml_written_for_export_reads_back_the_same() {
        let docs = vec![
            json!({ "apiVersion": "orbivisor.io/v1", "kind": "Folder", "metadata": { "name": "prod" }, "spec": { "kind": "vm" } }),
            json!({ "apiVersion": "orbivisor.io/v1", "kind": "Vm", "metadata": { "name": "web", "folder": "/prod" },
                "spec": { "nics": [{ "mac": "52:54:00:00:00:01", "network": "on" }], "memory_mib": 512 } }),
        ];
        let text = to_yaml(&docs).unwrap();
        assert_eq!(parse_text(&text, Path::new("x.yaml")).unwrap(), docs);
        assert_eq!(export_file("Vm"), "80-vms.yaml");
        assert_eq!(export_file("Folder"), "10-folders.yaml");
    }

    /// 별칭을 겹겹이 펼치는 문서(빌리언 래프)는 파서 예산에서 멈춘다. 작은 앵커는 받는다.
    #[test]
    fn alias_bombs_are_refused_and_small_anchors_work() {
        let mut bomb = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
        for i in 1..10 {
            let prev = format!("*a{}", i - 1);
            bomb.push_str(&format!("a{i}: &a{i} [{}]\n", vec![prev; 10].join(", ")));
        }
        assert!(parse_text(&bomb, Path::new("bomb.yaml")).is_err());
        let ok = "base: &b { cores: 2 }\nspec: { cpu: *b }\n";
        let docs = parse_text(ok, Path::new("ok.yaml")).unwrap();
        assert_eq!(docs[0]["spec"]["cpu"]["cores"], 2);
    }

    #[test]
    fn plans_are_printed_with_marks() {
        let plan = json!({
            "steps": [
                { "kind": "Folder", "name": "prod", "action": "unchanged" },
                { "kind": "Vm", "name": "web", "folder": "/prod", "action": "update", "restart": true,
                  "diff": [{ "path": "memory_mib", "op": "replace", "old": 512, "new": 1024 }] },
                { "kind": "Volume", "name": "d", "action": "create" },
                { "kind": "Vm", "name": "old", "action": "blocked",
                  "problems": [{ "code": "protected", "message": "holds data", "level": "error" }] },
            ],
            "summary": { "create": 1, "update": 1, "delete": 0, "unchanged": 1, "blocked": 1 },
        });
        let mut out = Vec::new();
        print_plan(&mut out, &plan).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "~ Vm web (/prod)\n    ~ memory_mib: 512 -> 1024\n    note: the VM is running; this hardware change applies by hotplug or at its next restart\n\
             + Volume d\n! Vm old\n    error: holds data (protected)\n\
             Plan: 1 to create, 1 to update, 0 to delete, 1 unchanged, 1 blocked.\n"
        );
    }

    #[tokio::test]
    async fn apply_plans_then_applies_the_shown_plan_and_diff_sets_the_exit_code() {
        let plan = json!({ "plan": "p1", "steps": [{ "kind": "Folder", "name": "a", "action": "create" }],
            "summary": { "create": 1, "update": 0, "delete": 0, "unchanged": 0, "blocked": 0 } });
        let reply_plan = plan.clone();
        let (client, seen) = fake_api(move |method, path| match (method, path) {
            ("POST", "/api/v1/apply?dry_run=true") => (200, reply_plan.clone()),
            ("POST", "/api/v1/apply") => (
                202,
                json!({ "plan": reply_plan.clone(), "task": { "id": "t1" } }),
            ),
            ("GET", "/api/v1/tasks/t1") => (
                200,
                json!({ "id": "t1", "status": { "state": "succeeded" } }),
            ),
            _ => (404, json!({ "code": "not_found", "message": "no" })),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.yaml");
        std::fs::write(&file, "apiVersion: orbivisor.io/v1\nkind: Folder\nmetadata: { name: a }\nspec: { kind: vm }\n").unwrap();
        let mut f = files(&[&file]);
        f.set = Some("web".into());
        let args = ApplyArgs {
            files: f.clone(),
            plan: None,
            reason: Some("INC-1".into()),
            yes: true,
            no_wait: false,
        };
        let mut out = Vec::new();
        apply(&client, args, false, &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("+ Folder a") && text.contains("Applied: 1 created"),
            "{text}"
        );
        let first = seen.lock().unwrap().clone();
        assert_eq!(first[0].line, "POST /api/v1/apply?dry_run=true HTTP/1.1");
        assert_eq!(first[0].body["apply_set"], "web");
        assert_eq!(first[0].body["documents"][0]["kind"], "Folder");
        // 보인 계획 id로 적용한다.
        assert_eq!(first[1].line, "POST /api/v1/apply HTTP/1.1");
        assert_eq!(first[1].body["plan"], "p1");

        // diff: 바뀜이 있으면 끝 코드 1
        let e = diff(&client, f.clone(), false, &mut Vec::new())
            .await
            .unwrap_err();
        assert_eq!(e.downcast_ref::<Exit>().unwrap().code, 1);
        // 읽을 수 없는 파일은 2
        let e = diff(
            &client,
            files(&[Path::new("/no/such/file.yaml")]),
            false,
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(e.downcast_ref::<Exit>().unwrap().code, 2);

        // plan --out → apply --plan
        let saved = dir.path().join("plan.json");
        plan_cmd(&client, f, &saved).await;
        let saved_json: Value =
            serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
        assert_eq!(saved_json["plan"], "p1");
        // 문서(풀어 둔 비밀)는 담지 않고, 주인만 읽는다(리뷰 1).
        assert!(saved_json.get("request").is_none(), "{saved_json}");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&saved).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let args = ApplyArgs {
            files: files(&[]),
            plan: Some(saved),
            reason: None,
            yes: false,
            no_wait: true,
        };
        let mut out = Vec::new();
        apply(&client, args, false, &mut out).await.unwrap();
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("apply started (task t1)")
        );
        let last = seen.lock().unwrap().last().unwrap().body.clone();
        assert_eq!(last, json!({ "plan": "p1" }));
    }

    async fn plan_cmd(client: &Client, files: Files, out_file: &Path) {
        let args = PlanArgs {
            files,
            out: Some(out_file.to_path_buf()),
        };
        plan(client, args, false, &mut Vec::new()).await.unwrap();
    }
}
