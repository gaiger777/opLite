//! `orbivisorctl backup-store …`(계획 68 §14): 백업 저장소(백업 풀 안·S3, 암호화, GC·검증 일정) 만들기·목록·바꾸기·지우기,
//! GC·검증·연결 확인·scan·넘겨받기, 키 내보내기·escrow, 시점 되돌리기(계획 78). 그리고 백업의 저장소 동작(`backup
//! verify|convert|copy`), 백업 잠금·오탐 표시(`backup lock|dismiss-suspicion`, 계획 78)와 `vm live-restore status|cancel`.
//! 비밀(S3 비밀 키·복구 키·암호 문구)은 명령줄이 아니라 파일로 받는다.

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{ArgGroup, Args, Subcommand, ValueEnum};
use serde_json::{Value, json};

use crate::client::{BACKUP_WAIT, Client, seg};
use crate::output::{bytes, cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum BackupStoreCmd {
    /// 저장소를 생성한다(초기화 Task를 기다린다). 새 키(`--encrypt`)면 복구 키를 한 번 표시한다 — 분실하면 백업을 복원할 수 없다.
    Create(Box<StoreCreate>),
    /// 저장소 목록(백엔드·암호화·스냅샷 수·저장 크기·중복 제거 배율·마지막 GC·검증·잠금 정책·S3 버킷 보호)
    List,
    /// 저장소(JSON, 비밀 제외)
    Get { store: String },
    /// 일정·동시 요청 수·S3 자격 증명·CA를 변경한다(백엔드·암호화는 변경할 수 없다).
    Set(StoreSet),
    /// 저장소 리소스를 삭제한다. 저장소 안 데이터(버킷·디렉터리)는 유지된다. 백업이 남아 있으면 거부한다.
    Delete { store: String },
    /// 가비지 수집을 지금 실행한다.
    Gc {
        store: String,
        /// 완료될 때까지 기다린다.
        #[arg(long)]
        wait: bool,
    },
    /// 검증을 지금 실행한다(백업을 지정하지 않으면 일정의 규칙대로 선택한다).
    Verify {
        store: String,
        /// 검증할 백업(여러 번)
        #[arg(long = "backup", value_name = "BACKUP")]
        backups: Vec<String>,
        #[arg(long)]
        wait: bool,
    },
    /// 이 노드의 저장소 연결 여부와 노드마다 보고한 연결 상태, S3 버킷의 보호 상태(버전 관리·객체 잠금)와 경고
    Check { store: String },
    /// 읽기 전용으로 연결한 저장소의 백업을 가져온다(다시 실행하면 새 백업만).
    Scan {
        store: String,
        #[arg(long)]
        wait: bool,
    },
    /// 읽기 전용으로 연결한 저장소의 소유권을 가져온다(이전 소유자의 하트비트가 24시간보다 오래됐을 때, 아니면 `--force`).
    TakeOver {
        store: String,
        /// 이전 소유자가 아직 활성 상태여도 실행한다(두 클러스터가 서로의 백업을 삭제할 수 있다)
        #[arg(long)]
        force: bool,
    },
    /// S3 저장소를 시점 `--before`로 복원한다(계획 78): 버전 관리 버킷의 이전 버전을 현재로 복사하고 그 뒤에 생긴 매니페스트를
    /// 숨긴다. Task를 기다리고 결과(`status.last_recover`)를 표시한다. `--dry-run`은 변경하지 않고 개수만 집계한다.
    Recover {
        store: String,
        /// 이 시각(RFC 3339)의 저장소로 복원한다
        #[arg(long, value_name = "RFC3339", value_parser = crate::vmware::parse_time)]
        before: u64,
        /// 변경하지 않고 복원할·숨길 키 수를 집계한다.
        #[arg(long)]
        dry_run: bool,
        /// 확인: 저장소 이름을 다시 입력한다(미리 보기가 아니면 있어야 한다).
        #[arg(long, value_name = "NAME", required_unless_present = "dry_run")]
        confirm: Option<String>,
    },
    /// 암호화 키: 복구 키 다시 보기(admin, 감사 로그에 기록됨), 저장소 안에 escrow 저장
    Key {
        #[command(subcommand)]
        cmd: KeyCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum KeyCmd {
    /// 복구 키를 표시한다.
    Export { store: String },
    /// 마스터 키를 암호 문구로 래핑해 저장소 안에 보관한다(클러스터를 잃어도 저장소와 암호 문구로 열 수 있다).
    Escrow {
        store: String,
        /// 암호 문구가 저장된 파일(첫 줄)
        #[arg(long, value_name = "FILE")]
        passphrase_file: PathBuf,
        /// 다른 암호 문구로 래핑한 escrow가 이미 있어도 덮어쓴다(admin, 이전 암호 문구로는 더 이상 열 수 없다).
        /// `--confirm <저장소 이름>`이 있어야 한다.
        #[arg(long, requires = "confirm")]
        force: bool,
        /// `--force`의 확인: 저장소 이름
        #[arg(long, value_name = "NAME", requires = "force")]
        confirm: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum VerifyModeArg {
    Full,
    Metadata,
}

#[derive(Args)]
#[command(group(ArgGroup::new("backend").required(true).args(["pool", "s3_endpoint"])))]
#[command(group(ArgGroup::new("key").args(["encrypt", "recovery_key_file", "escrow_unlock_file"])))]
pub(crate) struct StoreCreate {
    name: String,
    /// 백업 풀(`--backups`를 활성화한 dir·NFS 풀) 안 저장소
    #[arg(long)]
    pool: Option<String>,
    /// S3 엔드포인트 `https://host[:port]`
    #[arg(long, value_name = "URL", requires_all = ["bucket", "access_key_id", "secret_key_file"])]
    s3_endpoint: Option<String>,
    #[arg(long)]
    bucket: Option<String>,
    /// 버킷 안 접두사
    #[arg(long)]
    prefix: Option<String>,
    /// 기본 us-east-1
    #[arg(long)]
    region: Option<String>,
    /// 경로 방식 주소(MinIO·Ceph RGW)
    #[arg(long)]
    path_style: bool,
    /// 엔드포인트 인증서를 검증할 CA(PEM 파일). 없으면 시스템 루트.
    #[arg(long, value_name = "FILE")]
    ca_file: Option<PathBuf>,
    #[arg(long, value_name = "ID")]
    access_key_id: Option<String>,
    /// S3 비밀 키가 저장된 파일(첫 줄)
    #[arg(long, value_name = "FILE")]
    secret_key_file: Option<PathBuf>,
    /// `http` 엔드포인트를 허용한다(테스트용 — 자격 증명과 데이터가 평문으로 전송된다)
    #[arg(long)]
    insecure_http: bool,
    /// 새 키로 암호화한다(복구 키를 표시한다).
    #[arg(long)]
    encrypt: bool,
    /// 생성할 때 마스터 키를 이 파일의 암호 문구로 래핑해 저장소 안에 보관한다.
    #[arg(long, value_name = "FILE")]
    escrow_passphrase_file: Option<PathBuf>,
    /// 이 복구 키(파일)로 연다(다른 클러스터의 저장소·사본).
    #[arg(long, value_name = "FILE")]
    recovery_key_file: Option<PathBuf>,
    /// 저장소 안 escrow를 이 암호 문구(파일)로 잠금 해제해 연다.
    #[arg(long, value_name = "FILE")]
    escrow_unlock_file: Option<PathBuf>,
    /// 다른 클러스터가 소유한 저장소를 복원용으로 연결한다.
    #[arg(long)]
    read_only: bool,
    /// 읽기 전용으로 연결하는 백업 풀 안 저장소의 id(`{풀}/store/<id>/`)
    #[arg(long, value_name = "UUID")]
    store_id: Option<String>,
    /// GC 시각(UTC, 기본 05:00)
    #[arg(long, value_name = "HH:MM")]
    gc_at: Option<String>,
    /// GC 요일(쉼표, 기본 매일)
    #[arg(long, value_name = "mon,tue,...")]
    gc_days: Option<String>,
    /// 예약 검증 시각(UTC). 지정하면 예약 검증을 활성화한다.
    #[arg(long, value_name = "HH:MM")]
    verify_at: Option<String>,
    /// 예약 검증 요일(쉼표, 기본 매일)
    #[arg(long, value_name = "mon,tue,...")]
    verify_days: Option<String>,
    /// 이 일수보다 오래전에 검증한 백업을 다시 검증한다(기본 30).
    #[arg(long, value_name = "N")]
    reverify_days: Option<u32>,
    #[arg(long, value_enum)]
    verify_mode: Option<VerifyModeArg>,
    /// 새 백업이 ready가 되면 즉시 검증한다.
    #[arg(long)]
    verify_new: bool,
    /// S3 동시 요청 수(1~64, 기본 8)
    #[arg(long, value_name = "N")]
    max_streams: Option<u8>,
    /// 백업 잠금 정책(계획 78): 이 저장소의 백업은 생성 후 이 일수(1~3650) 동안 누구도 삭제할 수 없다. 이후에는 늘리기만 가능하다.
    /// 되돌릴 수 없으므로 `--confirm <저장소 이름>`이 있어야 한다.
    #[arg(long, value_name = "N")]
    immutable_days: Option<u32>,
    /// `--immutable-days`의 확인: 저장소 이름
    #[arg(long, value_name = "NAME", requires = "immutable_days")]
    confirm: Option<String>,
}

#[derive(Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "gc_at", "gc_days", "verify_at", "verify_days", "reverify_days", "verify_mode", "verify_new", "no_verify",
    "max_streams", "access_key_id", "ca_file", "no_ca", "immutable_days",
])))]
pub(crate) struct StoreSet {
    store: String,
    #[arg(long, value_name = "HH:MM")]
    gc_at: Option<String>,
    #[arg(long, value_name = "mon,tue,...")]
    gc_days: Option<String>,
    #[arg(long, value_name = "HH:MM")]
    verify_at: Option<String>,
    #[arg(long, value_name = "mon,tue,...")]
    verify_days: Option<String>,
    #[arg(long, value_name = "N")]
    reverify_days: Option<u32>,
    #[arg(long, value_enum)]
    verify_mode: Option<VerifyModeArg>,
    #[arg(long, value_name = "true|false")]
    verify_new: Option<bool>,
    /// 예약 검증을 비활성화한다.
    #[arg(long, conflicts_with_all = ["verify_at", "verify_days", "reverify_days", "verify_mode", "verify_new"])]
    no_verify: bool,
    #[arg(long, value_name = "N")]
    max_streams: Option<u8>,
    /// 새 S3 자격 증명(비밀 키는 `--secret-key-file`)
    #[arg(long, value_name = "ID", requires = "secret_key_file")]
    access_key_id: Option<String>,
    #[arg(long, value_name = "FILE")]
    secret_key_file: Option<PathBuf>,
    #[arg(long, value_name = "FILE", conflicts_with = "no_ca")]
    ca_file: Option<PathBuf>,
    /// 사용자 CA를 삭제하고 시스템 루트를 사용한다
    #[arg(long)]
    no_ca: bool,
    /// 백업 잠금 정책 일수(계획 78). 늘리기·활성화만 가능하다 — 줄이면 서버가 거부한다(409 `lock_policy_decrease`).
    /// 활성화하거나 늘리면 되돌릴 수 없으므로 `--confirm <저장소 이름>`이 있어야 한다.
    #[arg(long, value_name = "N")]
    immutable_days: Option<u32>,
    /// `--immutable-days`로 정책을 활성화하거나 늘릴 때의 확인: 저장소 이름
    #[arg(long, value_name = "NAME", requires = "immutable_days")]
    confirm: Option<String>,
}

/// 잠금 정책을 켜거나 늘리는 요청의 확인(리뷰 1 C I1 — 되돌릴 수 없고 대상의 백업이 모두 곧바로 잠긴다): `new`가 `old`보다
/// 크면(켜기 포함) `--confirm`이 대상 이름이어야 한다. 같거나 줄이면(서버가 거절한다) 묻지 않는다. `what`은 `backup store`·
/// `storage pool`이다.
pub(crate) fn confirm_policy(
    what: &str,
    name: &str,
    old: Option<u32>,
    new: Option<u32>,
    confirm: Option<&str>,
) -> anyhow::Result<()> {
    let Some(new) = new else {
        return Ok(());
    };
    if old.is_some_and(|o| new <= o) || confirm == Some(name) {
        return Ok(());
    }
    if let Some(c) = confirm {
        bail!("--confirm {c:?} does not match the {what} name {name:?}");
    }
    let years = if new > 365 {
        format!(" (about {:.1} years)", f64::from(new) / 365.0)
    } else {
        String::new()
    };
    bail!(
        "a backup lock policy of {new} days{years} cannot be shortened or turned off, and every backup in {what} \
         {name:?} is locked at once; pass --confirm {name}"
    )
}

#[derive(Subcommand)]
pub(crate) enum LiveRestoreCmd {
    /// 라이브 복원 단계·진행률·원인
    Status { vm: String },
    /// 라이브 복원을 취소한다: VM을 정지하고 VM·대상 볼륨을 삭제한다(게스트가 기록한 데이터를 버린다 — `--discard`가 있어야 한다).
    Cancel {
        vm: String,
        #[arg(long)]
        discard: bool,
    },
}

/// 비밀 파일의 첫 줄(끝 공백 뺌)
fn secret(path: &PathBuf) -> anyhow::Result<String> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let line = text.lines().next().unwrap_or_default().trim().to_string();
    if line.is_empty() {
        bail!("{} is empty", path.display());
    }
    Ok(line)
}

/// `mon,tue`를 요일 목록으로
fn days(s: &str) -> anyhow::Result<Value> {
    const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    let mut out = Vec::new();
    for d in s.split(',').map(str::trim).filter(|d| !d.is_empty()) {
        let d = d.to_ascii_lowercase();
        if !DAYS.contains(&d.as_str()) {
            bail!("invalid day {d:?}: use mon,tue,wed,thu,fri,sat,sun");
        }
        out.push(d);
    }
    Ok(json!(out))
}

fn mode(m: VerifyModeArg) -> &'static str {
    match m {
        VerifyModeArg::Full => "full",
        VerifyModeArg::Metadata => "metadata",
    }
}

/// `backup-store create`의 요청 본문
fn create_body(a: &StoreCreate) -> anyhow::Result<Value> {
    let backend = match (&a.pool, &a.s3_endpoint) {
        (Some(pool), _) => json!({ "pool": pool }),
        (None, Some(endpoint)) => {
            let mut s3 = json!({
                "endpoint": endpoint,
                "bucket": a.bucket,
                "access_key_id": a.access_key_id,
                "secret_access_key": secret(a.secret_key_file.as_ref().context("--secret-key-file is required")?)?,
            });
            if let Some(p) = &a.prefix {
                s3["prefix"] = json!(p);
            }
            if let Some(r) = &a.region {
                s3["region"] = json!(r);
            }
            if a.path_style {
                s3["path_style"] = json!(true);
            }
            if a.insecure_http {
                s3["insecure_http"] = json!(true);
            }
            if let Some(f) = &a.ca_file {
                s3["ca_pem"] = json!(
                    std::fs::read_to_string(f)
                        .with_context(|| format!("cannot read {}", f.display()))?
                );
            }
            json!({ "s3": s3 })
        }
        (None, None) => bail!("give --pool or --s3-endpoint"),
    };
    let mut spec = json!({ "backend": backend });
    if a.read_only {
        spec["read_only"] = json!(true);
    }
    if let Some(id) = &a.store_id {
        spec["store_id"] = json!(id);
    }
    if a.gc_at.is_some() || a.gc_days.is_some() {
        spec["gc"] = json!({
            "at": a.gc_at.clone().unwrap_or_else(|| "05:00".into()),
            "days": a.gc_days.as_deref().map(days).transpose()?.unwrap_or_else(|| json!([])),
        });
    }
    if let Some(at) = &a.verify_at {
        let mut v = json!({
            "schedule": { "at": at, "days": a.verify_days.as_deref().map(days).transpose()?.unwrap_or_else(|| json!([])) },
        });
        if let Some(n) = a.reverify_days {
            v["reverify_days"] = json!(n);
        }
        if let Some(m) = a.verify_mode {
            v["mode"] = json!(mode(m));
        }
        if a.verify_new {
            v["verify_new"] = json!(true);
        }
        spec["verify"] = v;
    } else if a.verify_days.is_some()
        || a.reverify_days.is_some()
        || a.verify_mode.is_some()
        || a.verify_new
    {
        bail!("scheduled verification needs --verify-at");
    }
    if let Some(n) = a.max_streams {
        spec["max_streams"] = json!(n);
    }
    if let Some(days) = a.immutable_days {
        spec["immutability"] = json!({ "days": days });
    }
    let mut body = json!({ "name": a.name, "spec": spec });
    if a.encrypt {
        body["encryption"] = json!({ "generate": true });
    } else if let Some(f) = &a.recovery_key_file {
        body["encryption"] = json!({ "recovery_key": secret(f)? });
    } else if let Some(f) = &a.escrow_unlock_file {
        body["encryption"] = json!({ "escrow_passphrase": secret(f)? });
    }
    if let Some(f) = &a.escrow_passphrase_file {
        body["escrow_passphrase"] = json!(secret(f)?);
    }
    Ok(body)
}

/// `backup-store set`의 요청 본문. 일정은 통째로 바꾸므로 주지 않은 칸은 지금 값(`current`)으로 채운다.
fn set_body(a: &StoreSet, current: &Value) -> anyhow::Result<Value> {
    let mut body = json!({});
    let spec = &current["spec"];
    if a.gc_at.is_some() || a.gc_days.is_some() {
        body["gc"] = json!({
            "at": a.gc_at.clone().map_or_else(|| spec["gc"]["at"].clone(), |v| json!(v)),
            "days": match &a.gc_days { Some(d) => days(d)?, None => spec["gc"]["days"].clone() },
        });
    }
    if a.no_verify {
        body["verify"] = Value::Null;
    } else if a.verify_at.is_some()
        || a.verify_days.is_some()
        || a.reverify_days.is_some()
        || a.verify_mode.is_some()
        || a.verify_new.is_some()
    {
        let cur = &spec["verify"];
        let at = a
            .verify_at
            .clone()
            .map(|v| json!(v))
            .or_else(|| cur["schedule"]["at"].as_str().map(|s| json!(s)))
            .context("scheduled verification is off; give --verify-at")?;
        body["verify"] = json!({
            "schedule": {
                "at": at,
                "days": match &a.verify_days { Some(d) => days(d)?, None => cur["schedule"]["days"].as_array().map_or_else(|| json!([]), |d| json!(d)) },
            },
            "reverify_days": a.reverify_days.map_or_else(|| cur["reverify_days"].as_u64().map_or(json!(30), |n| json!(n)), |n| json!(n)),
            "mode": a.verify_mode.map_or_else(|| cur["mode"].as_str().map_or(json!("full"), |m| json!(m)), |m| json!(mode(m))),
            "verify_new": a.verify_new.unwrap_or_else(|| cur["verify_new"].as_bool().unwrap_or(false)),
        });
    }
    if let Some(n) = a.max_streams {
        body["max_streams"] = json!(n);
    }
    if let Some(id) = &a.access_key_id {
        let file = a
            .secret_key_file
            .as_ref()
            .context("--secret-key-file is required")?;
        body["s3_credentials"] = json!({ "access_key_id": id, "secret_access_key": secret(file)? });
    }
    if let Some(f) = &a.ca_file {
        body["ca_pem"] = json!(
            std::fs::read_to_string(f).with_context(|| format!("cannot read {}", f.display()))?
        );
    } else if a.no_ca {
        body["ca_pem"] = Value::Null;
    }
    if let Some(days) = a.immutable_days {
        body["immutability"] = json!({ "days": days });
    }
    Ok(body)
}

const STORE_HEADERS: &[&str] = &[
    "NAME",
    "BACKEND",
    "ENCRYPTED",
    "SNAPSHOTS",
    "STORED",
    "DEDUP",
    "LAST-GC",
    "LAST-VERIFY",
    "IMMUTABLE",
    "PROTECTION",
    "PHASE",
];

/// S3 버킷 보호(`status.protection`)를 짧게: `compliance 30d`·`governance 30d`·`versioned`·`unversioned`, 경고가 있으면
/// 끝에 ` (!)`. 읽은 적이 없으면(로컬 저장소 포함) `-`.
fn protection_cell(p: &Value) -> String {
    if p.is_null() {
        return "-".into();
    }
    let mut t = match (p["versioning"].as_str(), p["object_lock_mode"].as_str()) {
        (_, Some(mode)) if mode != "unknown" => match p["object_lock_days"].as_u64() {
            Some(d) => format!("{mode} {d}d"),
            None => mode.to_string(),
        },
        (Some("enabled"), _) => "versioned".into(),
        (Some("unknown"), _) => "unknown".into(),
        _ => "unversioned".into(),
    };
    if p["warning"].is_string() {
        t.push_str(" (!)");
    }
    t
}

/// `backup-store list`의 한 행. DEDUP은 논리 바이트 ÷ 저장 바이트(마지막 GC가 잰 것). IMMUTABLE은 잠금 정책 날 수,
/// PROTECTION은 S3 버킷이 스스로 강제하는 보호(계획 78).
fn store_row(s: &Value) -> Vec<String> {
    let backend = &s["spec"]["backend"];
    let backend = if let Some(p) = backend["pool"].as_str() {
        format!("pool:{p}")
    } else {
        let s3 = &backend["s3"];
        let mut t = format!("s3:{}", cell(&s3["bucket"]));
        if let Some(p) = s3["prefix"].as_str() {
            t.push('/');
            t.push_str(p.trim_end_matches('/'));
        }
        t
    };
    let mut encrypted = s["spec"]["encryption"]["fingerprint"]
        .as_str()
        .map_or_else(|| "no".into(), |f| f.chars().take(11).collect::<String>());
    if s["spec"]["read_only"] == true {
        encrypted.push_str(" (ro)");
    }
    let usage = &s["status"]["usage"];
    let dedup = match (
        usage["logical_bytes"].as_u64(),
        usage["stored_bytes"].as_u64(),
    ) {
        (Some(l), Some(st)) if st > 0 => format!("{:.1}x", l as f64 / st as f64),
        _ => "-".into(),
    };
    let when = |v: &Value| {
        v["finished_at"]
            .as_i64()
            .map_or_else(|| "-".to_string(), crate::cli::unix_time)
    };
    let gc = &s["status"]["last_gc"];
    let gc = if gc.is_null() {
        "-".into()
    } else if gc["error"].is_string() {
        format!("{} (failed)", when(gc))
    } else {
        when(gc)
    };
    let v = &s["status"]["last_verify"];
    let verify = if v.is_null() {
        "-".into()
    } else if v["bad"].as_u64().unwrap_or(0) > 0 || v["error"].is_string() {
        format!("{} ({} bad)", when(v), v["bad"].as_u64().unwrap_or(0))
    } else {
        when(v)
    };
    vec![
        cell(&s["name"]),
        backend,
        encrypted,
        usage["snapshots"]
            .as_u64()
            .map_or_else(|| "-".into(), |n| n.to_string()),
        if usage["stored_bytes"].is_u64() {
            bytes(&usage["stored_bytes"])
        } else {
            "-".into()
        },
        dedup,
        gc,
        verify,
        s["spec"]["immutability"]["days"]
            .as_u64()
            .map_or_else(|| "-".into(), |d| format!("{d}d")),
        protection_cell(&s["status"]["protection"]),
        cell(&s["status"]["phase"]),
    ]
}

/// 유닉스 초를 RFC 3339로(`2026-11-29T00:00:00Z`)
pub(crate) fn rfc3339(secs: u64) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|s| time::OffsetDateTime::from_unix_timestamp(s).ok())
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| secs.to_string())
}

/// 연결 확인의 버킷 보호 줄(`protection` — S3가 아니거나 읽지 못하면 없음)
fn protection_lines(p: &Value) -> Vec<String> {
    if p.is_null() {
        return Vec::new();
    }
    let lock = match (
        p["object_lock_mode"].as_str(),
        p["object_lock_days"].as_u64(),
    ) {
        (Some(mode), Some(d)) => format!("object lock {mode} {d} days"),
        (Some(mode), None) => format!("object lock {mode}"),
        (None, _) => "no default object lock retention".into(),
    };
    let mut lines = vec![format!(
        "bucket protection: versioning {}, {lock}",
        cell(&p["versioning"])
    )];
    if let Some(w) = p["warning"].as_str() {
        lines.extend(w.split("; ").map(|w| format!("warning: {w}")));
    }
    lines
}

/// 되돌리기 결과(`status.last_recover`)를 사람이 읽는 줄로
fn recover_lines(store: &str, r: &Value) -> Vec<String> {
    let s = &r["summary"];
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let at = rfc3339(n(&r["before"]));
    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .map(|n| n.as_str().unwrap_or_default().to_string())
            .collect()
    };
    let (missing, revived) = (names(&s["backups_missing"]), names(&s["backups_revived"]));
    let mut lines = if r["dry_run"] == true {
        vec![format!(
            "dry run: recovering backup store {store} to {at} would restore {} and hide {} of {} keys",
            n(&s["restore"]),
            n(&s["hide"]),
            n(&s["keys"])
        )]
    } else {
        vec![format!(
            "backup store {store} recovered to {at}: restored {} and hid {} of {} keys; {} backup(s) came back, {} are no longer in the store",
            n(&s["restore"]),
            n(&s["hide"]),
            n(&s["keys"]),
            n(&r["backups_created"]),
            n(&r["backups_failed"])
        )]
    };
    // 이 클러스터의 Backup이 가진 스냅샷은 가리지 않는다(리뷰 1).
    if n(&s["skipped_owned"]) > 0 {
        lines.push(format!(
            "kept {} key(s) of backups this cluster still has",
            n(&s["skipped_owned"])
        ));
    }
    if !revived.is_empty() {
        lines.push(format!("revived (failed → ready): {}", revived.join(", ")));
    }
    if !missing.is_empty() {
        let verb = if r["dry_run"] == true {
            "would be missing from the store"
        } else {
            "missing from the store (locked ones stay ready)"
        };
        lines.push(format!("{verb}: {}", missing.join(", ")));
    }
    for k in s["sample"].as_array().into_iter().flatten() {
        lines.push(format!("  {} {}", cell(&k["action"]), cell(&k["key"])));
    }
    if r["dry_run"] == true {
        lines.push(format!(
            "recover with `orbivisorctl backup-store recover {store} --before {at} --confirm {store}`"
        ));
    } else {
        lines.push(format!(
            "verify the backups now: `orbivisorctl backup-store verify {store} --wait`"
        ));
    }
    lines
}

/// Task를 만든 응답을 알리고 `wait`이면 끝날 때까지 기다린다.
async fn started(
    client: &Client,
    task: &Value,
    wait: bool,
    what: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let id = cell(&task["id"]);
    if wait {
        let done = client.wait_task_for(task, BACKUP_WAIT).await?;
        match done["status"]["error"].as_str() {
            Some(w) => writeln!(out, "{what} done: {w}")?,
            None => writeln!(out, "{what} done")?,
        }
    } else {
        writeln!(
            out,
            "{what} started (task {id}); follow it with `orbivisorctl task get {id}`"
        )?;
    }
    Ok(())
}

pub(crate) async fn backup_store(
    client: &Client,
    cmd: BackupStoreCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        BackupStoreCmd::Create(a) => {
            confirm_policy(
                "backup store",
                &a.name,
                None,
                a.immutable_days,
                a.confirm.as_deref(),
            )?;
            let body = create_body(&a)?;
            let created = client.post("/backup-stores", &body).await?;
            if json_out {
                print_json(out, &created)?;
            }
            // 복구 키는 초기화를 기다리기 전에 보인다(초기화가 실패해도 키는 이미 리소스에 있다).
            if let Some(key) = created["recovery_key"].as_str()
                && !json_out
            {
                writeln!(out, "recovery key: {key}")?;
                writeln!(
                    out,
                    "store it now; backups in this store cannot be recovered without it"
                )?;
            }
            client
                .wait_task_for(&created["task"], BACKUP_WAIT)
                .await
                .with_context(|| format!("backup store {} was not initialized", a.name))?;
            if !json_out {
                writeln!(out, "backup store {} created", a.name)?;
            }
        }
        BackupStoreCmd::List => {
            let list = client.get("/backup-stores").await?;
            let items = list["items"].as_array().cloned().unwrap_or_default();
            if json_out {
                print_json(out, &Value::Array(items))?;
            } else {
                let rows: Vec<_> = items.iter().map(store_row).collect();
                table(out, STORE_HEADERS, &rows)?;
            }
        }
        BackupStoreCmd::Get { store } => {
            print_json(
                out,
                &client
                    .get(&format!("/backup-stores/{}", seg(&store)))
                    .await?,
            )?;
        }
        BackupStoreCmd::Set(a) => {
            let path = format!("/backup-stores/{}", seg(&a.store));
            let current = client.get(&path).await?;
            let old = current["spec"]["immutability"]["days"]
                .as_u64()
                .map(|d| d as u32);
            confirm_policy(
                "backup store",
                &a.store,
                old,
                a.immutable_days,
                a.confirm.as_deref(),
            )?;
            let body = set_body(&a, &current)?;
            let s = client.patch(&path, &body).await?;
            if json_out {
                print_json(out, &s)?;
            } else {
                writeln!(out, "backup store {} updated", a.store)?;
            }
        }
        BackupStoreCmd::Delete { store } => {
            client
                .delete(&format!("/backup-stores/{}", seg(&store)))
                .await?;
            writeln!(
                out,
                "backup store {store} deleted; its data is left at the store location"
            )?;
        }
        BackupStoreCmd::Gc { store, wait } => {
            let task = client
                .post(
                    &format!("/backup-stores/{}/actions/gc", seg(&store)),
                    &json!({}),
                )
                .await?;
            started(
                client,
                &task,
                wait,
                &format!("GC of backup store {store}"),
                out,
            )
            .await?;
        }
        BackupStoreCmd::Verify {
            store,
            backups,
            wait,
        } => {
            let task = client
                .post(
                    &format!("/backup-stores/{}/actions/verify", seg(&store)),
                    &json!({ "backups": backups }),
                )
                .await?;
            started(
                client,
                &task,
                wait,
                &format!("verification of backup store {store}"),
                out,
            )
            .await?;
        }
        BackupStoreCmd::Check { store } => {
            let c = client
                .post(
                    &format!("/backup-stores/{}/actions/check", seg(&store)),
                    &json!({}),
                )
                .await?;
            if json_out {
                print_json(out, &c)?;
            } else {
                if c["checked_here"] == true {
                    match c["error"].as_str() {
                        None => writeln!(out, "this node: ok")?,
                        Some(e) => writeln!(out, "this node: {e}")?,
                    }
                } else {
                    writeln!(out, "this node: does not use the store")?;
                }
                let rows: Vec<Vec<String>> = c["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| {
                        vec![
                            cell(&n["name"]),
                            if n["ok"] == true { "yes" } else { "no" }.into(),
                            n["checked_at"]
                                .as_i64()
                                .map_or_else(|| "-".into(), crate::cli::unix_time),
                            n["error"].as_str().unwrap_or("-").to_string(),
                        ]
                    })
                    .collect();
                table(out, &["NODE", "REACHES", "CHECKED", "ERROR"], &rows)?;
                for line in protection_lines(&c["protection"]) {
                    writeln!(out, "{line}")?;
                }
            }
        }
        BackupStoreCmd::Recover {
            store,
            before,
            dry_run,
            confirm,
        } => {
            if let Some(c) = &confirm
                && *c != store
            {
                bail!("--confirm {c:?} does not match the backup store name {store:?}");
            }
            let task = client
                .post(
                    &format!("/backup-stores/{}/actions/recover", seg(&store)),
                    &json!({ "before": before, "dry_run": dry_run }),
                )
                .await?;
            let done = client.wait_task_for(&task, BACKUP_WAIT).await?;
            let s = client
                .get(&format!("/backup-stores/{}", seg(&store)))
                .await?;
            let r = &s["status"]["last_recover"];
            if r["task"] != task["id"] && json_out {
                // 결과가 다른 Task의 것이면(곧이어 다른 되돌리기) JSON은 끝난 Task 그대로(리뷰 1 C 작음 7)
                print_json(out, &done)?;
            } else if r["task"] != task["id"] {
                // 결과가 다른 Task의 것이면(곧이어 다른 되돌리기) Task의 문구만 보인다.
                writeln!(
                    out,
                    "{}",
                    done["status"]["error"]
                        .as_str()
                        .unwrap_or("backup store recover done")
                )?;
            } else if json_out {
                print_json(out, r)?;
            } else {
                for line in recover_lines(&store, r) {
                    writeln!(out, "{line}")?;
                }
            }
        }
        BackupStoreCmd::Scan { store, wait } => {
            let task = client
                .post(
                    &format!("/backup-stores/{}/actions/scan", seg(&store)),
                    &json!({}),
                )
                .await?;
            started(
                client,
                &task,
                wait,
                &format!("scan of backup store {store}"),
                out,
            )
            .await?;
        }
        BackupStoreCmd::TakeOver { store, force } => {
            client
                .post(
                    &format!("/backup-stores/{}/actions/take-over", seg(&store)),
                    &json!({ "force": force }),
                )
                .await?;
            writeln!(out, "backup store {store} is now owned by this cluster")?;
        }
        BackupStoreCmd::Key {
            cmd: KeyCmd::Export { store },
        } => {
            let k = client
                .post(
                    &format!("/backup-stores/{}/key/export", seg(&store)),
                    &json!({}),
                )
                .await?;
            writeln!(out, "{}", cell(&k["recovery_key"]))?;
        }
        BackupStoreCmd::Key {
            cmd:
                KeyCmd::Escrow {
                    store,
                    passphrase_file,
                    force,
                    confirm,
                },
        } => {
            let mut body = json!({ "passphrase": secret(&passphrase_file)? });
            if force {
                body["force"] = json!(true);
                body["confirm"] = json!(confirm);
            }
            client
                .post(&format!("/backup-stores/{}/key/escrow", seg(&store)), &body)
                .await?;
            writeln!(
                out,
                "the key of backup store {store} is escrowed in the store"
            )?;
        }
    }
    Ok(())
}

/// `backup verify B`: 저장소의 검증 Task. 기다리면 결과(`status.verify`)를 보인다.
pub(crate) async fn backup_verify(
    client: &Client,
    backup: &str,
    wait: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let task = client
        .post(
            &format!("/backups/{}/actions/verify", seg(backup)),
            &json!({}),
        )
        .await?;
    if !wait {
        return started(
            client,
            &task,
            false,
            &format!("verification of backup {backup}"),
            out,
        )
        .await;
    }
    client.wait_task_for(&task, BACKUP_WAIT).await?;
    let b = client.get(&format!("/backups/{}", seg(backup))).await?;
    let v = &b["status"]["verify"];
    match v["state"].as_str() {
        Some("ok") => writeln!(out, "backup {backup} verified: ok")?,
        Some(state) => writeln!(
            out,
            "backup {backup} verified: {state} ({} bad chunks{})",
            v["bad_chunks"].as_u64().unwrap_or(0),
            v["error"]
                .as_str()
                .map(|e| format!(", {e}"))
                .unwrap_or_default()
        )?,
        None => writeln!(out, "backup {backup} was not verified")?,
    }
    Ok(())
}

/// 잠금 열(LOCKED, 계획 78): 지금 잠겼으면 끝나는 날(UTC `2026-12-30`), 아니면 `-`
pub(crate) fn lock_cell(b: &Value, now: u64) -> String {
    match b["status"]["lock"]["until"].as_u64() {
        Some(until) if until > now => i64::try_from(until)
            .ok()
            .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
            .map_or_else(|| until.to_string(), |t| t.date().to_string()),
        _ => "-".into(),
    }
}

/// 의심 열(SUSPECT, 계획 78): 의심이면 `yes`, 오탐으로 표시했으면 `dismissed`, 아니면 `-`
pub(crate) fn suspect_cell(b: &Value) -> String {
    let s = &b["status"]["suspicion"];
    if s.is_null() {
        "-".into()
    } else if s["dismissed_at"].is_null() {
        "yes".into()
    } else {
        "dismissed".into()
    }
}

/// `backup lock B (--days N | --until T) --confirm B`: 손 잠금을 걸거나 늘린다(계획 78). 잠금은 앞당기거나 풀 수 없으므로
/// 백업 이름을 다시 적어야 한다.
pub(crate) async fn backup_lock(
    client: &Client,
    backup: &str,
    days: Option<u32>,
    until: Option<u64>,
    confirm: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    if confirm != backup {
        bail!("--confirm {confirm:?} does not match the backup name {backup:?}");
    }
    let body = match (days, until) {
        (Some(d), _) => json!({ "days": d }),
        (None, Some(t)) => json!({ "until": t }),
        (None, None) => bail!("give --days or --until"),
    };
    let b = client
        .post(&format!("/backups/{}/actions/lock", seg(backup)), &body)
        .await?;
    if json_out {
        return Ok(print_json(out, &b)?);
    }
    let lock = &b["status"]["lock"];
    let until = lock["until"]
        .as_i64()
        .map_or_else(|| "-".into(), crate::cli::unix_time);
    // 까닭이 있으면 그것만(손 잠금의 까닭은 이미 `manual by …`다 — 리뷰 1 C 작음 7)
    let why = match lock["reason"].as_str() {
        Some(r) => r.to_string(),
        None => cell(&lock["source"]),
    };
    writeln!(
        out,
        "backup {backup} is locked until {until} ({why}); nobody can delete it or shorten the lock before then"
    )?;
    Ok(())
}

/// `backup dismiss-suspicion B`: 의심 백업을 오탐으로 표시한다(계획 78).
pub(crate) async fn backup_dismiss_suspicion(
    client: &Client,
    backup: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let b = client
        .post(
            &format!("/backups/{}/actions/dismiss-suspicion", seg(backup)),
            &json!({}),
        )
        .await?;
    if json_out {
        return Ok(print_json(out, &b)?);
    }
    writeln!(
        out,
        "backup {backup} is marked as a false positive; its alert clears and it counts as a usual backup again"
    )?;
    Ok(())
}

/// `backup convert B --store S` 또는 `--all-in-pool P --store S`: 옛 풀 백업을 저장소로 옮긴다(원본은 남는다). 풀 전체는
/// `ready` 백업을 만든 차례로 하나씩(이미 옮긴 것은 건너뛴다).
pub(crate) async fn backup_convert(
    client: &Client,
    backup: Option<&str>,
    all_in_pool: Option<&str>,
    store: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let names: Vec<String> = match (backup, all_in_pool) {
        (Some(b), None) => vec![b.to_string()],
        (None, Some(pool)) => {
            let list = client.get("/backups").await?;
            let mut mine: Vec<Value> = crate::cli::items(&list)
                .into_iter()
                .filter(|b| b["spec"]["pool"] == pool && b["status"]["phase"] == "ready")
                .collect();
            mine.sort_by_key(|b| (b["status"]["created_at"].as_u64(), cell(&b["id"])));
            mine.iter().map(|b| cell(&b["name"])).collect()
        }
        _ => bail!("give a backup or --all-in-pool"),
    };
    let mut failed = 0;
    for name in &names {
        let r = client
            .post(
                &format!("/backups/{}/actions/convert", seg(name)),
                &json!({ "store": store }),
            )
            .await;
        let task = match r {
            Ok(task) => task,
            Err(e)
                if all_in_pool.is_some() && e.to_string().contains("already in backup store") =>
            {
                writeln!(out, "backup {name}: already in store {store}")?;
                continue;
            }
            Err(e) if all_in_pool.is_some() => {
                writeln!(out, "backup {name}: {e}")?;
                failed += 1;
                continue;
            }
            Err(e) => return Err(e),
        };
        match client.wait_task_for(&task, BACKUP_WAIT).await {
            Ok(_) => writeln!(
                out,
                "backup {name} moved to store {store} (the original is kept; delete it when done)"
            )?,
            Err(e) if all_in_pool.is_some() => {
                writeln!(out, "backup {name}: {e}")?;
                failed += 1;
            }
            Err(e) => return Err(e),
        }
    }
    if failed > 0 {
        bail!("{failed} of {} backup(s) could not be moved", names.len());
    }
    Ok(())
}

/// `backup copy B --store S`: 다른 저장소로 복사한다(없는 청크만).
pub(crate) async fn backup_copy(
    client: &Client,
    backup: &str,
    store: &str,
    wait: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let task = client
        .post(
            &format!("/backups/{}/actions/copy", seg(backup)),
            &json!({ "store": store }),
        )
        .await?;
    started(
        client,
        &task,
        wait,
        &format!("copy of backup {backup} to store {store}"),
        out,
    )
    .await
}

/// `vm live-restore status|cancel`
pub(crate) async fn live_restore(
    client: &Client,
    cmd: LiveRestoreCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        LiveRestoreCmd::Status { vm } => {
            let v = client.get(&format!("/vms/{}", seg(&vm))).await?;
            let lr = &v["status"]["live_restore"];
            if json_out {
                return Ok(print_json(out, lr)?);
            }
            if lr.is_null() {
                writeln!(out, "vm {vm} is not being live-restored")?;
                return Ok(());
            }
            let (done, total) = (
                lr["done_bytes"].as_u64().unwrap_or(0),
                lr["total_bytes"].as_u64().unwrap_or(0),
            );
            let pct = if total > 0 {
                format!(" {:.0}%", done as f64 * 100.0 / total as f64)
            } else {
                String::new()
            };
            writeln!(
                out,
                "vm {vm}: {}{pct} ({} of {}){}",
                cell(&lr["phase"]),
                bytes(&json!(done)),
                bytes(&json!(total)),
                lr["error"]
                    .as_str()
                    .map(|e| format!(" — {e}"))
                    .unwrap_or_default()
            )?;
        }
        LiveRestoreCmd::Cancel { vm, discard } => {
            if !discard {
                bail!(
                    "cancelling deletes the VM, its new disks and what the guest wrote; confirm with --discard"
                );
            }
            let task = client
                .post(
                    &format!("/vms/{}/live-restore/cancel", seg(&vm)),
                    &json!({ "discard": true }),
                )
                .await?;
            writeln!(
                out,
                "live restore of vm {vm} is being cancelled (task {})",
                cell(&task["id"])
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: BackupStoreCmd,
    }

    #[test]
    fn create_reads_secrets_from_files_and_builds_the_schedule() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("key");
        std::fs::write(&key, "s3cr3t\n").unwrap();
        let pass = dir.path().join("pass");
        std::fs::write(&pass, "correct horse battery\n").unwrap();
        let t = T::try_parse_from([
            "t",
            "create",
            "s3",
            "--s3-endpoint",
            "https://s3.example.com",
            "--bucket",
            "bk1",
            "--prefix",
            "orbi",
            "--path-style",
            "--access-key-id",
            "AKID",
            "--secret-key-file",
            key.to_str().unwrap(),
            "--encrypt",
            "--escrow-passphrase-file",
            pass.to_str().unwrap(),
            "--verify-at",
            "06:00",
            "--verify-days",
            "sun",
            "--verify-new",
        ])
        .unwrap();
        let BackupStoreCmd::Create(a) = t.cmd else {
            panic!()
        };
        let body = create_body(&a).unwrap();
        assert_eq!(body["spec"]["backend"]["s3"]["secret_access_key"], "s3cr3t");
        assert_eq!(body["spec"]["backend"]["s3"]["path_style"], true);
        assert_eq!(body["encryption"], json!({ "generate": true }));
        assert_eq!(body["escrow_passphrase"], "correct horse battery");
        assert_eq!(
            body["spec"]["verify"],
            json!({ "schedule": { "at": "06:00", "days": ["sun"] }, "verify_new": true })
        );
        // 백엔드는 하나, 키 고르기도 하나
        assert!(T::try_parse_from(["t", "create", "x"]).is_err());
        assert!(
            T::try_parse_from([
                "t",
                "create",
                "x",
                "--pool",
                "bk",
                "--encrypt",
                "--recovery-key-file",
                "k"
            ])
            .is_err()
        );
    }

    #[test]
    fn list_rows_show_backend_key_and_dedup() {
        let s = json!({
            "name": "st", "spec": { "backend": { "s3": { "bucket": "bk1", "prefix": "orbi/" } },
                                    "encryption": { "fingerprint": "ab:cd:ef:01:23:45:67:89:aa:bb:cc:dd:ee:ff:00:11" } },
            "status": { "phase": "ready", "usage": { "snapshots": 3, "stored_bytes": 1073741824u64,
                        "logical_bytes": 4294967296u64, "chunks": 10, "measured_at": 1 } }
        });
        let row = store_row(&s);
        assert_eq!(row[1], "s3:bk1/orbi");
        assert_eq!(row[2], "ab:cd:ef:01");
        assert_eq!(row[3], "3");
        assert_eq!(row[5], "4.0x");
        assert_eq!(row[8], "-");
        assert_eq!(row[9], "-");
        assert_eq!(row[10], "ready");
        // 계획 78: 잠금 정책과 버킷 보호
        let mut s = s;
        s["spec"]["immutability"] = json!({ "days": 30 });
        s["status"]["protection"] = json!({ "versioning": "enabled", "object_lock_mode": "compliance",
                                            "object_lock_days": 30, "checked_at": 1 });
        let row = store_row(&s);
        assert_eq!(row[8..10], ["30d", "compliance 30d"]);
        s["status"]["protection"] = json!({ "versioning": "suspended", "checked_at": 1,
            "warning": "bucket versioning is off: deletes are final; no default object lock retention: versions can be deleted by anyone with the key" });
        assert_eq!(store_row(&s)[9], "unversioned (!)");
        assert_eq!(
            protection_lines(&s["status"]["protection"]),
            [
                "bucket protection: versioning suspended, no default object lock retention",
                "warning: bucket versioning is off: deletes are final",
                "warning: no default object lock retention: versions can be deleted by anyone with the key"
            ]
        );
        assert!(protection_lines(&Value::Null).is_empty());
    }

    /// 계획 78: `--immutable-days`는 만들기에서 `spec.immutability`, 바꾸기에서 `immutability`로 간다.
    #[test]
    fn immutable_days_become_the_lock_policy() {
        let t = T::try_parse_from([
            "t",
            "create",
            "st",
            "--pool",
            "bk",
            "--immutable-days",
            "30",
        ])
        .unwrap();
        let BackupStoreCmd::Create(a) = t.cmd else {
            panic!()
        };
        assert_eq!(
            create_body(&a).unwrap()["spec"]["immutability"],
            json!({ "days": 30 })
        );
        let t = T::try_parse_from(["t", "set", "st", "--immutable-days", "60"]).unwrap();
        let BackupStoreCmd::Set(a) = t.cmd else {
            panic!()
        };
        assert_eq!(
            set_body(&a, &json!({ "spec": {} })).unwrap(),
            json!({ "immutability": { "days": 60 } })
        );
        // `--confirm`은 정책과 함께만 받는다.
        assert!(
            T::try_parse_from(["t", "set", "st", "--max-streams", "4", "--confirm", "st"]).is_err()
        );
        assert!(
            T::try_parse_from([
                "t",
                "set",
                "st",
                "--immutable-days",
                "60",
                "--confirm",
                "st"
            ])
            .is_ok()
        );
    }

    /// 리뷰 1 C I1: 정책을 켜거나 늘릴 때만 `--confirm`(대상 이름)이 든다. 같거나 줄이면(서버가 거절) 묻지 않는다.
    #[test]
    fn raising_a_lock_policy_needs_the_name() {
        let c = |old, new, confirm| confirm_policy("storage pool", "bk", old, new, confirm);
        assert!(c(None, None, None).is_ok());
        let e = c(None, Some(3650), None).unwrap_err().to_string();
        assert!(e.contains("3650 days (about 10.0 years)"), "{e}");
        assert!(
            e.contains("storage pool \"bk\"") && e.ends_with("pass --confirm bk"),
            "{e}"
        );
        let e = c(Some(7), Some(30), None).unwrap_err().to_string();
        assert!(!e.contains("years"), "{e}");
        assert!(c(Some(7), Some(30), Some("bk")).is_ok());
        assert!(
            c(Some(7), Some(30), Some("other"))
                .unwrap_err()
                .to_string()
                .contains("does not match the storage pool name")
        );
        assert!(c(Some(30), Some(30), None).is_ok());
        assert!(c(Some(30), Some(7), None).is_ok());
    }

    /// 계획 79: `key escrow --force`는 `--confirm`(저장소 이름)과 함께만 받고 본문에 둘 다 싣는다.
    #[tokio::test]
    async fn escrow_force_needs_a_confirm() {
        let dir = tempfile::tempdir().unwrap();
        let pass = dir.path().join("pass");
        std::fs::write(&pass, "correct horse battery\n").unwrap();
        let p = pass.to_str().unwrap();
        let parse = |args: &[&str]| {
            let mut argv = vec!["t", "key", "escrow", "st", "--passphrase-file", p];
            argv.extend_from_slice(args);
            T::try_parse_from(argv).map(|t| t.cmd)
        };
        assert!(parse(&["--force"]).is_err());
        assert!(parse(&["--confirm", "st"]).is_err());
        for (args, body) in [
            (&[][..], json!({ "passphrase": "correct horse battery" })),
            (
                &["--force", "--confirm", "st"][..],
                json!({ "passphrase": "correct horse battery", "force": true, "confirm": "st" }),
            ),
        ] {
            let (client, seen) = crate::fake_api::fake_api(|_, _| (204, json!(null))).await;
            let mut out = Vec::new();
            backup_store(&client, parse(args).unwrap(), false, &mut out)
                .await
                .unwrap();
            let seen = seen.lock().unwrap();
            assert_eq!(
                seen[0].line,
                "POST /api/v1/backup-stores/st/key/escrow HTTP/1.1"
            );
            assert_eq!(seen[0].body, body);
        }
    }

    /// 계획 78: `backup-store recover`는 미리 보기가 아니면 --confirm(저장소 이름)이 있어야 하고, Task를 기다린 뒤 저장소의
    /// `status.last_recover`를 보인다.
    #[tokio::test]
    async fn recover_waits_and_shows_the_result() {
        let parse = |args: &[&str]| {
            let mut argv = vec!["t", "recover", "st", "--before", "2026-11-29T00:00:00Z"];
            argv.extend_from_slice(args);
            T::try_parse_from(argv).map(|t| t.cmd)
        };
        assert!(parse(&[]).is_err());
        assert!(parse(&["--dry-run"]).is_ok());
        assert!(parse(&["--confirm", "st"]).is_ok());
        assert!(T::try_parse_from(["t", "recover", "st", "--dry-run"]).is_err());

        let run = |dry_run: bool, confirm: Option<&'static str>| async move {
            let (client, seen) = crate::fake_api::fake_api(move |method, path| match (method, path) {
                ("POST", _) => (202, json!({ "id": "t1", "spec": {}, "status": { "state": "pending" } })),
                ("GET", "/api/v1/tasks/t1") => (200, json!({ "id": "t1", "status": { "state": "succeeded" } })),
                _ => (
                    200,
                    json!({ "name": "st", "status": { "last_recover": {
                        "task": "t1", "before": 1_795_910_400u64, "dry_run": dry_run, "started_at": 1, "finished_at": 2,
                        "summary": { "keys": 40, "restore": 3, "hide": 1, "sample": [
                            { "key": "snapshots/vm/b1/manifest.json", "action": "restore" },
                            { "key": "snapshots/vm/evil/manifest.json", "action": "hide" } ],
                            "skipped_owned": 2, "backups_missing": ["b3", "b4"] },
                        "backups_created": 0, "backups_failed": 1 } } }),
                ),
            })
            .await;
            let mut out = Vec::new();
            let r = backup_store(
                &client,
                BackupStoreCmd::Recover {
                    store: "st".into(),
                    before: 1_795_910_400,
                    dry_run,
                    confirm: confirm.map(str::to_string),
                },
                false,
                &mut out,
            )
            .await;
            (
                r,
                String::from_utf8(out).unwrap(),
                seen.lock().unwrap().clone(),
            )
        };
        let (r, out, seen) = run(true, None).await;
        r.unwrap();
        assert_eq!(
            seen[0].line,
            "POST /api/v1/backup-stores/st/actions/recover HTTP/1.1"
        );
        assert_eq!(
            seen[0].body,
            json!({ "before": 1_795_910_400u64, "dry_run": true })
        );
        assert_eq!(
            seen.last().unwrap().line,
            "GET /api/v1/backup-stores/st HTTP/1.1"
        );
        assert_eq!(
            out,
            "dry run: recovering backup store st to 2026-11-29T00:00:00Z would restore 3 and hide 1 of 40 keys\n\
             kept 2 key(s) of backups this cluster still has\n\
             would be missing from the store: b3, b4\n  \
             restore snapshots/vm/b1/manifest.json\n  hide snapshots/vm/evil/manifest.json\n\
             recover with `orbivisorctl backup-store recover st --before 2026-11-29T00:00:00Z --confirm st`\n"
        );
        let (r, out, _) = run(false, Some("st")).await;
        r.unwrap();
        assert!(
            out.starts_with("backup store st recovered to 2026-11-29T00:00:00Z: restored 3 and hid 1 of 40 keys; 0 backup(s) came back, 1 are no longer in the store\n"),
            "{out}"
        );
        assert!(out.contains("backup-store verify st --wait"), "{out}");
        // 이름이 다르면 보내지 않는다.
        let (r, _, seen) = run(false, Some("other")).await;
        assert!(r.unwrap_err().to_string().contains("does not match"));
        assert!(seen.is_empty());
    }

    #[test]
    fn set_keeps_the_schedule_parts_not_given() {
        let t = T::try_parse_from(["t", "set", "st", "--verify-days", "sat,sun"]).unwrap();
        let BackupStoreCmd::Set(a) = t.cmd else {
            panic!()
        };
        let current = json!({ "spec": { "verify": { "schedule": { "at": "06:00", "days": [] },
                                                     "reverify_days": 10, "mode": "metadata" } } });
        let body = set_body(&a, &current).unwrap();
        assert_eq!(
            body["verify"],
            json!({ "schedule": { "at": "06:00", "days": ["sat", "sun"] }, "reverify_days": 10,
                    "mode": "metadata", "verify_new": false })
        );
        let t = T::try_parse_from(["t", "set", "st", "--no-verify"]).unwrap();
        let BackupStoreCmd::Set(a) = t.cmd else {
            panic!()
        };
        assert_eq!(set_body(&a, &current).unwrap(), json!({ "verify": null }));
    }
}
