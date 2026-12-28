//! 부하 분산 자동 확장·축소(계획 156): 부하 분산기 스펙의 설정([`LbAutoscale`])과 상태의 복제 목록([`LbAutoscaleState`]),
//! 멤버의 평균 사용률로 늘릴지 줄일지 정하는 순수 판단([`Tracker`]). 하는 일(복제·붙이기·지우기)은 API의 리더 반복 작업이 한다.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::load_balancer::{LbListener, LbMember, LoadBalancer, LoadBalancerSpec, MAX_MEMBERS};
use crate::vm::MacAddr;

/// 복제 VM 수의 상한
pub const MAX_CLONES: u8 = 32;
/// 이어진 시간의 상한(분)
pub const MAX_MINUTES: u8 = 60;
/// 메모리 조건을 켰을 때 이어진 시간의 하한(분) — 게스트 메모리는 60초마다 모은다
pub const MIN_MEMORY_MINUTES: u8 = 3;
/// 복제 VM의 레이블: 그것을 만든 복제 Task의 id
pub const AUTOSCALE_LABEL: &str = "orbivisor.io/autoscale";
/// 상태에 남기는 최근 일의 수
pub const MAX_EVENTS: usize = 20;

/// 자동 확장 설정
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LbAutoscale {
    /// 거짓이면 하던 단계만 끝내고 더 움직이지 않는다(복제 VM은 계속 쓴다).
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub enabled: bool,
    /// 복제할 VM(이 부하 분산기의 멤버)
    pub source: Uuid,
    /// 복제 VM 최대 수(0~32). 지금 수보다 낮추면 부하와 상관없이 하나씩 줄인다.
    #[serde(default = "default_max")]
    #[cfg_attr(feature = "openapi", schema(default = 3))]
    pub max_clones: u8,
    #[serde(default)]
    pub scale_out: ScaleOut,
    #[serde(default)]
    pub scale_in: ScaleIn,
}

/// 늘리기: 켠 지표 가운데 하나라도 평균이 문턱 이상인 채로 `minutes`분 이어지면 하나 늘린다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ScaleOut {
    /// 평균 vCPU 사용률 문턱(%, 1~100). 없으면 보지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu_percent: Option<u8>,
    /// 게스트 메모리 평균 사용률 문턱(%, 1~100 — Orbivisor 게스트 에이전트가 있어야 한다). 없으면 보지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_percent: Option<u8>,
    /// 이어진 시간(분, 1~60 — 메모리 조건이 있으면 3 이상)
    #[serde(default = "default_out_minutes")]
    #[cfg_attr(feature = "openapi", schema(default = 5))]
    pub minutes: u8,
}

/// 줄이기: 켠 지표가 모두 `percent` 이하인 채로 `minutes`분 이어지면 가장 최근 복제를 떼고 지운다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ScaleIn {
    /// 평균 사용률 문턱(%, 1~99 — 늘리기 문턱보다 작다)
    #[serde(default = "default_in_percent")]
    #[cfg_attr(feature = "openapi", schema(default = 50))]
    pub percent: u8,
    /// 이어진 시간(분, 1~60 — 메모리 조건이 있으면 3 이상)
    #[serde(default = "default_in_minutes")]
    #[cfg_attr(feature = "openapi", schema(default = 10))]
    pub minutes: u8,
}

fn yes() -> bool {
    true
}
fn default_max() -> u8 {
    3
}
fn default_out_minutes() -> u8 {
    5
}
fn default_in_percent() -> u8 {
    50
}
fn default_in_minutes() -> u8 {
    10
}

impl Default for ScaleOut {
    fn default() -> Self {
        ScaleOut {
            cpu_percent: Some(90),
            memory_percent: None,
            minutes: default_out_minutes(),
        }
    }
}

impl Default for ScaleIn {
    fn default() -> Self {
        ScaleIn {
            percent: default_in_percent(),
            minutes: default_in_minutes(),
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AutoscaleError {
    #[error("autoscale: max_clones must be 0-{MAX_CLONES}")]
    MaxClones,
    #[error("autoscale: give scale_out.cpu_percent, scale_out.memory_percent or both")]
    NoMetric,
    #[error("autoscale: thresholds must be 1-100 percent")]
    Percent,
    #[error("autoscale: scale_in.percent must be below every scale_out threshold")]
    Overlap,
    #[error("autoscale: minutes must be 1-{MAX_MINUTES}")]
    Minutes,
    #[error("autoscale: minutes must be at least {MIN_MEMORY_MINUTES} with a memory threshold")]
    MemoryMinutes,
    #[error("autoscale: the source VM must be a member of a listener")]
    SourceNotMember,
}

impl LbAutoscale {
    pub fn validate(&self) -> Result<(), AutoscaleError> {
        if self.max_clones > MAX_CLONES {
            return Err(AutoscaleError::MaxClones);
        }
        let limits: Vec<u8> = self.thresholds().collect();
        if limits.is_empty() {
            return Err(AutoscaleError::NoMetric);
        }
        if self.scale_in.percent == 0 || limits.iter().any(|p| !(1..=100).contains(p)) {
            return Err(AutoscaleError::Percent);
        }
        if limits.iter().any(|p| *p <= self.scale_in.percent) {
            return Err(AutoscaleError::Overlap);
        }
        for m in [self.scale_out.minutes, self.scale_in.minutes] {
            if !(1..=MAX_MINUTES).contains(&m) {
                return Err(AutoscaleError::Minutes);
            }
            if self.scale_out.memory_percent.is_some() && m < MIN_MEMORY_MINUTES {
                return Err(AutoscaleError::MemoryMinutes);
            }
        }
        Ok(())
    }

    /// 켠 늘리기 문턱들
    fn thresholds(&self) -> impl Iterator<Item = u8> {
        self.scale_out
            .cpu_percent
            .into_iter()
            .chain(self.scale_out.memory_percent)
    }
}

/// 자동 확장의 지금 모습(리더만 쓴다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct LbAutoscaleState {
    /// 만든 차례의 복제 VM. 이 목록에 있는 VM만 지운다.
    pub clones: Vec<AutoscaleClone>,
    /// 이 때(유닉스 초)까지 새로 늘리거나 줄이지 않는다.
    pub cooldown_until: u64,
    /// 이어진 실패 수와 다시 해 볼 때(유닉스 초), 마지막 까닭
    pub failures: u32,
    pub retry_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_error: Option<String>,
    /// 최대 수인데 늘리기 조건이 이어지기 시작한 때(유닉스 초, 계획 178 — 모든 노드가 기능 `lb-metrics`를 알 때만 씀)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub capped_since: Option<u64>,
    /// 최근 일(새것이 뒤)
    pub events: Vec<AutoscaleEvent>,
}

impl LbAutoscaleState {
    /// 만들거나 지우는 일이 끝나지 않았다.
    pub fn busy(&self) -> bool {
        self.clones
            .iter()
            .any(|c| !matches!(c.phase, ClonePhase::InService | ClonePhase::Held))
    }

    pub fn push_event(&mut self, at: u64, kind: AutoscaleEventKind, vm: &str, detail: String) {
        self.events.push(AutoscaleEvent {
            at,
            kind,
            vm: vm.into(),
            detail,
        });
        let extra = self.events.len().saturating_sub(MAX_EVENTS);
        self.events.drain(..extra);
    }
}

/// 자동 확장이 만든 복제 VM 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AutoscaleClone {
    /// VM 이름(만들기 전에 정한다)
    pub name: String,
    /// 복제 Task(만들기 전에 정한다). 복제 VM의 레이블 [`AUTOSCALE_LABEL`]도 이 값이다.
    pub task: Uuid,
    /// VM id(만든 뒤)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vm: Option<Uuid>,
    /// 원본 NIC → 복제 NIC(멤버 자리를 셈한다)
    #[serde(default)]
    pub macs: Vec<MacPair>,
    /// 복제가 만든 볼륨(id). VM과 함께 지우는 것은 이것뿐이다.
    #[serde(default)]
    pub volumes: Vec<Uuid>,
    pub phase: ClonePhase,
    /// 이 단계가 시작한 때(유닉스 초)
    pub since: u64,
    /// `held`의 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MacPair {
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub source: MacAddr,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub clone: MacAddr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ClonePhase {
    /// 복제하는 중(복제 Task)
    Preparing,
    /// 켜지기와 준비 시간을 기다린다.
    Starting,
    /// 부하 분산기에 붙어 있다.
    InService,
    /// 떼었고 하던 연결이 끝나기를 기다린다.
    Draining,
    /// 게스트를 끄는 중
    Stopping,
    /// VM과 디스크를 지우는 중
    Deleting,
    /// 떼었지만 자동으로 지우지 않는다(`reason`) — 사람이 본다.
    Held,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AutoscaleEvent {
    /// 유닉스 초
    pub at: u64,
    pub kind: AutoscaleEventKind,
    /// VM 이름
    pub vm: String,
    /// 까닭(영어)
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AutoscaleEventKind {
    /// 늘리기를 시작했다.
    ScaleOut,
    /// 복제를 부하 분산기에 붙였다.
    Attached,
    /// 줄이기를 시작했다(뗌).
    ScaleIn,
    /// 복제를 지웠다.
    Removed,
    /// 실패했다.
    Failed,
    /// 지우지 않고 두었다.
    Held,
}

impl LoadBalancer {
    /// 자동 확장의 복제 멤버를 합친 스펙: 붙어 있는(`in-service`) 복제마다, 원본의 NIC가 든 리스너와 HTTP 규칙에 같은 포트로 더한다.
    /// 저장된 스펙에는 없는 멤버다(리스너를 통째로 바꿔도 남고 드리프트가 아니다).
    pub fn effective_spec(&self) -> Cow<'_, LoadBalancerSpec> {
        let (Some(cfg), Some(state)) = (&self.spec.autoscale, &self.status.autoscale) else {
            return Cow::Borrowed(&self.spec);
        };
        let clones: Vec<&AutoscaleClone> = state
            .clones
            .iter()
            .filter(|c| c.phase == ClonePhase::InService)
            .collect();
        if clones.is_empty() {
            return Cow::Borrowed(&self.spec);
        }
        let mut spec = self.spec.clone();
        for members in spec
            .listeners
            .iter_mut()
            .flat_map(LbListener::member_lists_mut)
        {
            let sources: Vec<(MacAddr, u16)> = members
                .iter()
                .filter_map(|m| m.nic().map(|(vm, mac)| (vm, mac, m.port)))
                .filter(|(vm, ..)| *vm == cfg.source)
                .map(|(_, mac, port)| (mac, port))
                .collect();
            for c in &clones {
                for (mac, port) in &sources {
                    let Some(pair) = c.macs.iter().find(|p| p.source == *mac) else {
                        continue;
                    };
                    let member = LbMember {
                        vm: c.vm,
                        mac: Some(pair.clone),
                        ip: None,
                        port: *port,
                    };
                    if member.vm.is_some()
                        && members.len() < MAX_MEMBERS
                        && !members.contains(&member)
                    {
                        members.push(member);
                    }
                }
            }
        }
        Cow::Owned(spec)
    }
}

/// 멤버 VM 하나의 지금 사용률(%)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Usage {
    /// 꺼 둔 VM은 셈에 넣지 않는다.
    pub running: bool,
    pub cpu: Option<f64>,
    pub memory: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Hold,
    /// 하나 늘린다(까닭).
    Out(String),
    /// 하나 줄인다(까닭).
    In(String),
}

/// 부하 분산기 하나의 "얼마나 이어졌나"(리더의 메모리 — 리더가 바뀌면 처음부터 센다)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tracker {
    /// 늘리기·줄이기 조건이 이어지기 시작한 때(유닉스 초)
    pub high_since: Option<u64>,
    pub low_since: Option<u64>,
}

/// 도는 멤버의 평균과 (잰 수, 도는 수)
fn average(
    members: &[Usage],
    value: impl Fn(&Usage) -> Option<f64>,
) -> (Option<f64>, usize, usize) {
    let running: Vec<&Usage> = members.iter().filter(|m| m.running).collect();
    let seen: Vec<f64> = running
        .iter()
        .filter_map(|m| value(m))
        .filter(|v| v.is_finite())
        .collect();
    let avg = (!seen.is_empty()).then(|| seen.iter().sum::<f64>() / seen.len() as f64);
    (avg, seen.len(), running.len())
}

impl Tracker {
    /// 회차 하나: 멤버(원본·복제 모두)의 사용률로 할 일을 정한다. `clones`는 붙어 있는 복제 수, `now`는 유닉스 초.
    /// 최대 수·쉬는 시간·하던 일은 부르는 쪽이 본다(이어진 시간은 그동안에도 센다).
    pub fn observe(
        &mut self,
        cfg: &LbAutoscale,
        members: &[Usage],
        clones: usize,
        now: u64,
    ) -> Decision {
        // (이름, 평균, 문턱, 잰 수, 도는 수)
        let mut metrics = Vec::new();
        if let Some(limit) = cfg.scale_out.cpu_percent {
            let (avg, seen, running) = average(members, |m| m.cpu);
            metrics.push(("CPU", avg, f64::from(limit), seen, running));
        }
        if let Some(limit) = cfg.scale_out.memory_percent {
            let (avg, seen, running) = average(members, |m| m.memory);
            metrics.push(("memory", avg, f64::from(limit), seen, running));
        }
        let high = metrics
            .iter()
            .any(|(_, avg, limit, ..)| avg.is_some_and(|a| a >= *limit));
        // 줄이기: 도는 멤버를 모두 재었고, 모두 문턱 이하이고, 하나 줄여도 늘리기 문턱에 닿지 않는다.
        let low = clones > 0
            && !metrics.is_empty()
            && metrics.iter().all(|(_, avg, limit, seen, running)| {
                avg.is_some_and(|a| {
                    seen == running
                        && *running > 1
                        && a <= f64::from(cfg.scale_in.percent)
                        && a * *running as f64 / ((*running - 1) as f64) < *limit
                })
            });
        let held = |since: &mut Option<u64>, on: bool, minutes: u8| {
            if !on {
                *since = None;
                return false;
            }
            let start = *since.get_or_insert(now);
            now.saturating_sub(start) >= u64::from(minutes) * 60
        };
        let out = held(&mut self.high_since, high, cfg.scale_out.minutes);
        let shrink = held(&mut self.low_since, low, cfg.scale_in.minutes);
        let averages = || {
            metrics
                .iter()
                .filter_map(|(name, avg, ..)| avg.map(|a| format!("{name} average {a:.0}%")))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if out {
            Decision::Out(averages())
        } else if shrink {
            Decision::In(averages())
        } else {
            Decision::Hold
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::Resource;
    use serde_json::json;

    fn cfg() -> LbAutoscale {
        serde_json::from_value(json!({ "source": Uuid::from_u128(1) })).unwrap()
    }

    fn vm(cpu: f64) -> Usage {
        Usage {
            running: true,
            cpu: Some(cpu),
            memory: None,
        }
    }

    #[test]
    fn defaults_match_the_design() {
        let c = cfg();
        assert!(c.enabled);
        assert_eq!(c.max_clones, 3);
        assert_eq!(
            c.scale_out,
            ScaleOut {
                cpu_percent: Some(90),
                memory_percent: None,
                minutes: 5
            }
        );
        assert_eq!(
            c.scale_in,
            ScaleIn {
                percent: 50,
                minutes: 10
            }
        );
        assert_eq!(c.validate(), Ok(()));
    }

    #[test]
    fn validates_ranges() {
        let with = |f: &dyn Fn(&mut LbAutoscale)| {
            let mut c = cfg();
            f(&mut c);
            c.validate()
        };
        assert_eq!(with(&|c| c.max_clones = 33), Err(AutoscaleError::MaxClones));
        assert_eq!(with(&|c| c.max_clones = 0), Ok(()));
        assert_eq!(
            with(&|c| c.scale_out.cpu_percent = None),
            Err(AutoscaleError::NoMetric)
        );
        assert_eq!(
            with(&|c| c.scale_out.cpu_percent = Some(101)),
            Err(AutoscaleError::Percent)
        );
        assert_eq!(
            with(&|c| c.scale_in.percent = 0),
            Err(AutoscaleError::Percent)
        );
        assert_eq!(
            with(&|c| c.scale_in.percent = 90),
            Err(AutoscaleError::Overlap)
        );
        assert_eq!(
            with(&|c| c.scale_out.minutes = 0),
            Err(AutoscaleError::Minutes)
        );
        assert_eq!(
            with(&|c| c.scale_in.minutes = 61),
            Err(AutoscaleError::Minutes)
        );
        assert_eq!(
            with(&|c| {
                c.scale_out.memory_percent = Some(80);
                c.scale_out.minutes = 2;
            }),
            Err(AutoscaleError::MemoryMinutes)
        );
    }

    fn balancer() -> LoadBalancer {
        let (web1, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let spec: LoadBalancerSpec = serde_json::from_value(json!({
            "network": "t1",
            "listeners": [
                { "protocol": "tcp", "port": 80, "members": [
                    { "vm": web1, "mac": "52:54:00:00:00:01", "port": 8080 },
                    { "vm": other, "mac": "52:54:00:00:00:02", "port": 8080 }] },
                { "protocol": "tcp", "port": 443, "members": [
                    { "vm": web1, "mac": "52:54:00:00:00:01", "port": 8443 }] },
                { "protocol": "udp", "port": 53, "members": [
                    { "vm": other, "mac": "52:54:00:00:00:02", "port": 53 }] }
            ],
            "autoscale": { "source": web1 }
        }))
        .unwrap();
        let mut lb: LoadBalancer = Resource::new("lb", spec);
        lb.status.autoscale = Some(LbAutoscaleState {
            clones: vec![AutoscaleClone {
                name: "web1-as-1".into(),
                task: Uuid::from_u128(8),
                vm: Some(Uuid::from_u128(9)),
                macs: vec![MacPair {
                    source: "52:54:00:00:00:01".parse().unwrap(),
                    clone: "52:54:00:00:00:99".parse().unwrap(),
                }],
                volumes: vec![],
                phase: ClonePhase::InService,
                since: 0,
                reason: None,
            }],
            ..Default::default()
        });
        lb
    }

    #[test]
    fn effective_spec_adds_clone_members_for_each_source_listener() {
        let lb = balancer();
        let spec = lb.effective_spec();
        let ports = |i: usize| -> Vec<u16> {
            spec.listeners[i]
                .members
                .iter()
                .filter(|m| m.vm == Some(Uuid::from_u128(9)))
                .map(|m| m.port)
                .collect()
        };
        assert_eq!(
            (ports(0), ports(1), ports(2)),
            (vec![8080], vec![8443], vec![])
        );
        assert_eq!(
            lb.spec.listeners[0].members.len(),
            2,
            "the stored spec is untouched"
        );
        assert_eq!(spec.validate(), Ok(()));
    }

    #[test]
    fn effective_spec_ignores_clones_not_in_service_or_without_autoscale() {
        let mut lb = balancer();
        lb.spec.autoscale = None;
        assert_eq!(*lb.effective_spec(), lb.spec);
        for phase in [
            ClonePhase::Preparing,
            ClonePhase::Starting,
            ClonePhase::Draining,
            ClonePhase::Stopping,
            ClonePhase::Deleting,
            ClonePhase::Held,
        ] {
            let mut lb = balancer();
            lb.status.autoscale.as_mut().unwrap().clones[0].phase = phase;
            assert_eq!(*lb.effective_spec(), lb.spec, "{phase:?}");
        }
    }

    #[test]
    fn scale_out_after_the_full_duration_when_any_metric_is_high() {
        let mut c = cfg();
        c.scale_out.memory_percent = Some(80);
        let mut t = Tracker::default();
        let m = [Usage {
            running: true,
            cpu: Some(10.0),
            memory: Some(85.0),
        }];
        assert_eq!(t.observe(&c, &m, 0, 1000), Decision::Hold);
        assert_eq!(t.observe(&c, &m, 0, 1299), Decision::Hold);
        assert_eq!(
            t.observe(&c, &m, 0, 1300),
            Decision::Out("CPU average 10%, memory average 85%".into())
        );
        // 한 번 내려가면 처음부터 센다.
        let mut t = Tracker::default();
        t.observe(&cfg(), &[vm(95.0)], 0, 1000);
        t.observe(&cfg(), &[vm(80.0)], 0, 1200);
        assert_eq!(t.observe(&cfg(), &[vm(95.0)], 0, 1300), Decision::Hold);
        assert_eq!(t.high_since, Some(1300));
    }

    #[test]
    fn the_average_decides_not_one_member() {
        let mut t = Tracker::default();
        t.observe(&cfg(), &[vm(100.0), vm(20.0)], 0, 0);
        assert_eq!(t.high_since, None);
    }

    #[test]
    fn scale_in_needs_every_metric_low_and_no_missing_sample() {
        let mut c = cfg();
        c.scale_out.memory_percent = Some(80);
        let low = Usage {
            running: true,
            cpu: Some(10.0),
            memory: Some(20.0),
        };
        let mut t = Tracker::default();
        t.observe(&c, &[low, low], 1, 0);
        assert!(matches!(
            t.observe(&c, &[low, low], 1, 600),
            Decision::In(_)
        ));
        let mut t = Tracker::default();
        t.observe(
            &c,
            &[
                low,
                Usage {
                    memory: Some(60.0),
                    ..low
                },
                Usage {
                    memory: Some(90.0),
                    ..low
                },
            ],
            1,
            0,
        );
        assert_eq!(t.low_since, None);
        t.observe(
            &c,
            &[
                low,
                Usage {
                    memory: None,
                    ..low
                },
            ],
            1,
            0,
        );
        assert_eq!(
            t.low_since, None,
            "a running member without a sample blocks scale-in"
        );
        t.observe(&c, &[low, low], 0, 0);
        assert_eq!(t.low_since, None, "nothing to remove");
    }

    #[test]
    fn stopped_members_do_not_count() {
        let off = Usage {
            running: false,
            cpu: None,
            memory: None,
        };
        let mut t = Tracker::default();
        t.observe(&cfg(), &[vm(10.0), vm(10.0), off], 1, 0);
        assert!(matches!(
            t.observe(&cfg(), &[vm(10.0), vm(10.0), off], 1, 600),
            Decision::In(_)
        ));
        let mut t = Tracker::default();
        t.observe(&cfg(), &[vm(95.0), off], 0, 0);
        assert_eq!(t.high_since, Some(0));
    }

    #[test]
    fn scale_in_is_refused_when_the_rest_would_be_busy() {
        // 둘의 평균 46% → 하나로 줄이면 92%
        let mut t = Tracker::default();
        t.observe(&cfg(), &[vm(46.0), vm(46.0)], 1, 0);
        assert_eq!(t.low_since, None);
    }

    #[test]
    fn events_keep_the_newest() {
        let mut s = LbAutoscaleState::default();
        for i in 0..25 {
            s.push_event(i, AutoscaleEventKind::Failed, "x", String::new());
        }
        assert_eq!((s.events.len(), s.events[0].at), (MAX_EVENTS, 5));
    }
}
