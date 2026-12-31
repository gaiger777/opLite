//! DR 오케스트레이션(계획 76 설계 §3): 복구 계획(`RecoveryPlan`), 그 보호 상태(RPO), 실행(`DrRun`)과 실행 상태 기계.
//! 계획과 실행은 복구하는 클러스터(DR 쪽)에 있고 운영 쪽은 원격(`source`)으로만 가리킨다. 복구 지점은 DR 쪽에 있는
//! 사본 백업(`origin`이 그 원격)이다. 상태 기계 [`advance`]는 순수 함수다: 리더 스케줄러는 5초마다 계획·지금 실행·관찰을
//! 넣어 다음 실행 상태와 할 일([`DrAction`])을 받고, 할 일을 Task·API 부름으로 바꾼 뒤 그 결과를 [`DrRunStatus::record`]로
//! 적어 저장하기만 한다. 같은 입력이면 같은 출력이라 리더가 바뀌어도 기록에서 그대로 이어 간다.

pub mod replica;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backup::{Backup, BackupPhase, VerifyState};
use crate::cloud_init::{CloudInit, CloudInitDns, CloudInitNet, IpConfig, MAX_DNS_SERVERS};
use crate::folder::parse_folder_path;
use crate::resource::{Kind, NameError, Resource, ResourceSpec, validate_name};
use crate::vm::{MAX_NICS, NicSpec};
use replica::ReplicationPolicy;

pub type RecoveryPlan = Resource<RecoveryPlanSpec, RecoveryPlanStatus>;
pub type DrRun = Resource<DrRunSpec, DrRunStatus>;

/// 계획 하나의 VM 수 상한
pub const MAX_PLAN_VMS: usize = 500;
/// 계획 하나의 그룹 수 상한
pub const MAX_GROUPS: usize = 32;
/// `rpo_target_secs` 기본(1일)과 상한(1년)
pub const DEFAULT_RPO_SECS: u64 = 86_400;
pub const MAX_RPO_SECS: u64 = 365 * 86_400;
/// 그룹 `timeout_secs` 기본과 범위
pub const DEFAULT_TIMEOUT_SECS: u32 = 600;
pub const MIN_TIMEOUT_SECS: u32 = 10;
pub const MAX_TIMEOUT_SECS: u32 = 86_400;
/// 그룹 `delay_secs` 상한(1시간)
pub const MAX_DELAY_SECS: u32 = 3600;
/// VM 하나의 IP 규칙 수 상한
pub const MAX_IP_RULES: usize = 2 * MAX_NICS;
/// 실행 하나에서 동시에 진행하는 복원·시작 수(설정 `max_parallel`) 기본과 상한
pub const DEFAULT_MAX_PARALLEL: u32 = 4;
pub const MAX_PARALLEL: u32 = 32;
/// 노드 하나에서 동시에 진행하는 복원·시작 수
pub const PER_NODE_PARALLEL: usize = 2;
/// 계획마다 남기는 실행 기록 수
pub const MAX_RUNS_PER_PLAN: usize = 20;
/// 계획된 이전: 운영 쪽 VM에 shutdown을 보내고 이만큼 지나면 stop(초)
pub const SHUTDOWN_GRACE_SECS: u64 = 300;
/// 답이 없는 원격 부름(stop·백업)을 다시 보내는 간격(초)
pub const RETRY_SECS: u64 = 60;
/// 계획된 이전: 처음 shutdown을 보내고 이만큼 지나도 운영 VM이 꺼지지 않으면 그 VM `failed`(초)
pub const PREPARE_STOP_LIMIT_SECS: u64 = 900;
/// 계획된 이전: 운영 쪽 백업·복제가 이만큼 지나도 끝나지 않으면 그 VM `failed`(초)
pub const PREPARE_COPY_LIMIT_SECS: u64 = 86_400;
/// 실행이 이만큼 나아가지 않으면 경보 `dr_run_failed`가 "stalled"로 알린다(초)
pub const STALL_SECS: u64 = 1800;
/// VM 하나에 써 보는 복구 지점 수(복원이 데이터 오류로 실패하면 다음 오래된 사본으로 — 시험·재해 장애 조치)
pub const MAX_RESTORE_ATTEMPTS: usize = 3;
/// 계획된 이전: 되살리지 못한 운영 VM을 다시 켜 보는 상한(처음 부른 때부터, 초). 다시 켜기는 물러서며 다시 한다.
pub const RESTART_LIMIT_SECS: u64 = 1800;
/// 다시 켜기 사이의 가장 긴 쉼(초)
pub const RESTART_MAX_BACKOFF_SECS: u64 = 300;

/// 장애 조치로 만든 VM의 라벨(값 = 계획 이름) — 설계의 태그 `dr:<plan>`
pub const DR_LABEL: &str = "orbivisor.io/dr";
/// 시험 장애 조치로 만든 VM의 라벨(값 = 계획 이름) — 설계의 태그 `dr-test:<plan>`
pub const DR_TEST_LABEL: &str = "orbivisor.io/dr-test";
/// 복원 Task와 그 VM에 다는 실행 라벨(값 = 실행 id) — 엔진이 이 실행이 낸 복원 Task를 다른 실행·계획의 것과 가른다.
pub const DR_RUN_LABEL: &str = "orbivisor.io/dr-run";
/// 시험 VM 이름의 꼬리(`<vm>-drt`)
pub const TEST_VM_SUFFIX: &str = "-drt";
/// 시험 VM을 두는 폴더의 윗 폴더(`dr-test/<plan>`)
pub const TEST_FOLDER: &str = "dr-test";
/// 시험 거품 네트워크 이름의 머리(`drt-<plan>-<n>`)
pub const BUBBLE_PREFIX: &str = "drt-";

/// API 오류 코드(설계 §3.1·§3.2). API는 이 문자열을 그대로 쓴다.
pub const ERR_SOURCE_MISSING: &str = "dr_source_missing";
pub const ERR_RUN_ACTIVE: &str = "dr_run_active";
pub const ERR_CLEANUP_REQUIRED: &str = "dr_cleanup_required";
pub const ERR_TEST_NETWORK_REQUIRED: &str = "dr_test_network_required";
pub const ERR_NAME_TAKEN: &str = "dr_name_taken";
/// 계획된 이전의 사전 검사가 실패함(409, `details.problems`)
pub const ERR_PLANNED_PREFLIGHT: &str = "dr_planned_preflight";
/// 복구 지점이 없는 VM이 있음(400, `details.vms` — `allow_missing: true`면 그 VM을 건너뛰고 진행)
pub const ERR_MISSING_RECOVERY_POINTS: &str = "dr_missing_recovery_points";
/// 시험망이 라우터·업링크가 있는 네트워크임(400, `details.networks` — `allow_routed_test_networks: true`면 진행)
pub const ERR_TEST_NETWORK_NOT_ISOLATED: &str = "dr_test_network_not_isolated";
/// 같은 원격의 같은 VM이 다른 계획에 있음(409, 리뷰 2 — 한 VM은 한 계획에만)
pub const ERR_VM_IN_OTHER_PLAN: &str = "dr_vm_in_other_plan";

// ---- 계획 ----

/// 복구 계획(DR 쪽 리소스). 운영 클러스터(`source` 원격)의 VM을 그룹 차례로 이 클러스터에 되살린다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RecoveryPlanSpec {
    /// 운영 클러스터(원격 이름). 사본의 `origin`이 이 원격의 CA 지문인 것으로 VM을 맞춘다.
    pub source: String,
    /// 복구 지점이 이보다 오래되면 경보 `dr_rpo_exceeded`(초, 0 = 끔)
    #[serde(default = "default_rpo")]
    #[cfg_attr(feature = "openapi", schema(default = 86400, maximum = 31536000))]
    pub rpo_target_secs: u64,
    /// 기본 복원 풀(VM마다 덮어씀)
    pub pool: String,
    /// 장애 조치로 만든 VM을 둘 폴더(id나 경로). 없으면 백업한 VM의 폴더(복원 규칙)다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<String>,
    /// 원본 네트워크 → DR 네트워크. 없는 이름은 같은 이름이다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: BTreeMap<String, String>,
    /// 원본 보안 그룹 → DR 보안 그룹. 없는 이름은 같은 이름이다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub security_groups: BTreeMap<String, String>,
    /// 시험 때 원본 네트워크 → DR 네트워크. 없는 원본 네트워크는 시험 때 거품 SDN 네트워크(`drt-<plan>-<n>`)다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub test_networks: BTreeMap<String, String>,
    /// 원본 GPU 풀 → DR GPU 풀(계획 94-5). 없는 이름은 같은 이름이다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpu_pools: BTreeMap<String, String>,
    /// 계획된 이전: 운영 쪽에 그 VM의 지난 백업이 없을 때 마지막 백업을 뜰 운영 쪽 백업 풀(VM마다 덮어씀). 지난 백업이
    /// 있으면 그 백업의 풀·저장소를 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source_backup_pool: Option<String>,
    /// VM이 실패하거나 시간을 넘기면 계속할지(기본) 멈출지
    #[serde(default, skip_serializing_if = "OnTimeout::is_continue")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub on_timeout: OnTimeout,
    /// 연속 복제(계획 196). 있으면 계획의 VM을 백업이 아니라 이 클러스터에 복제한 시점에서 되살린다. 없으면 쓰지 않아 옛 노드도 계획을
    /// 푼다(넣기는 기능 `dr-replication` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub replication: Option<ReplicationPolicy>,
    /// 차례대로 되살리는 그룹(1~32)
    pub groups: Vec<DrGroup>,
}

fn default_rpo() -> u64 {
    DEFAULT_RPO_SECS
}

impl ResourceSpec for RecoveryPlanSpec {
    const KIND: Kind = Kind::RecoveryPlan;
    type Status = RecoveryPlanStatus;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum OnTimeout {
    /// 그 VM만 `failed`·`timed_out`으로 두고 계속한다.
    #[default]
    Continue,
    /// 남은 VM을 `skipped`로 두고 실행을 `partial`로 끝낸다(진행 중인 것은 끝까지).
    Stop,
}

impl OnTimeout {
    fn is_continue(&self) -> bool {
        *self == Self::Continue
    }
}

/// 부팅 그룹 하나. 그룹 안의 VM은 함께 되살리고, 모두 끝나면(`ready`·`failed`·`timed_out`) `delay_secs` 뒤 다음 그룹이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DrGroup {
    pub name: String,
    /// VM이 준비됐다고 보는 때
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub wait: DrWait,
    /// 시작 Task가 끝난 뒤 이만큼(초) 지나도 준비되지 않으면 `timed_out`
    #[serde(default = "default_timeout")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 600, minimum = 10, maximum = 86400)
    )]
    pub timeout_secs: u32,
    /// 이 그룹이 끝난 뒤 다음 그룹 앞 쉼(초)
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default = 0, maximum = 3600))]
    pub delay_secs: u32,
    pub vms: Vec<DrVm>,
}

fn default_timeout() -> u32 {
    DEFAULT_TIMEOUT_SECS
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum DrWait {
    /// QEMU가 시작됨
    #[default]
    Running,
    /// 게스트 에이전트가 답함
    Guest,
    /// 게스트 에이전트가 기대 IP(IP 규칙의 고정 주소, 없으면 아무 전역 주소)를 보고함
    Ip,
}

/// 계획의 VM 하나(원본 VM 이름)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DrVm {
    /// 원본 VM 이름(사본의 `vm_name`)
    pub vm: String,
    /// 복원 풀. 없으면 계획의 `pool`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pool: Option<String>,
    /// 복원 노드(이름). 없으면 복원 API가 고른다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// 라이브 복원(저장소 백업만 — 디스크를 다 받기 전에 켬)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub live: bool,
    /// 계획된 이전: 계획의 `source_backup_pool`을 이 VM만 덮어씀
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source_backup_pool: Option<String>,
    /// 되살린 VM의 cloud-init 주소(NIC마다). 비면 백업의 cloud-init 그대로
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub ip: Vec<DrIpRule>,
    /// `false`면 계획이 복제해도 이 VM은 백업에서 되살린다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub replicate: Option<bool>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// NIC 하나의 주소 규칙: 고정 주소(`address`, IPv4나 IPv6 — 주소 체계마다 하나) 또는 `dhcp: true`(IPv4 DHCP)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DrIpRule {
    /// NIC 순번(0부터). 되살린 VM에 그 NIC가 있는지는 복원 때 본다.
    pub nic: u32,
    /// `주소/접두 길이`(예: `10.20.0.5/24`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub gateway: Option<String>,
    /// DNS 서버(VM 전체로 모아 cloud-init `dns.servers`, 겹치지 않게 3개까지)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>, default))]
    pub dns: Vec<IpAddr>,
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub dhcp: bool,
}

impl DrIpRule {
    /// 이 규칙이 IPv6 칸인지(DHCP는 IPv4)
    fn is_ipv6(&self) -> bool {
        self.address
            .as_deref()
            .and_then(|a| a.split('/').next())
            .and_then(|a| a.parse::<IpAddr>().ok())
            .is_some_and(|a| a.is_ipv6())
    }

    /// 고정 주소의 IP(접두 길이 없이)
    fn expected_ip(&self) -> Option<IpAddr> {
        self.address
            .as_deref()
            .and_then(|a| a.split('/').next())
            .and_then(|a| a.parse().ok())
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DrPlanError {
    #[error("{field}: {error}")]
    Name { field: String, error: NameError },
    #[error("folder {0:?} is not a folder id or path")]
    Folder(String),
    #[error("give 1-{MAX_GROUPS} groups, not {0}")]
    Groups(usize),
    #[error("give 1-{MAX_PLAN_VMS} VMs in all, not {0}")]
    Vms(usize),
    #[error("group {0:?} has no VMs")]
    EmptyGroup(String),
    #[error("group {0:?} is given twice")]
    DuplicateGroup(String),
    #[error("VM {0:?} is given twice")]
    DuplicateVm(String),
    #[error("{field} {value} is out of range: use {min}-{max}")]
    Range {
        field: String,
        value: u64,
        min: u64,
        max: u64,
    },
    #[error("VM {vm:?} ip[{index}]: {reason}")]
    IpRule {
        vm: String,
        index: usize,
        reason: String,
    },
}

fn name(field: impl Into<String>, value: &str) -> Result<(), DrPlanError> {
    validate_name(value).map_err(|error| DrPlanError::Name {
        field: field.into(),
        error,
    })
}

fn range(field: impl Into<String>, value: u64, min: u64, max: u64) -> Result<(), DrPlanError> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(DrPlanError::Range {
            field: field.into(),
            value,
            min,
            max,
        })
    }
}

impl RecoveryPlanSpec {
    /// 형식만 본다(원격·풀·네트워크·폴더가 있는지는 API가 본다 — 원격이 없으면 409 [`ERR_SOURCE_MISSING`]).
    pub fn validate(&self) -> Result<(), DrPlanError> {
        name("source", &self.source)?;
        name("pool", &self.pool)?;
        if let Some(pool) = &self.source_backup_pool {
            name("source_backup_pool", pool)?;
        }
        range("rpo_target_secs", self.rpo_target_secs, 0, MAX_RPO_SECS)?;
        if let Some(replication) = &self.replication {
            replication.validate()?;
        }
        if let Some(folder) = &self.folder
            && Uuid::try_parse(folder).is_err()
            && parse_folder_path(folder).is_err()
        {
            return Err(DrPlanError::Folder(folder.clone()));
        }
        for (field, map) in [
            ("networks", &self.networks),
            ("security_groups", &self.security_groups),
            ("test_networks", &self.test_networks),
        ] {
            for (from, to) in map {
                name(field, from)?;
                name(field, to)?;
            }
        }
        if self.groups.is_empty() || self.groups.len() > MAX_GROUPS {
            return Err(DrPlanError::Groups(self.groups.len()));
        }
        let total: usize = self.groups.iter().map(|g| g.vms.len()).sum();
        if total > MAX_PLAN_VMS {
            return Err(DrPlanError::Vms(total));
        }
        let mut groups = BTreeSet::new();
        let mut vms = BTreeSet::new();
        for (gi, g) in self.groups.iter().enumerate() {
            name(format!("groups[{gi}].name"), &g.name)?;
            if !groups.insert(g.name.as_str()) {
                return Err(DrPlanError::DuplicateGroup(g.name.clone()));
            }
            if g.vms.is_empty() {
                return Err(DrPlanError::EmptyGroup(g.name.clone()));
            }
            range(
                format!("groups[{gi}].timeout_secs"),
                g.timeout_secs.into(),
                MIN_TIMEOUT_SECS.into(),
                MAX_TIMEOUT_SECS.into(),
            )?;
            range(
                format!("groups[{gi}].delay_secs"),
                g.delay_secs.into(),
                0,
                MAX_DELAY_SECS.into(),
            )?;
            for (vi, v) in g.vms.iter().enumerate() {
                name(format!("groups[{gi}].vms[{vi}].vm"), &v.vm)?;
                if !vms.insert(v.vm.as_str()) {
                    return Err(DrPlanError::DuplicateVm(v.vm.clone()));
                }
                if let Some(pool) = &v.pool {
                    name(format!("groups[{gi}].vms[{vi}].pool"), pool)?;
                }
                if let Some(node) = &v.node {
                    name(format!("groups[{gi}].vms[{vi}].node"), node)?;
                }
                if let Some(pool) = &v.source_backup_pool {
                    name(format!("groups[{gi}].vms[{vi}].source_backup_pool"), pool)?;
                }
                validate_ip_rules(&v.vm, &v.ip)?;
            }
        }
        Ok(())
    }

    /// 계획의 VM(그룹 차례)
    pub fn vms(&self) -> impl Iterator<Item = (&DrGroup, &DrVm)> {
        self.groups
            .iter()
            .flat_map(|g| g.vms.iter().map(move |v| (g, v)))
    }

    /// 복제하는 VM(그룹 차례)
    pub fn replicated(&self) -> impl Iterator<Item = &DrVm> {
        self.vms()
            .map(|(_, v)| v)
            .filter(|v| self.replication.is_some() && v.replicate != Some(false))
    }
}

/// IP 규칙 검사: 고정 주소와 `dhcp` 중 정확히 하나, DHCP에는 게이트웨이 없음, NIC·주소 체계마다 하나, NIC 순번이
/// VM NIC 상한 안, DNS 서버는 모아 3개까지, 주소·게이트웨이 모양은 cloud-init 검사 그대로.
fn validate_ip_rules(vm: &str, rules: &[DrIpRule]) -> Result<(), DrPlanError> {
    let err = |index: usize, reason: String| DrPlanError::IpRule {
        vm: vm.to_string(),
        index,
        reason,
    };
    if rules.len() > MAX_IP_RULES {
        return Err(err(
            rules.len() - 1,
            format!("at most {MAX_IP_RULES} rules"),
        ));
    }
    let mut seen = BTreeSet::new();
    for (i, r) in rules.iter().enumerate() {
        if r.nic as usize >= MAX_NICS {
            return Err(err(
                i,
                format!("nic {} is out of range: use 0-{}", r.nic, MAX_NICS - 1),
            ));
        }
        match (&r.address, r.dhcp) {
            (Some(_), true) | (None, false) => {
                return Err(err(i, "give exactly one of address and dhcp".into()));
            }
            (None, true) if r.gateway.is_some() => {
                return Err(err(i, "a dhcp rule takes no gateway".into()));
            }
            _ => {}
        }
        if !seen.insert((r.nic, r.is_ipv6())) {
            let family = if r.is_ipv6() { "ipv6" } else { "ipv4" };
            return Err(err(i, format!("nic {} has two {family} rules", r.nic)));
        }
        // 주소 모양은 cloud-init 검사가 본다(그 NIC 칸 하나로).
        let (networks, _) = cloud_init_networks(&[], std::slice::from_ref(r));
        let ci = CloudInit {
            networks,
            ..Default::default()
        };
        if let Err(e) = ci.validate(MAX_NICS) {
            return Err(err(i, e.to_string()));
        }
    }
    let dns = merged_dns(rules);
    if dns.len() > MAX_DNS_SERVERS {
        return Err(err(
            rules.len() - 1,
            format!("at most {MAX_DNS_SERVERS} dns servers in all"),
        ));
    }
    Ok(())
}

fn merged_dns(rules: &[DrIpRule]) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    for a in rules.iter().flat_map(|r| &r.dns) {
        if !out.contains(a) {
            out.push(*a);
        }
    }
    out
}

/// IP 규칙을 복원 요청의 cloud-init 칸(`cloud_init_networks`·`cloud_init_dns`)으로 바꾼다. `base`는 백업한 VM의
/// cloud-init `networks`이고, 규칙이 있는 NIC·주소 체계 칸만 바꾼다(그 사이 NIC는 빈 항목 = IPv4 DHCP). DNS는 규칙의
/// 서버를 모은 것이고 없으면 `None`(백업의 것 그대로).
pub fn cloud_init_networks(
    base: &[CloudInitNet],
    rules: &[DrIpRule],
) -> (Vec<CloudInitNet>, Option<CloudInitDns>) {
    let mut nets = base.to_vec();
    for r in rules {
        let i = r.nic as usize;
        if nets.len() <= i {
            nets.resize(i + 1, CloudInitNet::default());
        }
        let config = match &r.address {
            Some(address) => IpConfig::Static {
                address: address.clone(),
                gateway: r.gateway.clone(),
            },
            None => IpConfig::Dhcp,
        };
        if r.is_ipv6() {
            nets[i].ipv6 = Some(config);
        } else {
            nets[i].ipv4 = Some(config);
        }
    }
    let servers = merged_dns(rules);
    let dns = (!servers.is_empty()).then(|| CloudInitDns {
        servers,
        search: Vec::new(),
    });
    (nets, dns)
}

// ---- 보호 상태 ----

/// 리더가 1분마다 다시 세는 보호 상태와 마지막 시험·지금 실행
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct RecoveryPlanStatus {
    /// 계획의 VM마다(그룹 차례)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub protection: Vec<VmProtection>,
    /// 보호 상태를 센 시각(유닉스 초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub checked_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_test: Option<LastTest>,
    /// 지금 실행(`DrRun` id)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub run: Option<Uuid>,
    /// 재해 장애 조치로 이곳에 되살린 VM(원본 이름과 운영 쪽 VM id). 운영 쪽이 돌아오면 같은 VM이 두 벌 돌 수 있다 — 경보
    /// `dr_source_returned`. `POST /dr-plans/{key}/actions/fence-source`가 운영 쪽 그 VM(id가 맞는 것만)을 멈추면 빼고,
    /// `clear-fence`가 운영자의 확인으로 비운다. 옛 기록(이름만)도 읽는다.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "fence_pending_compat"
    )]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub source_fence_pending: Vec<FencePending>,
}

/// 운영 쪽에서 아직 멈추지 않은, 이곳에 되살린 VM 하나(리뷰 2 — fence는 이름이 아니라 id로 맞춘다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FencePending {
    /// 원본 VM 이름
    pub vm: String,
    /// 운영 쪽 VM id(복구 지점 백업의 `spec.vm`). 옛 기록이면 없다(이름으로만 맞춘다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source_id: Option<Uuid>,
    /// 장애 조치 때 운영 클러스터(원격)의 CA 지문. 원격이 다른 클러스터를 가리키게 바뀌었으면 fence는 그 VM을 끄지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ca_fingerprint: Option<String>,
}

impl From<&str> for FencePending {
    fn from(vm: &str) -> Self {
        FencePending {
            vm: vm.to_string(),
            source_id: None,
            ca_fingerprint: None,
        }
    }
}

/// `source_fence_pending`의 옛 모양(`["db1", …]`)과 새 모양(`[{vm, source_id}, …]`)을 함께 읽는다.
fn fence_pending_compat<'de, D>(d: D) -> Result<Vec<FencePending>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Name(String),
        Full(FencePending),
    }
    let entries: Vec<Entry> = Deserialize::deserialize(d)?;
    Ok(entries
        .into_iter()
        .map(|e| match e {
            Entry::Name(vm) => FencePending {
                vm,
                source_id: None,
                ca_fingerprint: None,
            },
            Entry::Full(f) => f,
        })
        .collect())
}

/// 복구 지점의 종류
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PointKind {
    /// 백업 사본
    #[default]
    Backup,
    /// 이어서 복제하는 것의 시점(계획 196)
    Replica,
}

impl PointKind {
    pub fn of(copy: &Backup) -> Self {
        match copy.spec.pool.is_empty() && copy.spec.store.is_none() {
            true => Self::Replica,
            false => Self::Backup,
        }
    }

    fn is_backup(&self) -> bool {
        *self == Self::Backup
    }
}

/// VM 하나의 복구 지점
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmProtection {
    /// 원본 VM 이름
    pub vm: String,
    /// 복구 지점의 종류. 백업 사본이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "PointKind::is_backup")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub kind: PointKind,
    /// 복구 지점의 이름(DR 사본의 이름, 복제 시점이면 `web1@2026-12-31T09:41:00Z`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub backup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub backup_id: Option<Uuid>,
    /// 복구 지점의 시각(원본 백업을 만든 때, 유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub point_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub age_secs: Option<u64>,
    pub ok: bool,
    /// `ok`가 아닌 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub issue: Option<ProtectionIssue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ProtectionIssue {
    /// 쓸 수 있는 사본이 없음
    NoRecoveryPoint,
    /// 가장 새 사본이 RPO 목표보다 오래됨
    OverRpo,
    /// 가장 새 사본(이나 그 부모)이 검증에 실패함 — 복구 지점은 그 앞의 사본이다(있으면)
    VerifyFailed,
}

/// 마지막 시험 장애 조치
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LastTest {
    pub run: Uuid,
    /// 끝난 시각(유닉스 초)
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rto_secs: Option<u64>,
    pub result: DrRunState,
    /// 그 시험이 본 장애 조치 준비 문제가 있는 VM 수(시험 실행의 `failover_readiness`) — 시험이 성공해도 실제 장애 조치는
    /// 그 VM에서 실패할 수 있다.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub readiness_issues: u32,
}

/// `vm`(원본 VM 이름)의 복구 지점: DR의 `ready` 사본 가운데 `origin.ca_fingerprint`가 운영 클러스터(원격)의 CA 지문이고
/// 만든 때의 VM 이름이 같은 가장 새 것. 증분 사본은 부모 사슬(`status.parent`)이 모두 `ready`로 있어야 쓰고, 사슬의
/// 어느 것이든 검증(`status.verify`)에 실패했으면 쓰지 않는다. 원격의 클러스터는 CA 지문으로 알아본다 — 이름
/// (`origin.cluster`·원격 상태의 `cluster_name`)은 바뀌거나 겹칠 수 있다.
pub fn recovery_point<'a>(vm: &str, backups: &'a [Backup], source_ca: &str) -> Option<&'a Backup> {
    recovery_points(vm, backups, source_ca, None)
        .into_iter()
        .next()
}

/// [`recovery_point`]의 후보 모두(새것부터). `before`가 있으면 그 시각(유닉스 초) 이하에 만든 것만.
pub fn recovery_points<'a>(
    vm: &str,
    backups: &'a [Backup],
    source_ca: &str,
    before: Option<u64>,
) -> Vec<&'a Backup> {
    let by_id: HashMap<Uuid, &Backup> = backups.iter().map(|b| (b.id, b)).collect();
    points(vm, backups, source_ca, before, &by_id)
}

fn points<'a>(
    vm: &str,
    backups: &'a [Backup],
    source_ca: &str,
    before: Option<u64>,
    by_id: &HashMap<Uuid, &'a Backup>,
) -> Vec<&'a Backup> {
    let mut out: Vec<&Backup> = backups
        .iter()
        .filter(|b| from_source(b, source_ca) && b.spec.vm_name == vm)
        .filter(|b| {
            b.status
                .created_at
                .is_some_and(|at| before.is_none_or(|t| at <= t))
        })
        .filter(|b| chain_ready(b, by_id) && !chain_verify_failed(b, by_id))
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse((b.status.created_at, b.id)));
    out
}

fn best_point<'a>(
    vm: &str,
    backups: &'a [Backup],
    source_ca: &str,
    before: Option<u64>,
    by_id: &HashMap<Uuid, &'a Backup>,
) -> Option<&'a Backup> {
    points(vm, backups, source_ca, before, by_id)
        .into_iter()
        .next()
}

/// 백업이나 그 부모 사슬의 어느 것이든 검증에 실패했는지
fn chain_verify_failed(b: &Backup, by_id: &HashMap<Uuid, &Backup>) -> bool {
    let mut cur = Some(b);
    for _ in 0..=by_id.len() {
        let Some(c) = cur else { return false };
        if c.status
            .verify
            .as_ref()
            .is_some_and(|v| v.state == VerifyState::Failed)
        {
            return true;
        }
        cur = c.status.parent.and_then(|p| by_id.get(&p).copied());
    }
    false
}

/// 운영 쪽에서 온 `ready` 사본 가운데 가장 새 것이 검증에 실패했는지(보호 상태의 `verify-failed`)
fn newest_verify_failed(
    vm: &str,
    backups: &[Backup],
    source_ca: &str,
    before: Option<u64>,
    by_id: &HashMap<Uuid, &Backup>,
) -> bool {
    backups
        .iter()
        .filter(|b| from_source(b, source_ca) && b.spec.vm_name == vm)
        .filter(|b| {
            b.status
                .created_at
                .is_some_and(|at| before.is_none_or(|t| at <= t))
                && chain_ready(b, by_id)
        })
        .max_by_key(|b| (b.status.created_at, b.id))
        .is_some_and(|b| chain_verify_failed(b, by_id))
}

fn from_source(b: &Backup, source_ca: &str) -> bool {
    b.spec
        .origin
        .as_ref()
        .is_some_and(|o| o.ca_fingerprint == source_ca)
}

/// 백업과 그 부모 사슬이 모두 `ready`로 있는지(고리는 실패)
fn chain_ready(b: &Backup, by_id: &HashMap<Uuid, &Backup>) -> bool {
    let mut cur = b;
    for _ in 0..=by_id.len() {
        if cur.status.phase != BackupPhase::Ready {
            return false;
        }
        match cur.status.parent {
            None => return true,
            Some(p) => match by_id.get(&p) {
                Some(parent) => cur = parent,
                None => return false,
            },
        }
    }
    false
}

/// 계획의 보호 상태(설계 §3.1). `source_ca`는 원격의 CA 지문이고 원격이 없으면 `None`(모든 VM이 복구 지점 없음).
/// 원격에 닿지 않아도 DR 쪽 자료만으로 센다.
pub fn protection(
    plan: &RecoveryPlanSpec,
    backups: &[Backup],
    source_ca: Option<&str>,
    now: u64,
) -> Vec<VmProtection> {
    protection_at(plan, backups, source_ca, now, None)
}

/// [`protection`]을 `before`(유닉스 초) 이하에 만든 사본으로만 센다(장애 조치·시험의 `point_in_time` — 리뷰 2). 나이는
/// 그래도 `now`에서 잰다.
pub fn protection_at(
    plan: &RecoveryPlanSpec,
    backups: &[Backup],
    source_ca: Option<&str>,
    now: u64,
    before: Option<u64>,
) -> Vec<VmProtection> {
    let by_id: HashMap<Uuid, &Backup> = backups.iter().map(|b| (b.id, b)).collect();
    plan.vms()
        .map(|(_, v)| {
            let point = source_ca.and_then(|ca| best_point(&v.vm, backups, ca, before, &by_id));
            let verify_failed = source_ca
                .is_some_and(|ca| newest_verify_failed(&v.vm, backups, ca, before, &by_id));
            match point {
                None => VmProtection {
                    vm: v.vm.clone(),
                    kind: PointKind::Backup,
                    backup: None,
                    backup_id: None,
                    point_at: None,
                    age_secs: None,
                    ok: false,
                    issue: Some(if verify_failed {
                        ProtectionIssue::VerifyFailed
                    } else {
                        ProtectionIssue::NoRecoveryPoint
                    }),
                },
                Some(b) => {
                    let at = b.status.created_at.unwrap_or(0);
                    let age = now.saturating_sub(at);
                    let over = plan.rpo_target_secs > 0 && age > plan.rpo_target_secs;
                    VmProtection {
                        vm: v.vm.clone(),
                        kind: PointKind::of(b),
                        backup: Some(b.name.clone()),
                        backup_id: Some(b.id),
                        point_at: Some(at),
                        age_secs: Some(age),
                        ok: !over && !verify_failed,
                        issue: if verify_failed {
                            Some(ProtectionIssue::VerifyFailed)
                        } else {
                            over.then_some(ProtectionIssue::OverRpo)
                        },
                    }
                }
            }
        })
        .collect()
}

/// 경보 `dr_rpo_exceeded`의 문구(설계 §3.4): `plan web-tier: 2 of 12 VMs over RPO 24h (web3 34h, db1 no recovery point)`.
/// 모두 `ok`면 `None`. 이름은 다섯까지 적고 나머지는 수로.
pub fn rpo_summary(
    plan: &str,
    rpo_target_secs: u64,
    protection: &[VmProtection],
) -> Option<String> {
    let bad: Vec<&VmProtection> = protection.iter().filter(|p| !p.ok).collect();
    if bad.is_empty() {
        return None;
    }
    let mut items: Vec<String> = bad
        .iter()
        .take(5)
        .map(|p| match (p.issue, p.age_secs) {
            (Some(ProtectionIssue::OverRpo), Some(age)) => format!("{} {}", p.vm, short_secs(age)),
            (Some(ProtectionIssue::VerifyFailed), _) => {
                format!("{} newest copy failed verification", p.vm)
            }
            _ => format!("{} no recovery point", p.vm),
        })
        .collect();
    if bad.len() > 5 {
        items.push(format!("+{} more", bad.len() - 5));
    }
    let what = if rpo_target_secs > 0 {
        format!("over RPO {}", short_secs(rpo_target_secs))
    } else {
        "unprotected".to_string()
    };
    Some(format!(
        "plan {plan}: {} of {} VMs {what} ({})",
        bad.len(),
        protection.len(),
        items.join(", ")
    ))
}

/// `34h`·`15m`·`40s`(내림)
fn short_secs(secs: u64) -> String {
    match secs {
        s if s >= 3600 => format!("{}h", s / 3600),
        s if s >= 60 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// 시험 때 거품 네트워크가 필요한 원본 네트워크(이름 순): 계획 VM의 복구 지점이 쓰는 네트워크 가운데 `test_networks`에
/// 없는 것. SDN이 없는 클러스터에서 이것이 비지 않으면 API는 시험을 400 [`ERR_TEST_NETWORK_REQUIRED`]로 거절한다.
pub fn bubble_sources(
    plan: &RecoveryPlanSpec,
    backups: &[Backup],
    source_ca: Option<&str>,
) -> Vec<String> {
    bubble_sources_at(plan, backups, source_ca, None)
}

/// [`bubble_sources`]를 `before` 이하의 복구 지점으로(시험의 `point_in_time` — 실행이 고를 사본과 같게, 리뷰 2)
pub fn bubble_sources_at(
    plan: &RecoveryPlanSpec,
    backups: &[Backup],
    source_ca: Option<&str>,
    before: Option<u64>,
) -> Vec<String> {
    let by_id: HashMap<Uuid, &Backup> = backups.iter().map(|b| (b.id, b)).collect();
    let mut out = BTreeSet::new();
    for (_, v) in plan.vms() {
        let Some(b) = source_ca.and_then(|ca| best_point(&v.vm, backups, ca, before, &by_id))
        else {
            continue;
        };
        for nic in &b.spec.vm_spec.nics {
            if !plan.test_networks.contains_key(&nic.network) {
                out.insert(nic.network.clone());
            }
        }
    }
    out.into_iter().collect()
}

/// 장애 조치 준비(설계 §3.2 보강, 리뷰 1): VM마다 실제 장애 조치가 쓸 것 — 복구 지점, 그 복구 지점이 쓰는 원본 네트워크·
/// 보안 그룹의 대상(`networks`·`security_groups` 맵, 없으면 같은 이름 — `user` 네트워크는 빼고), 복원 풀(VM의 `pool`, 없으면
/// 계획의 `pool`), 복원 노드 — 가 이 클러스터에 있는지. 시험은 거품·시험망으로 가므로 이것을 따로 본다.
pub fn failover_readiness(
    plan: &RecoveryPlanSpec,
    backups: &[Backup],
    source_ca: Option<&str>,
    here: &DrInventory,
) -> Vec<VmReadiness> {
    failover_readiness_at(plan, backups, source_ca, here, None)
}

/// [`failover_readiness`]를 `before` 이하의 복구 지점으로(`point_in_time`)
pub fn failover_readiness_at(
    plan: &RecoveryPlanSpec,
    backups: &[Backup],
    source_ca: Option<&str>,
    here: &DrInventory,
    before: Option<u64>,
) -> Vec<VmReadiness> {
    let by_id: HashMap<Uuid, &Backup> = backups.iter().map(|b| (b.id, b)).collect();
    plan.vms()
        .map(|(_, v)| {
            let point = source_ca.and_then(|ca| best_point(&v.vm, backups, ca, before, &by_id));
            let gpus = point.map_or(&[][..], |b| b.spec.vm_spec.gpus.as_slice());
            vm_readiness(
                plan,
                v,
                point.map(|b| b.spec.vm_spec.nics.as_slice()),
                gpus,
                here,
            )
        })
        .collect()
}

/// 계획된 이전의 장애 조치 준비(리뷰 2 — 사전 검사): 계획된 이전은 막 뜬 새 사본을 쓰므로 복구 지점은 보지 않고, NIC는
/// 운영 쪽 VM의 지금 스펙(`nics_of`가 돌려줌 — 운영 쪽에 없는 VM은 `None`이고 문제로 세지 않는다: 사전 검사가 따로 본다)이다.
pub fn planned_readiness(
    plan: &RecoveryPlanSpec,
    here: &DrInventory,
    nics_of: impl Fn(&str) -> Option<Vec<NicSpec>>,
) -> Vec<VmReadiness> {
    plan.vms()
        .map(|(_, v)| {
            let nics = nics_of(&v.vm);
            let mut r = vm_readiness(plan, v, Some(nics.as_deref().unwrap_or(&[])), &[], here);
            r.issues.retain(|i| i.kind != ReadinessKind::RecoveryPoint);
            r.ok = r.issues.is_empty();
            r
        })
        .collect()
}

/// VM 하나의 장애 조치 준비. `nics`가 없으면 복구 지점이 없다. `gpus`는 복구 지점의 GPU 청구다(계획 94-5 — 풀 맵
/// `gpu_pools`, 없으면 같은 이름의 풀이 있어야 한다).
fn vm_readiness(
    plan: &RecoveryPlanSpec,
    v: &DrVm,
    nics: Option<&[NicSpec]>,
    gpus: &[crate::gpu::GpuRequest],
    here: &DrInventory,
) -> VmReadiness {
    let mut issues = Vec::new();
    let mut issue = |kind, name: &str| {
        let i = ReadinessIssue {
            kind,
            name: name.to_string(),
        };
        if !issues.contains(&i) {
            issues.push(i);
        }
    };
    let pool = v.pool.as_deref().unwrap_or(&plan.pool);
    if !here.pools.contains(pool) {
        issue(ReadinessKind::Pool, pool);
    }
    if let Some(node) = &v.node
        && !here.nodes.contains(node)
    {
        issue(ReadinessKind::Node, node);
    }
    for g in gpus {
        let to = plan.gpu_pools.get(&g.pool).unwrap_or(&g.pool);
        if !here.gpu_pools.contains(to) {
            issue(ReadinessKind::GpuPool, to);
        }
    }
    if here.unreadable.contains(&v.vm) {
        issue(ReadinessKind::ReplicaSettings, "");
    }
    match nics {
        None => issue(ReadinessKind::RecoveryPoint, ""),
        Some(nics) => {
            for nic in nics {
                if nic.network == crate::network::USER_NETWORK {
                    continue;
                }
                let to = plan.networks.get(&nic.network).unwrap_or(&nic.network);
                if !here.networks.contains(to) {
                    issue(ReadinessKind::Network, to);
                }
                for g in &nic.security_groups {
                    let to = plan.security_groups.get(g).unwrap_or(g);
                    if !here.security_groups.contains(to) {
                        issue(ReadinessKind::SecurityGroup, to);
                    }
                }
            }
        }
    }
    VmReadiness {
        vm: v.vm.clone(),
        ok: issues.is_empty(),
        issues,
    }
}

// ---- 이름 ----

/// FNV-1a 32비트(이름을 줄일 때 겹치지 않게 붙이는 짧은 표시)
fn fnv1a(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// `head`에 `tail`을 붙인 `max`자 이하 이름. 넘치면 `head`를 줄이고 원래 `head`의 해시 6자리를 끼워
/// (`<줄인 머리>-<해시><꼬리>`) 줄인 이름끼리 겹치지 않게 한다. `-`로 끝나지 않게 줄인다.
pub(crate) fn fit_name(head: &str, tail: &str, max: usize) -> String {
    if head.len() + tail.len() <= max {
        return format!("{head}{tail}");
    }
    let hash = format!("{:06x}", fnv1a(head) & 0x00ff_ffff);
    let keep = max.saturating_sub(tail.len() + hash.len() + 1);
    // 이름 규칙상 ASCII라 바이트로 잘라도 된다.
    let cut = head[..keep.min(head.len())].trim_end_matches('-');
    format!("{cut}-{hash}{tail}")
}

/// 리소스 이름 길이 상한([`validate_name`])
pub(crate) const MAX_NAME: usize = 63;

/// 시험 VM 이름 `<vm>-drt`(이름 규칙 63자에 맞게 줄임)
pub fn test_vm_name(vm: &str) -> String {
    fit_name(vm, TEST_VM_SUFFIX, MAX_NAME)
}

/// 거품 네트워크 이름 `drt-<plan>-<n>`(`n`은 1부터, 63자에 맞게 계획 이름을 줄임)
pub fn bubble_network_name(plan: &str, n: usize) -> String {
    let body = fit_name(plan, &format!("-{n}"), MAX_NAME - BUBBLE_PREFIX.len());
    format!("{BUBBLE_PREFIX}{body}")
}

/// 실행 이름 `<plan>-<what>-<secs>`(`what`은 `test`·`failover`·`cleanup`, `secs`는 시작 시각 — 63자에 맞게 계획 이름을 줄임)
pub fn run_name(plan: &str, what: &str, secs: u64) -> String {
    fit_name(plan, &format!("-{what}-{secs}"), MAX_NAME)
}

/// 되돌리기용 백업 작업 이름(설계 §3.6) `dr-reprotect-<plan>`(63자에 맞게 계획 이름을 줄임)
pub fn reprotect_job_name(plan: &str) -> String {
    const HEAD: &str = "dr-reprotect-";
    format!("{HEAD}{}", fit_name(plan, "", MAX_NAME - HEAD.len()))
}

/// 시험 VM 폴더 경로 `dr-test/<plan>`
pub fn test_folder(plan: &str) -> String {
    format!("{TEST_FOLDER}/{plan}")
}

// ---- 실행 ----

/// 실행 하나(Raft 리소스, 계획마다 최근 [`MAX_RUNS_PER_PLAN`]개). spec은 시작할 때 정하고 바꾸지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DrRunSpec {
    /// 계획 id
    pub plan: Uuid,
    /// 시작한 때의 계획 이름
    pub plan_name: String,
    pub kind: DrRunKind,
    /// 시작한 때의 계획(실행 중에 계획을 바꿔도 이 실행은 그대로 간다)
    pub plan_spec: RecoveryPlanSpec,
    /// 동시에 진행하는 복원·시작 수(설정, 노드마다는 [`PER_NODE_PARALLEL`])
    #[serde(default = "default_max_parallel")]
    #[cfg_attr(feature = "openapi", schema(default = 4, minimum = 1, maximum = 32))]
    pub max_parallel: u32,
    /// 뒷정리가 지울 것(`cleanup` 실행만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cleanup: Option<DrCleanupTarget>,
    /// 복구 지점이 없는 VM을 모두 `skipped`로 두고 진행(요청의 옛 `allow_missing`)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub allow_missing: bool,
    /// 복구 지점이 없으면 `skipped`로 둘 VM(원본 이름 — 요청의 `skip_vms`, 리뷰 2). 여기 없는 VM은 복구 지점이 없으면 `failed`다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub skip_vms: Vec<String>,
    /// 이 시각(유닉스 초) 이전의 가장 새 복구 지점을 쓴다(요청의 `point_in_time`). 없으면 가장 새 것
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub point_in_time: Option<u64>,
}

fn default_max_parallel() -> u32 {
    DEFAULT_MAX_PARALLEL
}

impl ResourceSpec for DrRunSpec {
    const KIND: Kind = Kind::DrRun;
    type Status = DrRunStatus;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum DrRunKind {
    /// 시험 장애 조치(격리망, 운영 쪽을 건드리지 않음)
    Test,
    /// 계획된 이전(운영 쪽 정지·마지막 백업·복제 뒤 넘김)
    FailoverPlanned,
    /// 재해 장애 조치(지금 있는 가장 새 사본으로 곧장)
    FailoverDisaster,
    /// 마지막 시험의 VM·거품 네트워크 지우기
    Cleanup,
}

impl DrRunKind {
    pub fn is_failover(self) -> bool {
        matches!(self, Self::FailoverPlanned | Self::FailoverDisaster)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum DrRunState {
    #[default]
    Running,
    /// 모든 VM이 `ready`(뒷정리는 모두 지움)
    Succeeded,
    /// 일부만
    Partial,
    /// 하나도 되지 않음
    Failed,
    Cancelled,
}

impl DrRunState {
    pub fn is_finished(self) -> bool {
        self != Self::Running
    }
}

/// 뒷정리 대상: 시험 실행이 만든 VM과 거품 네트워크([`DrRunStatus::cleanup_target`])
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DrCleanupTarget {
    /// 시험 실행 id
    pub run: Uuid,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vms: Vec<String>,
    /// `vms`와 같은 차례의 VM id(시험 실행이 만든 VM — 뒷정리는 id와 시험 라벨이 둘 다 맞는 VM만 지운다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vm_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct DrRunStatus {
    pub state: DrRunState,
    /// 시작한 시각(유닉스 초)
    pub started_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub finished_at: Option<u64>,
    /// 시작부터 마지막 `ready`까지(초). `ready`가 없으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rto_secs: Option<u64>,
    /// 계획된 이전: 시작부터 운영 쪽 정지·마지막 복제가 끝날 때까지(초, RTO에 든다)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub prepare_secs: Option<u64>,
    /// 지금 그룹 순번
    #[serde(skip_serializing_if = "is_zero_u32")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub group: u32,
    /// 앞 그룹이 끝나 쉬는 중이면 다음 그룹을 시작할 시각
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub delay_until: Option<u64>,
    /// 취소를 받음(API가 적는다): 진행 중인 Task는 끝까지, 새 단계는 없다.
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cancel_requested: bool,
    /// `on_timeout: stop`이나 거품 네트워크 실패로 남은 VM을 건너뛰는 중
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub stopping: bool,
    /// 실행 전체의 실패 까닭(거품 네트워크 등)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub bubbles: Vec<DrBubble>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub steps: Vec<DrStep>,
    /// 마지막으로 나아간 시각(단계·그룹·거품이 바뀐 때, 유닉스 초). [`STALL_SECS`] 넘게 그대로면 경보가 "stalled"로 알린다.
    #[serde(skip_serializing_if = "is_zero_u64")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub progress_at: u64,
    /// 시험 실행: 장애 조치가 이 시험을 끊었다(곧 `cancelled`, 진행 중 Task는 그대로 — 뒷정리는 그 장애 조치가 끝난 뒤)
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub preempted: bool,
    /// 장애 조치 실행: 시작하며 끊은 시험 실행
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub preempted_test: Option<Uuid>,
    /// 시험 실행: 이 시험을 끊은 장애 조치 실행 id(`preempted`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub preempted_by: Option<Uuid>,
    /// 시험 실행: 시작할 때 본 장애 조치 준비(VM마다 — 시험은 거품·시험망으로 가므로 장애 조치의 네트워크 맵·보안 그룹·
    /// 풀·노드·복구 지점은 따로 본다). 문제가 있어도 시험 결과는 그대로다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub failover_readiness: Vec<VmReadiness>,
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// 장애 조치 준비(VM 하나): 실제 장애 조치가 지금 그 VM을 되살릴 수 있는지
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VmReadiness {
    /// 원본 VM 이름
    pub vm: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub issues: Vec<ReadinessIssue>,
}

/// 장애 조치 준비 문제 하나: `kind`의 `name`이 이 클러스터에 없다(복구 지점은 `name` 없음).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReadinessIssue {
    pub kind: ReadinessKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ReadinessKind {
    /// 쓸 수 있는 복구 지점이 없음
    RecoveryPoint,
    /// 가장 새 복제 시점의 VM 설정을 이 클러스터가 읽지 못함(운영 쪽이 더 새 버전). 이 클러스터를 업그레이드하면 풀린다.
    ReplicaSettings,
    /// 복구 지점이 쓰는 원본 네트워크의 대상(`networks` 맵, 없으면 같은 이름)이 없음
    Network,
    /// 보안 그룹 대상(`security_groups` 맵, 없으면 같은 이름)이 없음
    SecurityGroup,
    /// 복원 풀이 없음
    Pool,
    /// 복원 노드가 없음
    Node,
    /// 복구 지점의 GPU 풀 대상(`gpu_pools` 맵, 없으면 같은 이름)이 없음(계획 94-5 — `gpu_pool_missing`)
    GpuPool,
}

/// 이 클러스터에 있는 이름들(장애 조치 준비 검사의 입력)
#[derive(Debug, Clone, Default)]
pub struct DrInventory {
    pub networks: BTreeSet<String>,
    pub security_groups: BTreeSet<String>,
    pub pools: BTreeSet<String>,
    pub nodes: BTreeSet<String>,
    /// GPU 풀(계획 94-5)
    pub gpu_pools: BTreeSet<String>,
    /// 가장 새 복제 시점의 설정을 읽지 못하는 VM(그 계획의 원본 이름 — [`replica::unreadable`])
    pub unreadable: BTreeSet<String>,
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// 시험의 거품 SDN 네트워크(라우터·업링크 없음, `like` 네트워크의 CIDR 그대로)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DrBubble {
    /// 원본 네트워크 이름(뒷정리는 비움)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub source: String,
    /// 거품 네트워크 이름 `drt-<plan>-<n>`
    pub name: String,
    /// CIDR을 본뜰 DR 네트워크(원본 네트워크의 `networks` 맵 값, 없으면 같은 이름)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub like: String,
    pub state: BubbleState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum BubbleState {
    /// 만들어야 함
    Pending,
    /// 있음
    Ready,
    /// 지움(뒷정리)
    Removed,
    Failed,
}

/// VM 하나의 진행
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DrStep {
    /// 그룹 이름(뒷정리는 비움)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub group: String,
    /// 원본 VM 이름(뒷정리는 지울 VM 이름)
    pub vm: String,
    /// 복구 지점의 종류. 백업 사본이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "PointKind::is_backup")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub kind: PointKind,
    /// 복구 지점(DR 사본이나 복제 시점의 이름)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub backup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub backup_id: Option<Uuid>,
    pub phase: DrPhase,
    /// 되살린(뒷정리는 지울) VM 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub new_vm: Option<String>,
    /// 지금 단계의 Task(복원·시작·지우기). 있으면 다시 내지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub task: Option<Uuid>,
    /// 복원·시작하는 노드(계획의 `node`, 없으면 되살린 VM의 노드를 보고 앎)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 지금 단계에 든 시각(유닉스 초). `waiting`은 여기서부터 `timeout_secs`, `ready`는 RTO의 끝이다.
    pub at: u64,
    /// 계획된 이전의 운영 쪽 준비
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub prepare: Option<DrPrepare>,
    /// 이 실행이 만든(만드는) VM의 id(복원 Task의 대상). 라벨·뒷정리는 이 id로 본다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vm_id: Option<Uuid>,
    /// 라이브 복원: VM이 켜진 뒤에도 디스크를 옮기는 복원 Task(끝나면 비움 — 실패하면 `notes`에 경고)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub copy_task: Option<Uuid>,
    /// 복원이 실패해 버린 복구 지점(사본 이름, 차례대로)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub tried: Vec<String>,
    /// 경고·되돌림 기록(다른 복구 지점으로 다시 함, 운영 쪽 VM을 다시 켬, 라이브 복원의 복사 실패 등)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub notes: Vec<String>,
    /// 다시 해 보는 중인 마지막 일시 오류(운영 쪽에 닿지 않음 등). 나아가면 비운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_error: Option<String>,
    /// `last_error`가 처음 난 시각(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub retrying_since: Option<u64>,
    /// `failed`·`timed_out`이면 그때 있던 단계(`preparing`·`restoring`·`starting`·`waiting` — 처음부터 실패면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub failed_in: Option<DrPhase>,
    /// 더 오래된 복구 지점으로 되살림(리뷰 2): 처음 고른 지점과 쓴 지점의 시각 차(초) — 그만큼 데이터를 더 잃었다. 있으면
    /// 실행은 `partial`이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub lost_secs: Option<u64>,
    /// 라이브 복원이 VM을 켠 뒤 디스크 옮기기에 실패함(리뷰 2): VM은 디스크를 다 받지 못했다. 있으면 실행은 `partial`이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub copy_error: Option<String>,
    /// 다시 복원하기 전에 지울, 실패한 라이브 복원이 만든 VM의 id(리뷰 2). 지워지면 비운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub discard_vm: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DrPhase {
    Pending,
    /// 계획된 이전: 운영 쪽 정지·백업·복제
    Preparing,
    Restoring,
    Starting,
    /// 그룹의 `wait`를 기다림
    Waiting,
    Ready,
    Failed,
    TimedOut,
    Skipped,
    /// 뒷정리: VM을 끄고 지우는 중
    Deleting,
    /// 뒷정리: 지움(없었음)
    Deleted,
}

impl DrPhase {
    /// 더 나아가지 않는 단계
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Ready | Self::Failed | Self::TimedOut | Self::Skipped | Self::Deleted
        )
    }

    /// Task가 도는 단계(동시성에 든다)
    fn in_flight(self) -> bool {
        matches!(self, Self::Restoring | Self::Starting | Self::Deleting)
    }
}

/// 계획된 이전에서 VM 하나의 운영 쪽 준비
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DrPrepare {
    pub stage: PrepareStage,
    /// 지금 단계의 원격 부름을 보낸 시각
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub requested_at: Option<u64>,
    /// 운영 쪽에 뜬 마지막 백업
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source_backup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source_backup_id: Option<Uuid>,
    /// 지금 단계에 든 시각(shutdown을 처음 보낸 때, 백업을 시작한 때 — 단계 상한을 센다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub stage_at: Option<u64>,
    /// 이 실행이 운영 쪽 VM에 shutdown·stop을 보냈다(되살리지 못하면 다시 켠다)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub stopped: bool,
    /// 운영 쪽 VM을 다시 켜는 부름을 처음 보낸 시각
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub restart_at: Option<u64>,
    /// 다시 켜기가 끝남(켬·포기)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub restarted: bool,
    /// 다시 켜지 못함(영구 실패·상한·취소한 실행에서 닿지 않음): 운영 VM이 꺼진 채 남았다(리뷰 2)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub restart_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PrepareStage {
    /// shutdown을 보내고 꺼지기를 기다림(뒤 그룹부터)
    Shutdown,
    /// [`SHUTDOWN_GRACE_SECS`]가 지나 stop
    Stop,
    /// 운영 쪽 백업
    Backup,
    /// 그 백업을 이 클러스터로 복제하고 사본을 기다림
    Replicate,
    /// 연속 복제하는 VM(백업·복제 대신): 꺼진 뒤의 시점이 오기를 기다림
    Sync,
    /// 사본이 왔음(단계는 `pending`)
    Done,
}

// ---- 관찰과 할 일 ----

/// 스케줄러가 한 번 본 것. 상태 기계의 입력이다.
#[derive(Debug, Clone, Default)]
pub struct DrObservation {
    /// 지금(유닉스 초)
    pub now: u64,
    /// 단계가 가리키는 Task의 결과. 없으면(지워짐) VM으로 판단한다.
    pub tasks: BTreeMap<Uuid, TaskOutcome>,
    /// 이 클러스터의 VM(이름으로)
    pub vms: BTreeMap<String, VmObservation>,
    /// 이 클러스터의 네트워크 이름
    pub networks: BTreeSet<String>,
    /// 이 클러스터의 백업(계획된 이전에서 새 사본을 찾음)
    pub backups: Vec<Backup>,
    /// 운영 클러스터(원격)의 CA 지문
    pub source_ca: Option<String>,
    /// 운영 클러스터에서 본 것(계획된 이전만). 닿지 않으면 `None`이고 준비는 기다린다.
    pub source: Option<SourceObservation>,
    /// 운영 쪽을 읽지 못한 까닭(`source`가 `None`일 때)
    pub source_error: Option<String>,
    /// 운영 쪽 읽기가 거절됨(401·403 — 다시 해도 같다): 준비 중인 VM은 모두 실패다(리뷰 2).
    pub source_denied: bool,
    /// 실제로 도는(`running` — 줄 선 것 말고) Task. 도는 Task가 있으면 실행은 멈춘 것이 아니다(리뷰 2).
    pub running_tasks: BTreeSet<Uuid>,
    /// 시험 라벨이 이 계획인 네트워크 이름(이미 있는 거품 네트워크가 이 계획의 것인지)
    pub test_networks: BTreeSet<String>,
    /// 이 계획의 연속 복제(원본 VM 이름으로)
    pub replicas: BTreeMap<String, ReplicaObservation>,
}

/// 연속 복제 하나에서 본 것(계획된 이전이 마지막 시점을 기다린다)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplicaObservation {
    pub points: Vec<replica::ReplicaPoint>,
    /// 이미 장애 조치함: 더 받지 않는다.
    pub recovered: bool,
    /// 마지막 회차의 오류
    pub error: Option<String>,
    /// 그 오류는 사람이 손대야 풀린다.
    pub failed: bool,
    pub last_try: Option<u64>,
}

impl From<&replica::VmReplica> for ReplicaObservation {
    fn from(r: &replica::VmReplica) -> Self {
        use replica::ReplicaPhase;
        Self {
            points: r.status.points.clone(),
            recovered: r.status.phase == ReplicaPhase::Recovered,
            error: r.status.error.clone(),
            failed: r.status.phase == ReplicaPhase::Failed,
            last_try: r.status.last_try,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutcome {
    Running,
    Succeeded,
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VmObservation {
    /// QEMU가 돈다
    pub running: bool,
    /// 게스트 에이전트가 답한다
    pub guest: bool,
    /// 게스트 에이전트가 보고한 주소
    pub ips: Vec<IpAddr>,
    pub node: Option<String>,
    pub id: Option<Uuid>,
    /// 이 실행의 라벨(`orbivisor.io/dr`·`orbivisor.io/dr-test` = 계획)이 붙었다
    pub labelled: bool,
}

/// 운영 클러스터에서 본 것(프록시로 읽음)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceObservation {
    /// VM 이름 → 꺼졌는지
    pub vms: BTreeMap<String, bool>,
    /// 백업 이름 → 상태
    pub backups: BTreeMap<String, SourceBackup>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceBackup {
    pub id: Uuid,
    pub ready: bool,
    /// 백업이 실패한 까닭
    pub error: Option<String>,
    /// 이 클러스터로 보내는 복제가 실패한 까닭
    pub replica_error: Option<String>,
}

/// 스케줄러가 할 일. `step`·`bubble`은 [`DrRunStatus`]의 순번이고 결과는 [`DrRunStatus::record`]로 적는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrAction {
    /// 거품 SDN 네트워크를 만든다(`like`의 서브넷을 본떠 라우터 없이). 이미 있으면 결과는 `Done`이다.
    CreateBubble {
        bubble: usize,
        name: String,
        like: String,
    },
    /// 사본 `backup`을 `name`으로 복원하는 Task(복원 맵·cloud-init 주소·라벨과 함께). 결과는 `Task(id)`.
    Restore {
        step: usize,
        backup: Uuid,
        name: String,
        pool: String,
        node: Option<String>,
        folder: Option<String>,
        networks: BTreeMap<String, String>,
        security_groups: BTreeMap<String, String>,
        /// [`cloud_init_networks`]로 백업의 cloud-init과 합친다.
        ip: Vec<DrIpRule>,
        live: bool,
        label: (String, String),
    },
    /// `vm-start` Task. 결과는 `Task(id)`.
    Start { step: usize, vm: String },
    /// 운영 쪽 `POST /vms/{vm}/actions/shutdown`
    ShutdownSource { step: usize, vm: String },
    /// 운영 쪽 `POST /vms/{vm}/actions/stop`
    StopSource { step: usize, vm: String },
    /// 운영 쪽 `POST /vms/{vm}/backup`. 결과는 `SourceBackup`.
    BackupSource { step: usize, vm: String },
    /// 운영 쪽 `POST /backups/{backup}/actions/replicate`(이 클러스터로)
    ReplicateSource { step: usize, backup: String },
    /// 연속 복제하는 VM의 회차를 지금 돌린다. 시점이 오면 관찰([`DrObservation::replicas`])에 보인다.
    SyncReplica { step: usize, vm: String },
    /// 되살리지 못한 VM의 운영 쪽 VM을 다시 켠다(`POST /vms/{vm}/actions/start`, 이 실행이 끈 것만)
    StartSource { step: usize, vm: String },
    /// 시험 VM을 끄고 지운다. 켜진 VM은 끄는 Task(`Task(id)`)를 내고 그 Task가 끝나 VM이 꺼지면 같은 할 일을 다시 받는다.
    /// 꺼진 VM은 지우고 디스크 지우기 Task(`Task(id)`, 디스크가 없으면 `Done`)를 낸다. 이미 없으면 `Done`(`deleted`).
    DeleteVm {
        step: usize,
        vm: String,
        id: Option<Uuid>,
    },
    /// 거품 네트워크를 지운다. 이미 없으면 결과는 `Done`이다.
    DeleteNetwork { bubble: usize, name: String },
    /// 실패한 라이브 복원이 만든 VM(`id`)을 다시 복원하기 전에 지운다(리뷰 2). 켜져 있으면 끄는 Task를 내고, 꺼졌으면 지운다.
    /// 다시 받으면 같은 일을 한다(VM이 없어질 때까지). 결과는 `Done`·`Task`(끄기·지우기를 냄)·`Failed`.
    DiscardVm { step: usize, vm: String, id: Uuid },
    /// 취소한 시험의 뒷정리 실행을 시작한다(실행이 끝날 때 한 번).
    StartCleanup,
}

/// 할 일의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrResult {
    Task(Uuid),
    /// 복원 Task와 그 Task가 만들 VM의 id
    Restored {
        task: Uuid,
        vm: Uuid,
    },
    SourceBackup {
        name: String,
        id: Uuid,
    },
    Done,
    /// 일시 오류: 다음 걸음에 다시 한다(단계의 `last_error`)
    Retry(String),
    /// 상대가 답했지만 지금은 할 수 없다(운영 쪽 409 `vm_busy` 등): 취소한 실행도 다시 한다.
    Busy(String),
    /// 장애 조치를 다시 돌림: 이 계획이 지난번에 되살린 VM `vm`이 그 이름으로 있다(다시 만들지 않는다). `ready_before`면
    /// 지난 실행에서 `ready`였던 VM이라 건너뛰고, 아니면 그 VM을 이어 받아 시작·기다림부터 한다(리뷰 2).
    Existing {
        vm: Uuid,
        ready_before: bool,
    },
    Failed(String),
}

impl DrStep {
    fn new(group: String, vm: String, node: Option<String>, now: u64) -> Self {
        DrStep {
            group,
            vm,
            kind: PointKind::Backup,
            backup: None,
            backup_id: None,
            phase: DrPhase::Pending,
            new_vm: None,
            task: None,
            node,
            error: None,
            at: now,
            prepare: None,
            vm_id: None,
            copy_task: None,
            tried: Vec::new(),
            notes: Vec::new(),
            last_error: None,
            retrying_since: None,
            failed_in: None,
            lost_secs: None,
            copy_error: None,
            discard_vm: None,
        }
    }

    /// `copy`를 이 VM의 복구 지점으로 고른다.
    fn choose(&mut self, copy: &Backup) {
        self.kind = PointKind::of(copy);
        self.backup = Some(copy.name.clone());
        self.backup_id = Some(copy.id);
    }

    /// 일시 오류를 적는다(처음 난 시각은 그대로).
    fn retrying(&mut self, e: String, now: u64) {
        self.last_error = Some(e);
        self.retrying_since.get_or_insert(now);
    }

    fn cleared(&mut self) {
        self.last_error = None;
        self.retrying_since = None;
    }
}

impl DrRunStatus {
    /// 실행을 시작한 상태: VM마다 단계 하나(그룹 차례). 시험·재해 장애 조치는 지금 있는 가장 새 복구 지점을 고르고(없으면
    /// 그 VM `failed`), 계획된 이전은 운영 쪽 준비부터. 시험은 거품 네트워크([`bubble_sources`])를, 뒷정리는 대상을 둔다.
    pub fn start(spec: &DrRunSpec, backups: &[Backup], source_ca: Option<&str>, now: u64) -> Self {
        let mut s = DrRunStatus {
            started_at: now,
            progress_at: now,
            ..Default::default()
        };
        let plan = &spec.plan_spec;
        if spec.kind == DrRunKind::Cleanup {
            let target = spec.cleanup.clone().unwrap_or(DrCleanupTarget {
                run: Uuid::nil(),
                vms: Vec::new(),
                vm_ids: Vec::new(),
                networks: Vec::new(),
            });
            s.steps = target
                .vms
                .iter()
                .enumerate()
                .map(|(i, vm)| DrStep {
                    new_vm: Some(vm.clone()),
                    vm_id: target.vm_ids.get(i).copied(),
                    ..DrStep::new(String::new(), vm.clone(), None, now)
                })
                .collect();
            s.bubbles = target
                .networks
                .iter()
                .map(|n| DrBubble {
                    source: String::new(),
                    name: n.clone(),
                    like: String::new(),
                    state: BubbleState::Ready,
                    error: None,
                })
                .collect();
            return s;
        }
        for (g, v) in plan.vms() {
            let mut step = DrStep::new(g.name.clone(), v.vm.clone(), v.node.clone(), now);
            let point = source_ca.and_then(|ca| {
                recovery_points(&v.vm, backups, ca, spec.point_in_time)
                    .into_iter()
                    .next()
            });
            if spec.kind == DrRunKind::FailoverPlanned {
                step.phase = DrPhase::Preparing;
                step.prepare = Some(DrPrepare {
                    stage: PrepareStage::Shutdown,
                    requested_at: None,
                    source_backup: None,
                    source_backup_id: None,
                    stage_at: None,
                    stopped: false,
                    restart_at: None,
                    restarted: false,
                    restart_error: None,
                });
            } else if let Some(b) = point {
                step.choose(b);
            } else if spec.allow_missing || spec.skip_vms.contains(&v.vm) {
                // 요청이 알고 진행했다: 실패가 아니고 `on_timeout`에 들지 않는다.
                step.phase = DrPhase::Skipped;
                step.error = Some("no recovery point".into());
            } else {
                step.phase = DrPhase::Failed;
                step.error = Some("no recovery point".into());
            }
            s.steps.push(step);
        }
        if spec.kind == DrRunKind::Test {
            // 고른 복구 지점이 쓰는 원본 네트워크 가운데 시험망 맵에 없는 것(`point_in_time`이면 가장 새 것과 다를 수 있다)
            let chosen: BTreeSet<String> = s
                .steps
                .iter()
                .filter_map(|st| st.backup_id)
                .filter_map(|id| backups.iter().find(|b| b.id == id))
                .flat_map(|b| b.spec.vm_spec.nics.iter().map(|n| n.network.clone()))
                .filter(|n| !plan.test_networks.contains_key(n))
                .collect();
            s.bubbles = chosen
                .into_iter()
                .enumerate()
                .map(|(i, source)| DrBubble {
                    name: bubble_network_name(&spec.plan_name, i + 1),
                    like: plan.networks.get(&source).unwrap_or(&source).clone(),
                    source,
                    state: BubbleState::Pending,
                    error: None,
                })
                .collect();
        }
        s
    }

    /// 할 일의 결과를 적는다. 스케줄러는 할 일을 한 뒤 이것을 부르고 상태를 저장한다(저장하기 전에 리더가 바뀌면 새 리더가
    /// 같은 할 일을 다시 받는다).
    pub fn record(&mut self, action: &DrAction, result: DrResult, now: u64) {
        let fail = |step: &mut DrStep, e: String| {
            set_phase(step, DrPhase::Failed, now);
            step.error = Some(e);
        };
        let cancelled = self.cancel_requested;
        match action {
            DrAction::CreateBubble { bubble, .. } | DrAction::DeleteNetwork { bubble, .. } => {
                let Some(b) = self.bubbles.get_mut(*bubble) else {
                    return;
                };
                match result {
                    DrResult::Failed(e) => {
                        b.state = BubbleState::Failed;
                        b.error = Some(e.clone());
                        self.error.get_or_insert(format!("network {}: {e}", b.name));
                    }
                    _ => {
                        b.state = match action {
                            DrAction::CreateBubble { .. } => BubbleState::Ready,
                            _ => BubbleState::Removed,
                        }
                    }
                }
            }
            DrAction::DiscardVm { step, vm, .. } => {
                let Some(st) = self.steps.get_mut(*step) else {
                    return;
                };
                match result {
                    DrResult::Failed(e) => {
                        st.discard_vm = None;
                        fail(
                            st,
                            format!("cannot delete VM {vm} left by the failed restore: {e}"),
                        );
                    }
                    DrResult::Retry(e) | DrResult::Busy(e) => st.retrying(e, now),
                    // 끄기·지우기를 냈다: VM이 없어지면 다시 복원한다.
                    _ => st.cleared(),
                }
            }
            DrAction::Restore { step, .. }
            | DrAction::Start { step, .. }
            | DrAction::DeleteVm { step, .. } => {
                let Some(st) = self.steps.get_mut(*step) else {
                    return;
                };
                match result {
                    DrResult::Task(id) => {
                        st.task = Some(id);
                        st.cleared();
                    }
                    DrResult::Restored { task, vm } => {
                        st.task = Some(task);
                        st.vm_id = Some(vm);
                        st.cleared();
                    }
                    DrResult::Retry(e) | DrResult::Busy(e) => st.retrying(e, now),
                    DrResult::Failed(e) => {
                        // 복원을 거절당했다(이름 겹침 등): 이 실행은 VM을 만들지 않았다.
                        if matches!(action, DrAction::Restore { .. }) {
                            st.new_vm = None;
                        }
                        fail(st, e);
                    }
                    // 장애 조치를 다시 돌림: 지난 실행에서 `ready`였던 이 계획의 VM은 건너뛴다(되살린 것으로 센다).
                    DrResult::Existing {
                        vm,
                        ready_before: true,
                    } => {
                        st.vm_id = Some(vm);
                        set_phase(st, DrPhase::Skipped, now);
                        st.error = Some("already recovered by this plan".into());
                        st.cleared();
                    }
                    // 지난 실행이 복원만 하고 켜지 못한 VM: 이어 받아 시작·기다림부터(리뷰 2).
                    DrResult::Existing { vm, .. } => {
                        st.vm_id = Some(vm);
                        set_phase(st, DrPhase::Starting, now);
                        st.notes.push(format!(
                            "took over VM {} that an earlier run of this plan restored",
                            st.new_vm.as_deref().unwrap_or(&st.vm)
                        ));
                        st.cleared();
                    }
                    // 시작: VM이 이미 켜져 있다.
                    DrResult::Done if matches!(action, DrAction::Start { .. }) => {
                        set_phase(st, DrPhase::Waiting, now);
                        st.cleared();
                    }
                    // 뒷정리: VM을 곧바로 지웠다(Task 없이 — 꺼진 VM, 지울 디스크 없음) 또는 이미 없었다.
                    DrResult::Done if matches!(action, DrAction::DeleteVm { .. }) => {
                        st.phase = DrPhase::Deleted;
                        st.task = None;
                        st.at = now;
                        st.cleared();
                    }
                    _ => {}
                }
            }
            DrAction::StartSource { step, vm } => {
                let Some(st) = self.steps.get_mut(*step) else {
                    return;
                };
                let Some(p) = &mut st.prepare else { return };
                match result {
                    // 운영 쪽이 답했지만 지금은 켤 수 없다(돌던 백업 등 — 409 `vm_busy`): 취소했어도 다시 한다.
                    DrResult::Busy(e) => {
                        st.retrying(format!("restarting the source VM {vm}: {e}"), now);
                    }
                    // 취소한 실행(prod가 죽어 disaster로 가려는 경우가 많다)은 닿지 않으면 한 번만 해 보고 기다리지 않는다.
                    DrResult::Retry(e) if cancelled => {
                        p.restarted = true;
                        p.restart_error = Some(e.clone());
                        st.notes
                            .push(format!("could not restart the source VM {vm}: {e}"));
                    }
                    DrResult::Retry(e) => {
                        st.retrying(format!("restarting the source VM {vm}: {e}"), now);
                    }
                    DrResult::Failed(e) => {
                        p.restarted = true;
                        p.restart_error = Some(e.clone());
                        st.notes
                            .push(format!("could not restart the source VM {vm}: {e}"));
                    }
                    _ => {
                        p.restarted = true;
                        st.notes.push(format!(
                            "restarted the source VM {vm} (it is not recovered here)"
                        ));
                        st.cleared();
                    }
                }
            }
            DrAction::ShutdownSource { step, .. }
            | DrAction::StopSource { step, .. }
            | DrAction::BackupSource { step, .. }
            | DrAction::ReplicateSource { step, .. }
            | DrAction::SyncReplica { step, .. } => {
                let Some(st) = self.steps.get_mut(*step) else {
                    return;
                };
                match result {
                    DrResult::SourceBackup { name, id } => {
                        if let Some(p) = &mut st.prepare {
                            p.source_backup = Some(name);
                            p.source_backup_id = Some(id);
                        }
                        st.cleared();
                    }
                    DrResult::Retry(e) | DrResult::Busy(e) => st.retrying(e, now),
                    DrResult::Failed(e) => fail(st, e),
                    _ => st.cleared(),
                }
            }
            DrAction::StartCleanup => {}
        }
    }

    /// 이 (시험) 실행을 치울 뒷정리 대상: 이 실행이 만든(복원 Task를 낸) 시험 VM(id와 이름 — 이름 겹침으로 복원을 거절당한
    /// 단계는 없다)과 거품 네트워크(지운 것 빼고). 그 VM·네트워크가 아직 있고 시험 라벨이 이 계획인지는 부르는 쪽이 본다.
    pub fn cleanup_target(&self, run: Uuid) -> DrCleanupTarget {
        let made: Vec<(String, Uuid)> = self
            .steps
            .iter()
            .filter_map(|s| {
                let id = s.vm_id?;
                Some((s.new_vm.clone().unwrap_or_else(|| test_vm_name(&s.vm)), id))
            })
            .collect();
        DrCleanupTarget {
            run,
            vms: made.iter().map(|(n, _)| n.clone()).collect(),
            vm_ids: made.iter().map(|(_, id)| *id).collect(),
            networks: self
                .bubbles
                .iter()
                .filter(|b| matches!(b.state, BubbleState::Ready | BubbleState::Pending))
                .map(|b| b.name.clone())
                .collect(),
        }
    }
}

/// 상태 기계 한 걸음(설계 §3.2 엔진). 끝난 실행은 그대로 돌려준다.
///
/// - 그룹은 차례로: 그룹의 모든 VM이 끝나면(`ready`·`failed`·`timed_out`·`skipped`) `delay_secs` 쉬고 다음 그룹.
/// - 그룹 안은 동시에: 복원·시작 Task가 실행 전체 `max_parallel`개, 노드마다 [`PER_NODE_PARALLEL`]개까지(노드를 아는 것만).
/// - VM은 복원 Task → (라이브 복원이 아니면) `vm-start` Task → 그룹의 `wait` → `ready`. 기다림이 `timeout_secs`를 넘으면
///   `timed_out`. 복원 Task가 도는 시간은 시간 제한에 들지 않는다(디스크 크기에 따름).
/// - `on_timeout: stop`이면 `failed`·`timed_out`이 하나라도 생기면 남은(`pending`) VM은 `skipped`, 진행 중인 것은 끝까지.
/// - 취소: 진행 중인 Task는 끝까지, 그 뒤 단계는 없다(`skipped`). 시험이면 끝날 때 [`DrAction::StartCleanup`].
/// - 단계에 Task id가 있으면 그 Task를 다시 내지 않는다. Task id가 없는 `restoring`·`starting`은 같은 할 일을 다시 낸다.
pub fn advance(
    spec: &DrRunSpec,
    current: &DrRunStatus,
    obs: &DrObservation,
) -> (DrRunStatus, Vec<DrAction>) {
    let mut s = current.clone();
    let mut actions = Vec::new();
    if s.state.is_finished() {
        return (s, actions);
    }
    if spec.kind == DrRunKind::Cleanup {
        advance_cleanup(spec, &mut s, obs, &mut actions);
    } else {
        advance_recovery(spec, &mut s, obs, &mut actions);
    }
    if progress(current) != progress(&s)
        || (busy(&s, obs) && obs.now >= s.progress_at + PROGRESS_MARK_SECS)
    {
        s.progress_at = obs.now;
    }
    (s, actions)
}

/// 바뀐 것이 없어도 나아가는 중이면 이만큼마다 `progress_at`을 올린다(초 — 틱마다 쓰지 않게)
const PROGRESS_MARK_SECS: u64 = 60;

/// 상태가 바뀌지 않아도 멈춘 것이 아닌지(리뷰 2): 도는 Task(복원·시작·라이브 복원의 디스크 옮기기 — 복원 Task는 진행률을
/// 알리지 않는다)가 있거나, 상한이 있는 기다림(그룹의 `wait` — `timeout_secs`, 그룹 사이 `delay_secs`, 일시 오류가 없는 계획된
/// 이전 준비 — 단계 상한) 중이면. 그 기다림은 제 상한이 끝낸다. 일시 오류를 다시 하는 중이거나 Task가 줄만 서 있으면 아니다.
fn busy(s: &DrRunStatus, obs: &DrObservation) -> bool {
    s.state == DrRunState::Running
        && (s.delay_until.is_some_and(|t| obs.now < t)
            || s.steps.iter().any(|st| {
                st.phase == DrPhase::Waiting
                    || (st.phase == DrPhase::Preparing && st.last_error.is_none())
                    || st
                        .task
                        .into_iter()
                        .chain(st.copy_task)
                        .any(|t| obs.running_tasks.contains(&t))
            }))
}

/// 나아감을 견주는 것: 그룹·상태·거품, 단계마다 단계·Task·복구 지점·준비 단계(일시 오류·라벨 다시 달기는 빼고)
type Progress = (
    u32,
    DrRunState,
    Vec<BubbleState>,
    Vec<(DrPhase, Option<Uuid>, Option<Uuid>, Option<PrepareStage>)>,
);

fn progress(s: &DrRunStatus) -> Progress {
    (
        s.group,
        s.state,
        s.bubbles.iter().map(|b| b.state).collect(),
        s.steps
            .iter()
            .map(|st| {
                (
                    st.phase,
                    st.task,
                    st.backup_id,
                    st.prepare.as_ref().map(|p| p.stage),
                )
            })
            .collect(),
    )
}

/// Task 결과. Task가 없어졌으면 `done`(그 단계가 바라던 것 — 예: VM이 있음)으로 판단한다.
fn outcome(obs: &DrObservation, task: Uuid, done: bool) -> TaskOutcome {
    match obs.tasks.get(&task) {
        Some(o) => o.clone(),
        None if done => TaskOutcome::Succeeded,
        None => TaskOutcome::Failed(format!("task {task} is gone")),
    }
}

/// 게스트가 보고한 주소 가운데 전역 주소가 있는지(루프백·링크 로컬·미지정·멀티캐스트 빼고)
pub(crate) fn has_global(ips: &[IpAddr]) -> bool {
    ips.iter().any(|ip| match ip {
        IpAddr::V4(a) => {
            !(a.is_loopback() || a.is_link_local() || a.is_unspecified() || a.is_multicast())
        }
        IpAddr::V6(a) => {
            !(a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || (a.segments()[0] & 0xffc0) == 0xfe80)
        }
    })
}

fn wait_met(wait: DrWait, vm: &VmObservation, rules: &[DrIpRule]) -> bool {
    match wait {
        DrWait::Running => vm.running,
        DrWait::Guest => vm.running && vm.guest,
        DrWait::Ip => {
            let expected: Vec<IpAddr> = rules.iter().filter_map(DrIpRule::expected_ip).collect();
            vm.running
                && if expected.is_empty() {
                    has_global(&vm.ips)
                } else {
                    expected.iter().all(|e| vm.ips.contains(e))
                }
        }
    }
}

fn set_phase(step: &mut DrStep, phase: DrPhase, now: u64) {
    if matches!(phase, DrPhase::Failed | DrPhase::TimedOut) && !step.phase.is_terminal() {
        step.failed_in = Some(step.phase);
    }
    step.phase = phase;
    step.task = None;
    step.at = now;
}

fn advance_recovery(
    spec: &DrRunSpec,
    s: &mut DrRunStatus,
    obs: &DrObservation,
    actions: &mut Vec<DrAction>,
) {
    let plan = &spec.plan_spec;
    let now = obs.now;
    let planned = spec.kind == DrRunKind::FailoverPlanned;
    let groups: Vec<&DrGroup> = plan.groups.iter().collect();
    let group_of = |name: &str| groups.iter().position(|g| g.name == name);
    let vm_of = |name: &str| plan.vms().find(|(_, v)| v.vm == name).map(|(_, v)| v);
    let live = |name: &str| vm_of(name).is_some_and(|v| v.live);

    // 1. 진행 중인 단계를 관찰로 옮긴다.
    for step in &mut s.steps {
        let new_vm = step.new_vm.clone().unwrap_or_default();
        let seen = seen_vm(obs, step);
        if let Some(node) = seen.and_then(|v| v.node.clone()) {
            step.node = Some(node);
        }
        // 라이브 복원: VM이 켜진 뒤에도 디스크를 옮기는 복원 Task를 따로 지켜본다.
        if let Some(t) = step.copy_task {
            match outcome(obs, t, true) {
                TaskOutcome::Running => {}
                TaskOutcome::Succeeded => step.copy_task = None,
                TaskOutcome::Failed(e) => {
                    step.copy_task = None;
                    step.notes.push(format!(
                        "the live restore did not finish copying the disks: {e}"
                    ));
                    step.copy_error = Some(e);
                }
            }
        }
        // 지울 VM(실패한 복원이 남긴 것)이 없어졌으면 다시 복원한다.
        if let Some(id) = step.discard_vm
            && obs.vms.get(&new_vm).is_none_or(|v| v.id != Some(id))
        {
            step.discard_vm = None;
        }
        match (step.phase, step.task) {
            (DrPhase::Restoring, Some(t)) => match outcome(obs, t, seen.is_some()) {
                // 라이브 복원은 Task가 VM을 켜면 다음으로 넘어간다(RTO는 켜진 때 — 복사 끝을 기다리지 않는다).
                TaskOutcome::Running if live(&step.vm) && seen.is_some_and(|v| v.running) => {
                    set_phase(step, DrPhase::Waiting, now);
                    step.copy_task = Some(t);
                }
                TaskOutcome::Running => {}
                TaskOutcome::Succeeded if live(&step.vm) => set_phase(step, DrPhase::Waiting, now),
                TaskOutcome::Succeeded => set_phase(step, DrPhase::Starting, now),
                TaskOutcome::Failed(e) => {
                    let made = seen.and_then(|v| v.id);
                    restore_failed(spec, step, obs, made, e, planned, now);
                }
            },
            (DrPhase::Starting, Some(t)) => {
                match outcome(obs, t, seen.is_some_and(|v| v.running)) {
                    TaskOutcome::Running => {}
                    TaskOutcome::Succeeded => set_phase(step, DrPhase::Waiting, now),
                    TaskOutcome::Failed(e) => {
                        set_phase(step, DrPhase::Failed, now);
                        step.error = Some(e);
                    }
                }
            }
            _ => {}
        }
        // 시작이 끝난 VM은 같은 걸음에 기다림도 본다.
        if step.phase == DrPhase::Waiting {
            let Some(g) = group_of(&step.group).map(|i| groups[i]) else {
                continue;
            };
            let rules = vm_of(&step.vm).map(|v| v.ip.as_slice()).unwrap_or(&[]);
            match seen {
                None => {
                    set_phase(step, DrPhase::Failed, now);
                    step.error = Some(format!("VM {new_vm} is gone"));
                }
                Some(v) if wait_met(g.wait, v, rules) => set_phase(step, DrPhase::Ready, now),
                Some(_) if now >= step.at + u64::from(g.timeout_secs) => {
                    set_phase(step, DrPhase::TimedOut, now);
                    step.error = Some(format!(
                        "not {} after {} s",
                        match g.wait {
                            DrWait::Running => "running",
                            DrWait::Guest => "answering the guest agent",
                            DrWait::Ip => "reporting its address",
                        },
                        g.timeout_secs
                    ));
                }
                Some(_) => {}
            }
        }
    }

    // 2. 계획된 이전은 운영 쪽 준비가 모두 끝나야 그룹을 시작한다. 준비는 전부 아니면 전무다(리뷰 2): 어느 VM이든 준비가
    //    실패하면 `on_timeout`과 상관없이 하나도 복원하지 않고, 이 실행이 끈 운영 VM을 모두 다시 켠다(앱이 두 사이트로
    //    갈리지 않게).
    if planned && s.prepare_secs.is_none() && !s.cancel_requested && !s.stopping {
        let done = advance_prepare(spec, s, obs, actions);
        if let Some(bad) = s.steps.iter().find(|st| prepare_failed(st)) {
            s.stopping = true;
            s.error.get_or_insert(format!(
                "preparing {} on the source cluster failed; a planned failover recovers all VMs or none, so nothing is recovered here and the source VMs this run stopped are started again",
                bad.vm
            ));
        } else if !done {
            source_tail(s, now, actions);
            return;
        } else {
            s.prepare_secs = Some(now.saturating_sub(s.started_at));
        }
    }

    // 3. 시험의 거품 네트워크(되살릴 VM이 하나도 없으면 만들지 않는다)
    if s.steps.iter().all(|st| st.phase.is_terminal()) {
        s.bubbles.retain(|b| b.state != BubbleState::Pending);
    }
    for (i, b) in s.bubbles.iter_mut().enumerate() {
        if b.state == BubbleState::Pending {
            if obs.test_networks.contains(&b.name) {
                b.state = BubbleState::Ready;
            } else if obs.networks.contains(&b.name) {
                // 같은 이름의 남의 네트워크는 격리를 알 수 없다: 쓰지 않는다.
                b.state = BubbleState::Failed;
                b.error = Some(format!(
                    "a network named {} exists and is not a test network of plan {}",
                    b.name, spec.plan_name
                ));
            } else {
                actions.push(DrAction::CreateBubble {
                    bubble: i,
                    name: b.name.clone(),
                    like: b.like.clone(),
                });
            }
        }
    }
    if let Some(b) = s.bubbles.iter().find(|b| b.state == BubbleState::Failed) {
        let e = b.error.clone().unwrap_or_default();
        s.error.get_or_insert(format!("network {}: {e}", b.name));
        s.stopping = true;
    }
    let bubbles_ready = s.bubbles.iter().all(|b| b.state == BubbleState::Ready);

    // 4. 취소·멈춤: 새 단계를 내지 않는다.
    check_stop(plan, s);
    if s.cancel_requested || s.stopping {
        actions.retain(|a| !matches!(a, DrAction::CreateBubble { .. }));
        for step in &mut s.steps {
            let skip = match step.phase {
                DrPhase::Pending | DrPhase::Preparing => true,
                // 취소는 진행 중인 Task 뒤의 단계도 없다.
                DrPhase::Starting | DrPhase::Restoring if step.task.is_none() => s.cancel_requested,
                DrPhase::Waiting => s.cancel_requested,
                _ => false,
            };
            if skip {
                // 다시 복원하려고 지우던 VM은 기록에 둔다(뒷정리·라벨이 찾는다).
                if let Some(id) = step.discard_vm.take() {
                    step.vm_id = Some(id);
                }
                set_phase(step, DrPhase::Skipped, now);
                step.error = Some(
                    if s.cancel_requested {
                        "cancelled"
                    } else {
                        "skipped after a failure"
                    }
                    .into(),
                );
            }
        }
    }
    source_tail(s, now, actions);

    // 5. 그룹 차례
    if !(s.cancel_requested || s.stopping) && bubbles_ready {
        loop {
            let g = s.group as usize;
            let Some(group) = groups.get(g) else { break };
            let done = s
                .steps
                .iter()
                .filter(|st| st.group == group.name)
                .all(|st| st.phase.is_terminal());
            if !done {
                dispatch(spec, s, g, now, true, actions);
                break;
            }
            if g + 1 >= groups.len() {
                s.group = groups.len() as u32;
                break;
            }
            if group.delay_secs > 0 {
                let until = *s
                    .delay_until
                    .get_or_insert(now + u64::from(group.delay_secs));
                if now < until {
                    break;
                }
            }
            s.delay_until = None;
            s.group += 1;
        }
    } else if s.stopping && !s.cancel_requested {
        // 멈춤: 새 VM은 없지만 진행 중인 VM(지금 그룹)은 끝까지 — 복원이 끝난 VM은 시작한다.
        let g = s.group as usize;
        if g < groups.len() {
            dispatch(spec, s, g, now, false, actions);
        }
    }

    // 6. 끝: 모든 단계가 끝나고, 라이브 복원의 복사가 끝나고, 되살린 VM에 라벨이 붙고, 운영 쪽 다시 켜기가 끝났을 때
    let settled = s.steps.iter().all(|st| {
        st.phase.is_terminal()
            && st.copy_task.is_none()
            && labelled(obs, st)
            && !restart_pending(st)
    });
    if settled && actions.is_empty() {
        finish(spec, s, now, actions);
    }
}

/// 복원 Task가 실패했다(리뷰 2): 실패가 VM을 남겼으면(라이브 복원은 VM을 먼저 만든다) 그 VM을 지운 뒤 다시 한다.
/// - 일시 오류(노드·풀·자리·닿지 않음)면 같은 사본으로 한 번 더.
/// - 그 밖(데이터가 깨진 사본일 수 있음)이면 다음 오래된 복구 지점으로(같은 전체 백업을 바탕으로 한 사슬은 빼고). 잃은
///   시간은 `lost_secs`, 실행은 `partial`이 된다. 계획된 이전은 막 보낸 사본뿐이라 오래된 사본으로 가지 않는다.
/// - 다시 할 것이 없으면 그 VM `failed`(남은 VM은 기록에 둔다 — 뒷정리·라벨이 찾는다).
fn restore_failed(
    spec: &DrRunSpec,
    step: &mut DrStep,
    obs: &DrObservation,
    made: Option<Uuid>,
    e: String,
    planned: bool,
    now: u64,
) {
    let current = step.backup.clone().unwrap_or_default();
    let again = transient_restore_error(&e) && step.tried.last() != Some(&current);
    let retry = if again {
        step.notes.push(format!(
            "restoring {current} failed ({e}); trying the same recovery point again"
        ));
        step.tried.push(current);
        true
    } else if let Some((copy, lost)) = (!planned).then(|| older_point(spec, step, obs)).flatten() {
        step.notes.push(format!(
            "restoring {current} failed ({e}); trying the older recovery point {} ({lost} s older than the first choice)",
            copy.name
        ));
        step.tried.push(current);
        step.choose(copy);
        step.lost_secs = Some(lost);
        true
    } else {
        false
    };
    if retry {
        step.discard_vm = made;
        step.vm_id = None;
        set_phase(step, DrPhase::Restoring, now);
        return;
    }
    set_phase(step, DrPhase::Failed, now);
    step.error = Some(e);
    if made.is_none() {
        step.new_vm = None;
        step.vm_id = None;
    }
}

/// 복원 Task의 실패가 사본과 상관없는 일시 오류인지(같은 사본으로 다시 해 볼 만한지)
fn transient_restore_error(e: &str) -> bool {
    const HINTS: [&str; 11] = [
        "no space",
        "not enough space",
        "enospc",
        "quota",
        "offline",
        "not online",
        "unreachable",
        "timed out",
        "connection",
        "unavailable",
        "not available",
    ];
    let e = e.to_ascii_lowercase();
    HINTS.iter().any(|h| e.contains(h))
}

/// 단계가 가리키는 VM(이름으로 보되, 이 실행이 만든 VM id를 알면 그 VM일 때만 — 같은 이름의 남의 VM은 보지 않는다)
fn seen_vm<'a>(obs: &'a DrObservation, step: &DrStep) -> Option<&'a VmObservation> {
    let name = step.new_vm.as_deref()?;
    obs.vms
        .get(name)
        .filter(|v| step.vm_id.is_none() || v.id == step.vm_id)
}

/// 이 실행이 만든 VM에 라벨이 붙었는지(없어졌으면 참)
fn labelled(obs: &DrObservation, step: &DrStep) -> bool {
    step.vm_id.is_none() || seen_vm(obs, step).is_none_or(|v| v.labelled)
}

/// 복원이 실패한 단계가 다음에 쓸 더 오래된 복구 지점(과 처음 고른 지점보다 오래된 초): 써 본 사본 수가
/// [`MAX_RESTORE_ATTEMPTS`]보다 적고, 지금 사본보다 앞서 만든 것 가운데 가장 새 것(검증 실패·사슬 깨짐 빼고, `point_in_time`
/// 안에서, 써 본 사본과 같은 전체 백업을 바탕으로 한 사슬도 빼고 — 깨진 바탕을 다시 읽지 않는다)
fn older_point<'a>(
    spec: &DrRunSpec,
    step: &DrStep,
    obs: &'a DrObservation,
) -> Option<(&'a Backup, u64)> {
    let tried: BTreeSet<&str> = step
        .tried
        .iter()
        .map(String::as_str)
        .chain(step.backup.as_deref())
        .collect();
    if tried.len() >= MAX_RESTORE_ATTEMPTS {
        return None;
    }
    let ca = obs.source_ca.as_deref()?;
    let by_id: HashMap<Uuid, &Backup> = obs.backups.iter().map(|b| (b.id, b)).collect();
    let by_name = |n: &str| obs.backups.iter().find(|b| b.name == n);
    let current = obs
        .backups
        .iter()
        .find(|b| Some(b.id) == step.backup_id)?
        .status
        .created_at?;
    let first = step
        .tried
        .first()
        .and_then(|n| by_name(n))
        .and_then(|b| b.status.created_at)
        .unwrap_or(current);
    let bases: BTreeSet<Uuid> = tried
        .iter()
        .filter_map(|n| by_name(n))
        .map(|b| chain_root(b, &by_id))
        .collect();
    recovery_points(&step.vm, &obs.backups, ca, spec.point_in_time)
        .into_iter()
        .find(|b| {
            b.status.created_at.is_some_and(|at| at < current)
                && !tried.contains(b.name.as_str())
                && !bases.contains(&chain_root(b, &by_id))
        })
        .map(|b| {
            let at = b.status.created_at.unwrap_or(0);
            (b, first.saturating_sub(at))
        })
}

/// 사슬의 바탕(전체 백업)의 id(부모가 없으면 그 백업)
fn chain_root(b: &Backup, by_id: &HashMap<Uuid, &Backup>) -> Uuid {
    let mut cur = b;
    for _ in 0..=by_id.len() {
        match cur.status.parent.and_then(|p| by_id.get(&p)) {
            Some(parent) => cur = parent,
            None => break,
        }
    }
    cur.id
}

/// 계획된 이전에서 운영 쪽 준비(정지·백업·복제)가 실패한 단계
fn prepare_failed(st: &DrStep) -> bool {
    st.phase == DrPhase::Failed
        && st
            .prepare
            .as_ref()
            .is_some_and(|p| p.stage != PrepareStage::Done)
}

/// 계획된 이전: 이 실행이 끄고 되살리지 못한 운영 VM(준비에서 실패했거나 복원 전에 건너뜀)
fn not_recovered(st: &DrStep) -> bool {
    match st.phase {
        DrPhase::Skipped => st.vm_id.is_none(),
        DrPhase::Failed => prepare_failed(st),
        _ => false,
    }
}

/// 운영 쪽 다시 켜기가 아직 끝나지 않음(켬·영구 실패·상한 전)
fn restart_pending(st: &DrStep) -> bool {
    st.prepare
        .as_ref()
        .is_some_and(|p| p.stopped && !p.restarted && not_recovered(st))
}

/// 계획된 이전의 운영 쪽 뒤처리: 끝난(실패·건너뜀) 단계의 운영 쪽 할 일은 버리고(멈춤·취소로 건너뛴 VM에 shutdown을 보내지
/// 않는다), 이 실행이 끄고 되살리지 못한 VM — 준비에서 실패했거나 복원 전에 건너뛴 것 — 은 운영 쪽에서 다시 켠다. 다시
/// 켜기는 물러서며(1분~5분) 처음부터 [`RESTART_LIMIT_SECS`]까지 해 보고, 실행은 그것이 끝나야 끝난다(리뷰 2).
fn source_tail(s: &mut DrRunStatus, now: u64, actions: &mut Vec<DrAction>) {
    let steps = &s.steps;
    let mut unsent = Vec::new();
    actions.retain(|a| match a {
        DrAction::ShutdownSource { step, .. }
        | DrAction::StopSource { step, .. }
        | DrAction::BackupSource { step, .. }
        | DrAction::ReplicateSource { step, .. }
        | DrAction::SyncReplica { step, .. } => {
            let keep = steps.get(*step).is_some_and(|st| !st.phase.is_terminal());
            if !keep && matches!(a, DrAction::ShutdownSource { .. }) {
                unsent.push(*step);
            }
            keep
        }
        _ => true,
    });
    // 첫 shutdown을 보내지 않았으면 이 실행이 끈 VM이 아니다.
    for i in unsent {
        if let Some(p) = s.steps.get_mut(i).and_then(|st| st.prepare.as_mut()) {
            p.stopped = false;
            p.requested_at = None;
            p.stage_at = None;
        }
    }
    for (i, st) in s.steps.iter_mut().enumerate() {
        if !restart_pending(st) {
            continue;
        }
        let Some(p) = &mut st.prepare else { continue };
        let first = *p.restart_at.get_or_insert(now);
        // 물러섬: 처음 부른 때부터 지난 시간의 1/4(1분~5분)
        let wait = (now.saturating_sub(first) / 4).clamp(RETRY_SECS, RESTART_MAX_BACKOFF_SECS);
        if now >= first + RESTART_LIMIT_SECS {
            p.restarted = true;
            let e = format!("gave up after {RESTART_LIMIT_SECS} s");
            p.restart_error = Some(
                st.last_error
                    .clone()
                    .map_or(e.clone(), |l| format!("{e}: {l}")),
            );
            st.notes.push(format!(
                "gave up restarting the source VM {}; start it on the source cluster",
                st.vm
            ));
        } else if first == now || p.requested_at.is_none_or(|t| now >= t + wait) {
            p.requested_at = Some(now);
            actions.push(DrAction::StartSource {
                step: i,
                vm: st.vm.clone(),
            });
        }
    }
}

/// `on_timeout: stop`이고 실패·시간 초과가 있으면 멈춤
fn check_stop(plan: &RecoveryPlanSpec, s: &mut DrRunStatus) {
    if plan.on_timeout == OnTimeout::Stop
        && s.steps
            .iter()
            .any(|st| matches!(st.phase, DrPhase::Failed | DrPhase::TimedOut))
    {
        s.stopping = true;
    }
}

/// 그룹 `g`의 VM에 복원·시작을 낸다(동시성 안에서, 계획 차례로). `new`가 거짓이면 `pending` VM은 시작하지 않고 진행 중인
/// VM의 다음 Task만 낸다.
fn dispatch(
    spec: &DrRunSpec,
    s: &mut DrRunStatus,
    g: usize,
    now: u64,
    new: bool,
    actions: &mut Vec<DrAction>,
) {
    let plan = &spec.plan_spec;
    let group = &plan.groups[g];
    // 라이브 복원은 VM이 켜진 뒤에도 디스크를 옮기는 동안 동시성에 든다(리뷰 2).
    let busy = |st: &DrStep| st.phase.in_flight() || st.copy_task.is_some();
    let mut in_flight = s.steps.iter().filter(|st| busy(st)).count();
    let mut per_node: BTreeMap<String, usize> = BTreeMap::new();
    for st in s.steps.iter().filter(|st| busy(st)) {
        if let Some(n) = &st.node {
            *per_node.entry(n.clone()).or_default() += 1;
        }
    }
    let max = spec.max_parallel.max(1) as usize;
    let test = spec.kind == DrRunKind::Test;
    let bubble_map: BTreeMap<String, String> = s
        .bubbles
        .iter()
        .map(|b| (b.source.clone(), b.name.clone()))
        .collect();
    for i in 0..s.steps.len() {
        if s.steps[i].group != group.name {
            continue;
        }
        let Some(v) = group.vms.iter().find(|v| v.vm == s.steps[i].vm) else {
            continue;
        };
        let step = &mut s.steps[i];
        match (step.phase, step.task) {
            (DrPhase::Pending, _) if new => {
                if in_flight >= max {
                    continue;
                }
                if let Some(n) = &step.node
                    && per_node.get(n).copied().unwrap_or(0) >= PER_NODE_PARALLEL
                {
                    continue;
                }
                in_flight += 1;
                if let Some(n) = &step.node {
                    *per_node.entry(n.clone()).or_default() += 1;
                }
                step.new_vm = Some(if test {
                    test_vm_name(&v.vm)
                } else {
                    v.vm.clone()
                });
                set_phase(step, DrPhase::Restoring, now);
                actions.push(restore_action(spec, i, step, v, &bubble_map));
            }
            (DrPhase::Restoring, None) => match step.discard_vm {
                Some(id) => actions.push(DrAction::DiscardVm {
                    step: i,
                    vm: step.new_vm.clone().unwrap_or_default(),
                    id,
                }),
                None => actions.push(restore_action(spec, i, step, v, &bubble_map)),
            },
            (DrPhase::Starting, None) => actions.push(DrAction::Start {
                step: i,
                vm: step.new_vm.clone().unwrap_or_default(),
            }),
            _ => {}
        }
    }
}

fn restore_action(
    spec: &DrRunSpec,
    i: usize,
    step: &DrStep,
    v: &DrVm,
    bubbles: &BTreeMap<String, String>,
) -> DrAction {
    let plan = &spec.plan_spec;
    let test = spec.kind == DrRunKind::Test;
    let networks = if test {
        let mut m = plan.test_networks.clone();
        m.extend(bubbles.iter().map(|(k, v)| (k.clone(), v.clone())));
        m
    } else {
        plan.networks.clone()
    };
    DrAction::Restore {
        step: i,
        backup: step.backup_id.unwrap_or_default(),
        name: step.new_vm.clone().unwrap_or_default(),
        pool: v.pool.clone().unwrap_or_else(|| plan.pool.clone()),
        node: v.node.clone(),
        folder: if test {
            Some(test_folder(&spec.plan_name))
        } else {
            plan.folder.clone()
        },
        networks,
        security_groups: plan.security_groups.clone(),
        ip: v.ip.clone(),
        live: v.live,
        label: (
            if test { DR_TEST_LABEL } else { DR_LABEL }.to_string(),
            spec.plan_name.clone(),
        ),
    }
}

/// 계획된 이전의 운영 쪽 준비(설계 §3.2): 그룹 역순으로 shutdown(5분 뒤 stop) → 새 백업 → 이 클러스터로 복제 → 사본이
/// 오면 그 VM은 `pending`. 연속 복제하는 VM은 백업 대신 꺼진 뒤의 시점을 기다린다. 모두 끝났으면 참. 원격에 닿지 않으면 기다리고 그 까닭을 단계의 `last_error`에 적는다(사람이 취소할
/// 수 있다). 단계마다 상한이 있다: 꺼지기 [`PREPARE_STOP_LIMIT_SECS`], 백업·복제 [`PREPARE_COPY_LIMIT_SECS`]. 뒤 그룹부터
/// 보므로 한 걸음에 뒤 그룹이 꺼진 것을 보고 앞 그룹의 shutdown을 낸다.
fn advance_prepare(
    spec: &DrRunSpec,
    s: &mut DrRunStatus,
    obs: &DrObservation,
    actions: &mut Vec<DrAction>,
) -> bool {
    let plan = &spec.plan_spec;
    let group_index: BTreeMap<&str, usize> = plan
        .groups
        .iter()
        .enumerate()
        .map(|(i, g)| (g.name.as_str(), i))
        .collect();
    let gi = |st: &DrStep| group_index.get(st.group.as_str()).copied().unwrap_or(0);
    match &obs.source {
        None => {
            let e = format!(
                "{SOURCE_READ}: {}",
                obs.source_error.as_deref().unwrap_or("no answer")
            );
            for st in s
                .steps
                .iter_mut()
                .filter(|st| st.phase == DrPhase::Preparing)
            {
                // 토큰이 거절됨(401·403): 다시 해도 같다 — 그 VM의 실패(리뷰 2)
                if obs.source_denied {
                    set_phase(st, DrPhase::Failed, obs.now);
                    st.error = Some(e.clone());
                } else {
                    st.retrying(e.clone(), obs.now);
                }
            }
        }
        Some(src) => {
            let by_id: HashMap<Uuid, &Backup> = obs.backups.iter().map(|b| (b.id, b)).collect();
            let replicated: BTreeSet<&str> = plan.replicated().map(|v| v.vm.as_str()).collect();
            let mut order: Vec<usize> = (0..s.steps.len()).collect();
            order.sort_by_key(|&i| std::cmp::Reverse(gi(&s.steps[i])));
            for i in order {
                if s.steps[i]
                    .last_error
                    .as_deref()
                    .is_some_and(|e| e.starts_with(SOURCE_READ))
                {
                    s.steps[i].cleared();
                }
                let g = gi(&s.steps[i]);
                // 뒤 그룹이 모두 꺼졌는지(이 그룹의 shutdown을 시작해도 되는지)
                let later_stopped = s.steps.iter().filter(|st| gi(st) > g).all(|st| {
                    st.phase != DrPhase::Preparing
                        || st.prepare.as_ref().is_some_and(|p| {
                            !matches!(p.stage, PrepareStage::Shutdown | PrepareStage::Stop)
                        })
                });
                let last_copy = match replicated.contains(s.steps[i].vm.as_str()) {
                    true => PrepareStage::Sync,
                    false => PrepareStage::Backup,
                };
                let ready = later_stopped.then_some(last_copy);
                // 단계가 할 일 없이 넘어가면 같은 걸음에 다음 단계도 본다.
                for _ in 0..4 {
                    if !prepare_step(&mut s.steps[i], i, ready, src, obs, &by_id, actions) {
                        break;
                    }
                }
            }
        }
    }
    s.steps.iter().all(|st| st.phase != DrPhase::Preparing)
}

/// 운영 쪽을 읽지 못한 일시 오류의 머리(다시 읽으면 비운다)
const SOURCE_READ: &str = "cannot read the source cluster";

/// 준비 중인 VM 하나를 한 단계 본다. `ready`는 꺼진 뒤 할 단계이고, 뒤 그룹이 아직 꺼지지 않았으면 없다. 할 일 없이 다음 단계로
/// 넘어갔으면 참.
fn prepare_step(
    step: &mut DrStep,
    i: usize,
    ready: Option<PrepareStage>,
    src: &SourceObservation,
    obs: &DrObservation,
    by_id: &HashMap<Uuid, &Backup>,
    actions: &mut Vec<DrAction>,
) -> bool {
    let now = obs.now;
    if step.phase != DrPhase::Preparing {
        return false;
    }
    let Some(p) = step.prepare.as_mut() else {
        return false;
    };
    let vm = step.vm.clone();
    let mut failed = None;
    let mut moved = false;
    let over = |at: Option<u64>, limit: u64| at.is_some_and(|t| now >= t + limit);
    match p.stage {
        PrepareStage::Shutdown if ready.is_none() => {}
        PrepareStage::Shutdown | PrepareStage::Stop => match src.vms.get(&vm) {
            None => {
                // 운영 쪽에 없는 VM은 다시 켤 것도 없다.
                p.stopped = false;
                failed = Some(format!("VM {vm} is not on the source cluster"));
            }
            Some(true) => {
                p.stage = ready.unwrap_or(p.stage);
                p.requested_at = None;
                p.stage_at = Some(now);
                moved = true;
            }
            Some(false) if over(p.stage_at, PREPARE_STOP_LIMIT_SECS) => {
                failed = Some(format!(
                    "the source VM {vm} did not stop within {PREPARE_STOP_LIMIT_SECS} s"
                ));
            }
            Some(false) => match (p.stage, p.requested_at) {
                (PrepareStage::Shutdown, None) => {
                    p.requested_at = Some(now);
                    p.stage_at = Some(now);
                    p.stopped = true;
                    actions.push(DrAction::ShutdownSource { step: i, vm });
                }
                (PrepareStage::Shutdown, Some(t)) if now >= t + SHUTDOWN_GRACE_SECS => {
                    p.stage = PrepareStage::Stop;
                    p.requested_at = Some(now);
                    p.stopped = true;
                    actions.push(DrAction::StopSource { step: i, vm });
                }
                (PrepareStage::Stop, Some(t)) if now >= t + RETRY_SECS => {
                    p.requested_at = Some(now);
                    actions.push(DrAction::StopSource { step: i, vm });
                }
                _ => {}
            },
        },
        _ if over(p.stage_at, PREPARE_COPY_LIMIT_SECS) => {
            failed = Some(format!(
                "the source backup and copy of {vm} did not finish within {PREPARE_COPY_LIMIT_SECS} s"
            ));
        }
        PrepareStage::Backup => match &p.source_backup {
            None => {
                if p.requested_at.is_none_or(|t| now >= t + RETRY_SECS) {
                    p.requested_at = Some(now);
                    actions.push(DrAction::BackupSource { step: i, vm });
                }
            }
            Some(name) => match src.backups.get(name) {
                Some(b) if b.error.is_some() => {
                    failed = Some(format!(
                        "source backup {name}: {}",
                        b.error.clone().unwrap_or_default()
                    ));
                }
                Some(b) if b.ready => {
                    p.stage = PrepareStage::Replicate;
                    p.requested_at = None;
                    moved = true;
                }
                _ => {}
            },
        },
        PrepareStage::Replicate => {
            let name = p.source_backup.clone().unwrap_or_default();
            let copy = obs.backups.iter().find(|b| {
                b.spec.origin.as_ref().is_some_and(|o| {
                    Some(o.backup) == p.source_backup_id
                        && obs.source_ca.as_deref() == Some(o.ca_fingerprint.as_str())
                }) && chain_ready(b, by_id)
            });
            if let Some(copy) = copy {
                p.stage = PrepareStage::Done;
                p.requested_at = None;
                step.choose(copy);
                set_phase(step, DrPhase::Pending, now);
                step.cleared();
                return false;
            }
            match src.backups.get(&name).and_then(|b| b.replica_error.clone()) {
                Some(e) => failed = Some(format!("replicating {name}: {e}")),
                // 운영 쪽은 이미 가는 복제를 다시 내지 않으므로 답이 없었던 부름도 다시 보낸다.
                None if p.requested_at.is_none_or(|t| now >= t + RETRY_SECS) => {
                    p.requested_at = Some(now);
                    actions.push(DrAction::ReplicateSource {
                        step: i,
                        backup: name,
                    });
                }
                None => {}
            }
        }
        PrepareStage::Sync => {
            let since = p.stage_at;
            let Some(r) = obs.replicas.get(&vm) else {
                step.retrying(format!("VM {vm} has no replica on this cluster"), now);
                return false;
            };
            // 켜져 있을 때 시작한 회차는 마지막 쓰기를 놓친다.
            let last = |p: &&replica::ReplicaPoint| {
                r.recovered || (p.source_stopped && Some(p.at) >= since)
            };
            let point = r.points.iter().rev().find(last).map(|p| p.id);
            if let Some(copy) = obs.backups.iter().find(|b| Some(b.id) == point) {
                p.stage = PrepareStage::Done;
                p.requested_at = None;
                step.choose(copy);
                set_phase(step, DrPhase::Pending, now);
                step.cleared();
                return false;
            }
            if p.requested_at.is_none_or(|t| now >= t + RETRY_SECS) {
                p.requested_at = Some(now);
                let vm = vm.clone();
                actions.push(DrAction::SyncReplica { step: i, vm });
            }
            // 끈 뒤에 해 본 회차의 오류만 본다.
            if let Some(e) = r.error.as_ref().filter(|_| r.last_try >= since) {
                let e = format!("replicating {vm}: {e}");
                match r.failed {
                    true => failed = Some(e),
                    false => step.retrying(e, now),
                }
            }
        }
        PrepareStage::Done => {}
    }
    if let Some(e) = failed {
        set_phase(step, DrPhase::Failed, now);
        step.error = Some(e);
        return false;
    }
    moved
}

/// 실행을 끝낸다: 결과·끝난 시각·RTO. 취소한 시험은 뒷정리를 시작한다(장애 조치가 끊은 시험은 그 장애 조치가 끝난 뒤).
fn finish(spec: &DrRunSpec, s: &mut DrRunStatus, now: u64, actions: &mut Vec<DrAction>) {
    // 다시 돌린 장애 조치가 건너뛴 "이미 되살린" VM(`skipped`이고 VM id가 있음)도 되살린 것으로 센다.
    let ok = |st: &DrStep| {
        matches!(st.phase, DrPhase::Ready | DrPhase::Deleted)
            || (st.phase == DrPhase::Skipped && st.vm_id.is_some() && !s.cancel_requested)
    };
    let all = s.steps.iter().all(ok);
    let any = s.steps.iter().any(ok);
    let bubbles_ok = s
        .bubbles
        .iter()
        .all(|b| !matches!(b.state, BubbleState::Failed));
    // 더 오래된 사본으로 되살렸거나 라이브 복원이 디스크를 다 옮기지 못한 VM이 있으면 `partial`(리뷰 2)
    let degraded = s
        .steps
        .iter()
        .any(|st| st.lost_secs.is_some() || st.copy_error.is_some());
    s.state = if s.cancel_requested {
        DrRunState::Cancelled
    } else if all && bubbles_ok && s.error.is_none() && !degraded {
        DrRunState::Succeeded
    } else if any {
        DrRunState::Partial
    } else {
        DrRunState::Failed
    };
    s.finished_at = Some(now);
    if spec.kind != DrRunKind::Cleanup {
        s.rto_secs = s
            .steps
            .iter()
            .filter(|st| st.phase == DrPhase::Ready)
            .map(|st| st.at)
            .max()
            .map(|t| t.saturating_sub(s.started_at));
    }
    if spec.kind == DrRunKind::Test && s.cancel_requested && !s.preempted {
        actions.push(DrAction::StartCleanup);
    }
}

/// 뒷정리: 시험 VM을 끄고 지운 뒤(동시성 안에서) 거품 네트워크를 지운다.
fn advance_cleanup(
    spec: &DrRunSpec,
    s: &mut DrRunStatus,
    obs: &DrObservation,
    actions: &mut Vec<DrAction>,
) {
    let now = obs.now;
    let max = spec.max_parallel.max(1) as usize;
    for step in &mut s.steps {
        let vm = step.new_vm.clone().unwrap_or_default();
        let seen = seen_vm(obs, step);
        let present = seen.is_some();
        match (step.phase, step.task) {
            (DrPhase::Pending | DrPhase::Deleting, None) if !present => {
                set_phase(step, DrPhase::Deleted, now)
            }
            (DrPhase::Deleting, Some(t)) => match outcome(obs, t, !present) {
                TaskOutcome::Running => {}
                TaskOutcome::Succeeded if !present => set_phase(step, DrPhase::Deleted, now),
                // 끄는 Task가 끝났다(켜진 VM은 먼저 끈다): 이제 지운다(같은 할 일을 다시 낸다).
                TaskOutcome::Succeeded if seen.is_some_and(|v| !v.running) => step.task = None,
                // 끄는 Task가 끝났는데 아직 켜져 보인다(상태 반영이 늦음): 한동안 기다린다.
                TaskOutcome::Succeeded if now < step.at + RETRY_SECS => {}
                TaskOutcome::Succeeded => {
                    set_phase(step, DrPhase::Failed, now);
                    step.error = Some(format!("VM {vm} is still there"));
                }
                TaskOutcome::Failed(e) => {
                    set_phase(step, DrPhase::Failed, now);
                    step.error = Some(e);
                }
            },
            _ => {}
        }
    }
    let mut in_flight = s.steps.iter().filter(|st| st.phase.in_flight()).count();
    for (i, step) in s.steps.iter_mut().enumerate() {
        match (step.phase, step.task) {
            (DrPhase::Pending, _) if !s.cancel_requested && in_flight < max => {
                in_flight += 1;
                set_phase(step, DrPhase::Deleting, now);
                actions.push(DrAction::DeleteVm {
                    step: i,
                    vm: step.new_vm.clone().unwrap_or_default(),
                    id: step.vm_id,
                });
            }
            (DrPhase::Pending, _) if s.cancel_requested => {
                set_phase(step, DrPhase::Skipped, now);
                step.error = Some("cancelled".into());
            }
            (DrPhase::Deleting, None) => actions.push(DrAction::DeleteVm {
                step: i,
                vm: step.new_vm.clone().unwrap_or_default(),
                id: step.vm_id,
            }),
            _ => {}
        }
    }
    if !s.steps.iter().all(|st| st.phase.is_terminal()) {
        return;
    }
    // VM이 모두 끝난 뒤 네트워크(VM이 쓰던 네트워크는 지우지 못한다)
    if !s.cancel_requested {
        for (i, b) in s.bubbles.iter_mut().enumerate() {
            if b.state != BubbleState::Ready {
                continue;
            }
            if obs.networks.contains(&b.name) {
                actions.push(DrAction::DeleteNetwork {
                    bubble: i,
                    name: b.name.clone(),
                });
            } else {
                b.state = BubbleState::Removed;
            }
        }
    }
    if actions.is_empty() {
        finish(spec, s, now, actions);
    }
}

#[cfg(test)]
mod tests;
