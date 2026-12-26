//! BMC 읽기 일정(계획 82-5 §7.3). 노드가 자기 BMC를 관리망으로 읽는다: Redfish는 롤업 60초, 상세(전원 공급 장치·팬·
//! 온도·저장 장치)는 10분마다 또는 롤업이 바뀔 때, 이벤트 기록은 5분마다. IPMI over LAN은 센서 60초·이벤트 기록 5분
//! (세션은 명령마다 닫힌다 — `ipmitool`이 한 번 돌고 끝난다). 한 BMC에 동시에 요청 하나다: 읽기 작업은 하나만 돌고,
//! 연결 시험(`hardware-settings/test`)도 같은 자물쇠([`super::Shared::bmc_lock`])를 잡는다. 실패하면 1분 → 2 → 4 … 10분까지
//! 물러나고, 세 번 이어 실패하면 닿지 않음이다. Redfish는 롤업을 읽으면 닿는 것이다 — 상세·기록을 읽지 못하면 그 원천
//! 칸에만 적는다(계획 82 리뷰 1 B3). 설정이 바뀌거나 그만 읽으면(`Drop`·[`BmcWatch::pause`]) 도는 읽기를 취소한다.
//! 비밀번호는 IPMI면 `IPMI_PASSWORD` 환경 변수, Redfish면 Basic 인증에만 쓴다.
//!
//! 계획 93-1: 회차(60초)마다 노드 전체 전력도 읽는다 — Redfish는 [`redfish::Reader::power`](보통 요청 하나), IPMI는
//! `dcmi power reading`(하지 않는 BMC면 SDR W 센서). Redfish 전력은 남은 요청이 [`POWER_RESERVE`]보다 많을 때만 읽어
//! 예산에 닿으면 전력이 먼저 미뤄진다(롤업·상세 먼저). 전력 읽기의 실패는 BMC 닿음을 바꾸지 않는다.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_types::fence::IpmiFence;
use orbivisor_types::hardware::{
    BmcKind, BmcState, BmcTest, ComponentKind, Health, MAX_REASON, Reading, Redundancy, SourceKind,
    clip,
};
use orbivisor_types::node_hardware::Bmc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::command::{self, CommandError};
use super::{ipmi, redfish};

const ROLLUP_EVERY: Duration = Duration::from_secs(60);
const DETAIL_EVERY: Duration = Duration::from_secs(600);
const LOGS_EVERY: Duration = Duration::from_secs(300);
/// 물러남의 처음과 끝
const BACKOFF_FIRST: Duration = Duration::from_secs(60);
const BACKOFF_MAX: Duration = Duration::from_secs(600);
/// 이만큼 이어 실패하면 닿지 않음
const UNREACHABLE_AFTER: u32 = 3;
/// Redfish 요청 하나·`ipmitool` 한 번의 시한
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// 상세·기록을 읽기 전에 남아 있어야 할 요청 수(롤업 몫을 남긴다)
const DETAIL_RESERVE: usize = 20;
const LOGS_RESERVE: usize = 5;
/// 전력을 읽기 전에 남아 있어야 할 요청 수 — 상세의 몫보다 커서 예산에 닿으면 전력이 먼저 멈춘다(상세를 굶기지 않음).
const POWER_RESERVE: usize = DETAIL_RESERVE + 10;

/// 한 번 읽은 결과
#[derive(Debug, Default)]
pub struct Read {
    /// BMC가 준 부품(상세·센서를 읽었을 때만 — None이면 지난 것을 둔다)
    pub readings: Option<Vec<Reading>>,
    pub psu_redundancy: Option<Option<Redundancy>>,
    /// 새 이벤트(`warning` 이상)
    pub events: Vec<(Health, String)>,
    pub rollup: Option<Health>,
    /// 롤업은 읽었지만 상세·기록을 읽지 못한 이유(BMC는 닿는 것이다 — 원천 칸에만 적는다)
    pub partial: Option<String>,
    /// 상세나 기록을 읽어 보았다(아니면 `partial`은 지난 것을 둔다 — 롤업만 읽은 회차가 지우지 않게).
    pub tried: bool,
    /// 노드 전체 전력(읽어 보았을 때만 — 값이 없으면 `Ok(None)`)
    pub power: Option<Result<Option<f64>, String>>,
}

/// 읽기 세션(찾은 경로·본 기록·요청 수를 기억한다)
enum Session {
    Redfish(Box<redfish::Reader>),
    Ipmi {
        ipmi: IpmiFence,
        bin: Option<PathBuf>,
        sel_last: Option<u64>,
        /// `dcmi power reading`을 하는 BMC인가(None이면 아직 모름 — 하지 않으면 다시 묻지 않고 SDR W 센서로)
        dcmi: Option<bool>,
    },
}

/// 다음에 읽을 것
#[derive(Debug, Clone, Copy, Default)]
struct Due {
    detail: bool,
    logs: bool,
    /// 노드 전체 전력(계획 93-1 — 회차마다)
    power: bool,
}

/// BMC 하나의 일정과 상태
pub struct BmcWatch {
    pub target: Bmc,
    pub kind: BmcKind,
    session: Arc<tokio::sync::Mutex<Session>>,
    lock: Arc<tokio::sync::Mutex<()>>,
    task: Option<JoinHandle<Result<Read, String>>>,
    next: Instant,
    next_detail: Instant,
    next_logs: Instant,
    failures: u32,
    reachable: bool,
    since: Option<u64>,
    error: Option<String>,
    last_rollup: Option<Health>,
    /// BMC가 준 마지막 부품
    pub readings: Vec<Reading>,
    pub psu_redundancy: Option<Redundancy>,
    /// 한 번이라도 읽었다.
    pub read_once: bool,
    /// 마지막으로 읽은 시각(유닉스 초)
    pub read_at: Option<u64>,
    /// 마지막 읽기에서 상세·기록을 읽지 못한 이유(롤업은 읽었다)
    pub partial: Option<String>,
    /// 마지막 노드 전체 전력과 읽은 때(계획 93-1)
    power: Option<(f64, Instant)>,
    /// 전력을 읽지 못한 이유(마지막 시도)
    power_error: Option<String>,
}

impl Drop for BmcWatch {
    /// 설정이 바뀌어 버리는 BMC의 읽기를 취소한다(옛 주소·계정으로 더 묻지 않는다).
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl BmcWatch {
    pub fn new(
        target: Bmc,
        path: &[PathBuf],
        lock: Arc<tokio::sync::Mutex<()>>,
    ) -> Result<Self, String> {
        let (kind, session) = session(&target, path)?;
        let now = Instant::now();
        Ok(Self {
            target,
            kind,
            session: Arc::new(tokio::sync::Mutex::new(session)),
            lock,
            task: None,
            next: now,
            next_detail: now,
            next_logs: now,
            failures: 0,
            reachable: true,
            since: None,
            error: None,
            last_rollup: None,
            readings: Vec::new(),
            psu_redundancy: None,
            read_once: false,
            read_at: None,
            partial: None,
            power: None,
            power_error: None,
        })
    }

    /// 마지막 노드 전체 전력과 읽은 때(없으면 아직 읽지 못함)
    pub fn power(&self) -> Option<(f64, Instant)> {
        self.power
    }

    /// 전력을 읽지 못한 이유(마지막 시도)
    pub fn power_error(&self) -> Option<&str> {
        self.power_error.as_deref()
    }

    /// 노드 상태에 쓸 BMC 상태
    pub fn state(&self) -> BmcState {
        BmcState {
            reachable: self.reachable,
            kind: self.kind,
            since: self.since,
            error: self.error.clone(),
        }
    }

    /// 읽기를 멈춘다: 도는 읽기를 취소하고 다시 시작하면 곧바로 읽는다(이 노드가 클러스터와 끊겨 리스가 오래됐을 때 —
    /// 이웃이 펜싱으로 BMC를 쓸 수 있다).
    pub fn pause(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.next = Instant::now();
    }

    /// 끝난 읽기를 받고(새 이벤트를 돌려준다), 차례면 새 읽기를 띄운다.
    pub async fn step(&mut self) -> Vec<(Health, String)> {
        let mut events = Vec::new();
        if self.task.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(task) = self.task.take()
        {
            let outcome = task.await.unwrap_or_else(|e| Err(format!("BMC task: {e}")));
            events = self.take(outcome);
        }
        let now = Instant::now();
        if self.task.is_none() && now >= self.next {
            let due = Due {
                detail: now >= self.next_detail,
                logs: now >= self.next_logs,
                power: true,
            };
            self.next = now + ROLLUP_EVERY;
            let session = self.session.clone();
            let lock = self.lock.clone();
            let last = self.last_rollup;
            let psus = self.readings.clone();
            self.task = Some(tokio::spawn(async move {
                let _one = lock.lock().await;
                let mut s = session.lock().await;
                round(&mut s, due, last, &psus).await
            }));
            if due.detail {
                self.next_detail = now + DETAIL_EVERY;
            }
            if due.logs {
                self.next_logs = now + LOGS_EVERY;
            }
        }
        events
    }

    fn take(&mut self, outcome: Result<Read, String>) -> Vec<(Health, String)> {
        match outcome {
            Ok(read) => {
                if !self.reachable || self.since.is_none() {
                    self.since = Some(super::unix_now());
                }
                self.reachable = true;
                self.failures = 0;
                self.error = None;
                self.read_once = true;
                self.read_at = Some(super::unix_now());
                if read.tried {
                    let partial = read.partial.map(|e| clip(e, MAX_REASON));
                    if partial != self.partial
                        && let Some(e) = &partial
                    {
                        tracing::info!(kind = ?self.kind, error = %e, "the BMC answers but some of its details cannot be read");
                    }
                    self.partial = partial;
                }
                if let Some(r) = read.rollup {
                    self.last_rollup = Some(r);
                }
                if let Some(readings) = read.readings {
                    self.readings = readings;
                }
                if let Some(red) = read.psu_redundancy {
                    self.psu_redundancy = red;
                }
                match read.power {
                    Some(Ok(Some(w))) => {
                        self.power = Some((w, Instant::now()));
                        self.power_error = None;
                    }
                    Some(Ok(None)) => {
                        self.power_error = Some("the BMC reports no system power".into());
                    }
                    Some(Err(e)) => self.power_error = Some(clip(e, MAX_REASON)),
                    None => {}
                }
                read.events
            }
            Err(e) => {
                self.failures += 1;
                let backoff = BACKOFF_FIRST
                    .saturating_mul(1 << (self.failures - 1).min(4))
                    .min(BACKOFF_MAX);
                self.next = Instant::now() + backoff;
                self.error = Some(clip(e, MAX_REASON));
                if self.failures >= UNREACHABLE_AFTER && self.reachable {
                    self.reachable = false;
                    self.since = Some(super::unix_now());
                    tracing::warn!(kind = ?self.kind, error = self.error.as_deref().unwrap_or(""), "the BMC is unreachable");
                } else if self.failures == 1 {
                    tracing::info!(kind = ?self.kind, error = self.error.as_deref().unwrap_or(""), "cannot read the BMC; backing off");
                }
                Vec::new()
            }
        }
    }

    /// 상세·기록을 다음 회차에 바로 읽는다(시험).
    #[cfg(test)]
    pub fn hurry(&mut self) {
        let now = Instant::now();
        self.next = now;
        self.next_detail = now;
        self.next_logs = now;
    }

    /// 롤업만 다음 회차에 바로 읽는다(시험).
    #[cfg(test)]
    pub fn hurry_rollup_only(&mut self) {
        self.next = Instant::now();
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }
}

fn session(target: &Bmc, path: &[PathBuf]) -> Result<(BmcKind, Session), String> {
    Ok(match target {
        Bmc::Redfish(r) => (
            BmcKind::Redfish,
            Session::Redfish(Box::new(redfish::Reader::new(r.clone(), CALL_TIMEOUT)?)),
        ),
        Bmc::Ipmi(i) => (
            BmcKind::Ipmi,
            Session::Ipmi {
                ipmi: i.clone(),
                bin: command::find("ipmitool", path),
                sel_last: None,
                dcmi: None,
            },
        ),
    })
}

/// 롤업 단계를 부품 하나로(시스템 전체 — 상세가 아직 없어도 BMC의 판정이 보인다)
fn memory_reading(h: Health) -> Reading {
    Reading::new(ComponentKind::Memory, "Memory", SourceKind::Redfish).health(
        h,
        (h != Health::Ok).then(|| format!("BMC reports {} for the memory", h.as_str())),
    )
}

async fn round(
    s: &mut Session,
    due: Due,
    last: Option<Health>,
    psus: &[Reading],
) -> Result<Read, String> {
    match s {
        Session::Redfish(reader) => {
            let rollup = reader.rollup().await?;
            let mut read = Read {
                rollup: Some(rollup.health),
                ..Default::default()
            };
            // 롤업이 바뀌면 상세를 앞당긴다.
            let changed = last.is_some_and(|l| l != rollup.health);
            // 롤업을 읽었으면 BMC는 닿는다. 상세·기록의 실패는 `partial`에만 적는다(지난 부품을 둔다).
            if (due.detail || changed) && reader.budget.allows(DETAIL_RESERVE) {
                read.tried = true;
                match reader.detail().await {
                    Ok(detail) => {
                        let mut readings = detail.readings;
                        if let Some(m) = rollup.memory {
                            readings.push(memory_reading(m));
                        }
                        read.readings = Some(readings);
                        read.psu_redundancy = Some(detail.psu_redundancy);
                    }
                    Err(e) => read.partial = Some(format!("details: {e}")),
                }
            }
            if due.logs && reader.budget.allows(LOGS_RESERVE) {
                read.tried = true;
                match reader.logs().await {
                    Ok(entries) => {
                        read.events = entries.into_iter().map(|e| (e.level, e.text)).collect();
                    }
                    Err(e) => {
                        read.partial
                            .get_or_insert_with(|| format!("event log: {e}"));
                    }
                }
            }
            // 전력은 마지막에, 남은 요청이 넉넉할 때만(예산에 닿으면 전력이 먼저 미뤄진다).
            if due.power && reader.budget.allows(POWER_RESERVE) {
                let psus = read.readings.as_deref().unwrap_or(psus);
                read.power = Some(reader.power(psus).await);
            }
            Ok(read)
        }
        Session::Ipmi {
            ipmi: target,
            bin,
            sel_last,
            dcmi,
        } => {
            let Some(bin) = bin.clone() else {
                return Err("ipmitool not found: install ipmitool".into());
            };
            orbivisor_api::power_fence::usable_password(target.password.as_deref())?;
            let password = target.password.clone().unwrap_or_default();
            let env = [("IPMI_PASSWORD", password.as_str())];
            let run = |what: Vec<String>| {
                let mut args = orbivisor_api::power_fence::ipmi_connection_args(target);
                args.extend(what);
                args
            };
            let out = command::run(&bin, &run(ipmi::sdr_args()), &env, CALL_TIMEOUT)
                .await
                .map_err(ipmi_error)?;
            if out.code != Some(0) {
                return Err(format!(
                    "ipmitool sdr failed (exit {})",
                    out.code.unwrap_or(-1)
                ));
            }
            let sensors = ipmi::parse_sdr(&out.stdout, SourceKind::Ipmi);
            // 노드 전체 전력: DCMI(하지 않는 BMC면 다시 묻지 않음) → SDR W 센서
            let mut watts = None;
            if due.power && *dcmi != Some(false) {
                match command::run(&bin, &run(ipmi::dcmi_args()), &env, CALL_TIMEOUT).await {
                    Ok(out) if out.code == Some(0) => {
                        watts = ipmi::parse_dcmi(&out.stdout);
                        *dcmi = Some(watts.is_some() || *dcmi == Some(true));
                    }
                    Ok(_) => *dcmi = Some(false),
                    Err(_) => {}
                }
            }
            let power = due
                .power
                .then(|| Ok(watts.or_else(|| ipmi::sdr_watts(&sensors.readings))));
            let mut read = Read {
                readings: Some(sensors.readings),
                psu_redundancy: Some(sensors.psu_redundancy),
                tried: true,
                power,
                ..Default::default()
            };
            if due.logs
                && let Ok(out) =
                    command::run(&bin, &run(ipmi::sel_args()), &env, CALL_TIMEOUT).await
                && out.code == Some(0)
            {
                let (last, fresh) = ipmi::new_entries(&ipmi::parse_sel(&out.stdout), *sel_last);
                *sel_last = last;
                read.events = fresh
                    .into_iter()
                    .filter(|e| e.level >= Health::Warning)
                    .map(|e| (e.level, e.text))
                    .collect();
            }
            Ok(read)
        }
    }
}

fn ipmi_error(e: CommandError) -> String {
    match e {
        CommandError::NotFound => "ipmitool not found: install ipmitool".into(),
        CommandError::Failed(e) => e,
    }
}

/// 연결 시험: 롤업(IPMI면 센서 목록) 한 번. 읽기 작업과 같은 자물쇠를 잡는다. 오류는 일반 이유만이다.
pub async fn test(target: &Bmc, path: &[PathBuf], lock: &tokio::sync::Mutex<()>) -> BmcTest {
    let _one = lock.lock().await;
    let (kind, mut s) = match session(target, path) {
        Ok(s) => s,
        Err(e) => {
            return BmcTest {
                kind: match target {
                    Bmc::Redfish(_) => BmcKind::Redfish,
                    Bmc::Ipmi(_) => BmcKind::Ipmi,
                },
                reachable: false,
                health: None,
                power: None,
                error: Some(clip(e, MAX_REASON)),
            };
        }
    };
    let outcome = match &mut s {
        Session::Redfish(reader) => reader.rollup().await.map(|r| (Some(r.health), r.power)),
        Session::Ipmi { .. } => round(
            &mut s,
            Due {
                detail: true,
                logs: false,
                power: false,
            },
            None,
            &[],
        )
        .await
        .map(|read| {
            let worst = read
                .readings
                .unwrap_or_default()
                .iter()
                .map(|r| r.health)
                .max()
                .unwrap_or(Health::Ok);
            (Some(worst), None)
        }),
    };
    match outcome {
        Ok((health, power)) => BmcTest {
            kind,
            reachable: true,
            health,
            power,
            error: None,
        },
        Err(e) => BmcTest {
            kind,
            reachable: false,
            health: None,
            power: None,
            error: Some(clip(e, MAX_REASON)),
        },
    }
}
