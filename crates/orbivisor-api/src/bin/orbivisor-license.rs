//! 구독 키 발급 도구. 패키지에는 넣지 않는다.
//! `orbivisor-license keygen --out <파일>`: 발급용 키 쌍을 만들어 비밀 키를 파일에, 공개 키를 표준 출력에.
//! `orbivisor-license issue --key <파일> --id … --customer … --level … --metric … --quantity … --term … --days …`: 키 문자열을
//! 표준 출력에(기본 `opl2`, `--format opl1`은 옛 형식 — 계획 119 전 빌드의 클러스터용).
//! `orbivisor-license pubkey --key <파일>`: 비밀 키 파일의 공개 키를 표준 출력에.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand, ValueEnum};
use orbivisor_types::subscription::{
    self, KeyError, Level, LicensePayload, LicensePayloadV2, Metric, Term,
};

#[derive(Parser)]
#[command(name = "orbivisor-license", version = orbivisor_types::version::BUILD, about = "Issue Orbivisor subscription keys")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 발급용 Ed25519 키 쌍을 만든다. 비밀 키(PKCS#8 base64)는 --out 파일(0600)에, 공개 키
    /// (ORBIVISOR_LICENSE_KEYS의 항목)는 표준 출력에.
    Keygen {
        /// 비밀 키 파일. 이미 있으면 거절한다.
        #[arg(long)]
        out: PathBuf,
    },
    /// 구독 키를 발급해 표준 출력에 한 줄로 낸다.
    Issue {
        /// keygen이 만든 비밀 키 파일
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long)]
        customer: String,
        #[arg(long, value_enum)]
        level: LevelArg,
        /// 세는 기준(기본 node)
        #[arg(long, value_enum)]
        metric: Option<MetricArg>,
        /// 노드 수나 코어 수
        #[arg(long)]
        quantity: Option<u32>,
        /// `--metric node --quantity N`의 옛 이름
        #[arg(long, conflicts_with_all = ["metric", "quantity"])]
        nodes: Option<u32>,
        /// 형태(기본 subscription)
        #[arg(long, value_enum, default_value = "subscription")]
        term: TermArg,
        /// 구독형의 기간(일, 시작부터). 영구형이면 --support-until 대신 유지보수 기간(일).
        #[arg(long)]
        days: Option<u64>,
        /// 권리가 시작하는 때(YYYY-MM-DD 또는 유닉스 초). 기본은 발급 시각.
        #[arg(long, value_parser = parse_time)]
        starts_at: Option<u64>,
        /// 영구형의 유지보수 끝(YYYY-MM-DD 또는 유닉스 초)
        #[arg(long, value_parser = parse_time)]
        support_until: Option<u64>,
        /// 이 클러스터에서만 유효(설정 › 라이선스의 클러스터 ID)
        #[arg(long)]
        cluster_id: Option<String>,
        /// 이 키가 시작하는 날 내릴 옛 키 id(여러 번 또는 쉼표로)
        #[arg(long, value_delimiter = ',')]
        replaces: Vec<String>,
        /// 키 형식(opl1은 노드 기준 구독형만 — 계획 119 전 빌드의 클러스터용)
        #[arg(long, value_enum, default_value = "opl2")]
        format: FormatArg,
        /// 발급 시각(유닉스 초). 기본은 지금.
        #[arg(long)]
        issued_at: Option<u64>,
    },
    /// 비밀 키 파일의 공개 키(ORBIVISOR_LICENSE_KEYS의 항목)를 표준 출력에 낸다.
    Pubkey {
        /// keygen이 만든 비밀 키 파일
        #[arg(long)]
        key: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum LevelArg {
    Standard,
    Premium,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum MetricArg {
    Node,
    Core,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TermArg {
    Subscription,
    Perpetual,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FormatArg {
    Opl1,
    Opl2,
}

const DAY: u64 = 86_400;

/// `YYYY-MM-DD`(UTC 0시) 또는 유닉스 초
fn parse_time(text: &str) -> Result<u64, String> {
    if let Ok(secs) = text.parse::<u64>() {
        return Ok(secs);
    }
    let bad = || format!("{text:?} is not YYYY-MM-DD or unix seconds");
    let mut parts = text.splitn(3, '-');
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(bad());
    };
    let month = time::Month::try_from(m.parse::<u8>().map_err(|_| bad())?).map_err(|_| bad())?;
    let date = time::Date::from_calendar_date(
        y.parse().map_err(|_| bad())?,
        month,
        d.parse().map_err(|_| bad())?,
    )
    .map_err(|_| bad())?;
    u64::try_from(date.midnight().assume_utc().unix_timestamp()).map_err(|_| bad())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("orbivisor-license: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.cmd {
        Cmd::Keygen { out } => {
            let key = subscription::generate_key().map_err(|e| e.to_string())?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&out)
                .map_err(|e| format!("create {}: {e}", out.display()))?;
            if let Err(e) = writeln!(file, "{}", key.private_key).and_then(|()| file.sync_all()) {
                // 반쯤 쓴 파일을 남기지 않는다(다음 keygen이 거절하지 않게).
                let _ = std::fs::remove_file(&out);
                return Err(format!("write {}: {e}", out.display()));
            }
            println!("{}", key.public_key);
        }
        Cmd::Issue {
            key,
            id,
            customer,
            level,
            metric,
            quantity,
            nodes,
            term,
            days,
            starts_at,
            support_until,
            cluster_id,
            replaces,
            format,
            issued_at,
        } => {
            let (metric, quantity) = match (nodes, quantity) {
                (Some(n), _) => (MetricArg::Node, n),
                (None, Some(q)) => (metric.unwrap_or(MetricArg::Node), q),
                (None, None) => return Err("give --quantity (or --nodes)".into()),
            };
            if quantity < 1 {
                let flag = if nodes.is_some() {
                    "--nodes"
                } else {
                    "--quantity"
                };
                return Err(format!("{flag} must be at least 1"));
            }
            if days == Some(0) {
                return Err("--days must be at least 1".into());
            }
            let issued_at = issued_at.unwrap_or_else(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            });
            let start = starts_at.unwrap_or(issued_at);
            let after_days = |d: u64| start.saturating_add(d.saturating_mul(DAY));
            let (expires_at, support_until) = match term {
                TermArg::Subscription => {
                    if support_until.is_some() {
                        return Err("--support-until is only for --term perpetual".into());
                    }
                    let Some(days) = days else {
                        return Err("give --days for a subscription".into());
                    };
                    (Some(after_days(days)), None)
                }
                TermArg::Perpetual => match (support_until, days) {
                    (Some(_), Some(_)) => {
                        return Err("give --support-until or --days, not both".into());
                    }
                    (Some(s), None) => (None, Some(s)),
                    (None, Some(d)) => (None, Some(after_days(d))),
                    (None, None) => {
                        return Err("give --support-until (or --days) for a perpetual key".into());
                    }
                },
            };
            let level = match level {
                LevelArg::Standard => Level::Standard,
                LevelArg::Premium => Level::Premium,
            };
            let pkcs8 = private_key(&key)?;
            // 키는 이미 풀렸으므로 남는 실패는 발급할 내용의 검사다.
            let invalid = |e: KeyError| match e {
                KeyError::Format(m) => format!("invalid license: {m}"),
                e => e.to_string(),
            };
            let key = if format == FormatArg::Opl1 {
                if metric != MetricArg::Node
                    || term != TermArg::Subscription
                    || starts_at.is_some()
                    || cluster_id.is_some()
                    || !replaces.is_empty()
                {
                    return Err("--format opl1 only issues node subscriptions without --starts-at, --cluster-id or --replaces".into());
                }
                let payload = LicensePayload {
                    id,
                    customer,
                    level,
                    nodes: quantity,
                    issued_at,
                    expires_at: expires_at.unwrap_or_default(),
                };
                subscription::sign(&pkcs8, &payload).map_err(invalid)?
            } else {
                let payload = LicensePayloadV2 {
                    id,
                    customer,
                    level,
                    metric: match metric {
                        MetricArg::Node => Metric::Node,
                        MetricArg::Core => Metric::Core,
                    },
                    quantity,
                    term: match term {
                        TermArg::Subscription => Term::Subscription,
                        TermArg::Perpetual => Term::Perpetual,
                    },
                    issued_at,
                    starts_at,
                    expires_at,
                    support_until,
                    cluster_id,
                    replaces,
                };
                subscription::sign_v2(&pkcs8, &payload).map_err(invalid)?
            };
            println!("{key}");
        }
        Cmd::Pubkey { key } => {
            let pkcs8 = private_key(&key)?;
            println!(
                "{}",
                subscription::public_key(&pkcs8).map_err(|e| e.to_string())?
            );
        }
    }
    Ok(())
}

/// 비밀 키 파일을 읽어 Ed25519 키인지까지 확인한 PKCS#8 바이트
fn private_key(path: &Path) -> Result<Vec<u8>, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let bad = |e: KeyError| match e {
        KeyError::Format(m) => format!("{}: {m}", path.display()),
        e => e.to_string(),
    };
    let pkcs8 = subscription::decode_private_key(&text).map_err(bad)?;
    subscription::public_key(&pkcs8).map_err(bad)?;
    Ok(pkcs8)
}
