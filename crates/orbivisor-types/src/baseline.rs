//! 보안 기준 점검(계획 104 §4): 클러스터 설정·노드·VM을 정해진 항목([`CHECKS`])으로 견주어 점수와 항목별 결과를 낸다.
//! 저장하지 않고 `GET /security-baseline`이 그때그때 [`evaluate`]로 셈한다. 글은 웹이 `check` id로 번역한다(여기는 id와 짧은
//! 영어 `detail`만).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cvm::{CvmState, CvmTech};
use crate::host_trust::{HostTrustMode, TrustVerdict};
use crate::key_provider::KeyProvider;
use crate::lockdown::{LockdownMode, SshState};
use crate::node::{
    API_TOKEN_POLICY, CoreScheduling, DISK_ENCRYPTION, ImaMode, KernelLockdown, Node, NodeSecurity,
    SelinuxMode,
};
use crate::os_patch::old_file;
use crate::settings::SettingsSpec;
use crate::vm::{Firmware, Vm};

/// 점검의 답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SecurityBaseline {
    /// 통과 무게 ÷ 센 무게(`unknown` 뺌) × 100, 반올림. 센 항목이 없으면 100.
    pub score: u8,
    /// 클러스터 → 노드(이름 순) → VM(이름 순), 대상마다 [`CHECKS`] 순서
    pub items: Vec<BaselineItem>,
}

/// 항목 하나의 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BaselineItem {
    /// 항목 id(예: `ssh-root-login`)
    pub check: String,
    pub target: BaselineTarget,
    pub result: BaselineResult,
    pub weight: u8,
    /// 짧은 영어 설명(실패 까닭·모르는 까닭)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub detail: Option<String>,
}

/// 항목의 대상
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BaselineTarget {
    pub kind: TargetKind,
    /// 노드·VM 이름, 클러스터는 [`CLUSTER_TARGET`]
    pub name: String,
}

/// 대상 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    Cluster,
    Node,
    Vm,
}

/// 항목 결과. `warn`은 가벼운 항목의 실패다(점수에서는 실패와 같다). `unknown`은 점수에서 빠진다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BaselineResult {
    Pass,
    Fail,
    Warn,
    Unknown,
}

/// 클러스터 항목의 대상 이름
pub const CLUSTER_TARGET: &str = "cluster";

/// 점검 항목(설계 §4.2의 표)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaselineCheck {
    pub id: &'static str,
    pub target: TargetKind,
    pub weight: u8,
    /// 실패가 `fail`이 아니라 `warn`이다(항목이 따로 `warn`을 낼 수도 있다 — `ima`·`host-trust`).
    pub warn: bool,
}

const fn check(id: &'static str, target: TargetKind, weight: u8, warn: bool) -> BaselineCheck {
    BaselineCheck {
        id,
        target,
        weight,
        warn,
    }
}

/// 점검 항목 표(설계 §4.2). 답의 항목 순서도 이것을 따른다.
pub const CHECKS: [BaselineCheck; 38] = [
    check("lockdown", TargetKind::Cluster, 3, false),
    check("two-factor", TargetKind::Cluster, 2, false),
    check("default-key-provider", TargetKind::Cluster, 1, false),
    // 계획 105 §4: enforce 통과, audit 경고, off 실패
    check("host-trust", TargetKind::Cluster, 2, false),
    // 계획 106 §8: 기술마다 ready 노드의 펌웨어가 같다(같은 measurement)
    check("cvm-firmware-same", TargetKind::Cluster, 1, true),
    // 계획 122 §6: 기한 없는 API 토큰(정책 허용·남은 토큰)
    check("api-token-expiry", TargetKind::Cluster, 2, true),
    // 계획 123 §11: 평문 SNMP v2c·SHA-1 인증 PDU가 없다
    check("pdu-legacy", TargetKind::Cluster, 1, true),
    // 계획 172: 저장된 비밀을 노드만 가진 키로 잠갔다
    check("stored-secrets", TargetKind::Cluster, 2, false),
    check("node-lockdown", TargetKind::Node, 3, false),
    check("ssh-root-login", TargetKind::Node, 3, false),
    check("ssh-password-auth", TargetKind::Node, 1, true),
    check("selinux", TargetKind::Node, 2, false),
    check("qemu-seccomp", TargetKind::Node, 3, false),
    check("qemu-user", TargetKind::Node, 3, false),
    check("qemu-mcs", TargetKind::Node, 2, false),
    check("core-scheduling", TargetKind::Node, 2, false),
    check("ksm-shared", TargetKind::Node, 1, true),
    // 계획 188: 노드 스왑이 암호화되었다(회수한 VM 메모리가 디스크에 평문으로 남지 않음)
    check("swap-encryption", TargetKind::Node, 1, true),
    check("cpu-vulnerabilities", TargetKind::Node, 2, false),
    check("host-secure-boot", TargetKind::Node, 1, true),
    check("time-sync", TargetKind::Node, 1, false),
    check("host-firewall", TargetKind::Node, 1, true),
    check("updates", TargetKind::Node, 1, true),
    // 계획 105 §4: 커널 무결성 사실과 원격 증명 판정
    check("host-tpm", TargetKind::Node, 1, true),
    check("measured-boot", TargetKind::Node, 1, true),
    check("ima", TargetKind::Node, 1, false),
    check("kernel-lockdown", TargetKind::Node, 2, false),
    check("module-sig", TargetKind::Node, 2, false),
    check("node-trust", TargetKind::Node, 3, false),
    // 계획 106 §8: 기밀 VM을 켤 수 있다
    check("cvm-support", TargetKind::Node, 1, true),
    // 계획 175: 노드의 커널을 함께 쓰는 컨테이너가 없다
    check("container-node", TargetKind::Node, 1, true),
    // 계획 176: 강한 격리를 하드웨어 가상화 없이 흉내 내지 않는다
    check(EMULATED_ISOLATION, TargetKind::Node, 1, true),
    check("vm-secure-boot", TargetKind::Vm, 1, false),
    check("vm-tpm", TargetKind::Vm, 1, true),
    check("vm-encryption", TargetKind::Vm, 1, false),
    check("vm-hardened", TargetKind::Vm, 1, true),
    // 계획 106 §8: 기밀 VM이다(켤 수 있는 노드가 있는데 아니면 경고)
    check("vm-confidential", TargetKind::Vm, 1, true),
    // 계획 175: 컨테이너에만. 안에서 컨테이너를 돌리게 격리를 풀지 않았다
    check(CONTAINER_NESTING, TargetKind::Vm, 1, true),
];

const CONTAINER_NESTING: &str = "container-nesting";
const EMULATED_ISOLATION: &str = "container-isolation-emulated";

/// 점검에 넣을 것. API가 묻는 주체의 권한으로 고른다.
#[derive(Debug, Clone, Copy)]
pub struct BaselineInput<'a> {
    pub settings: &'a SettingsSpec,
    /// 모든 노드(VM의 Secure Boot 가능 여부·기능 검사에도 쓴다)
    pub nodes: &'a [Node],
    pub key_providers: &'a [KeyProvider],
    /// 등록한 스마트 PDU(계획 123)
    pub pdus: &'a [crate::pdu::Pdu],
    /// 클러스터·노드 항목을 넣는다(루트 `cluster.read`).
    pub cluster_items: bool,
    /// 점검할 VM(볼 수 있는 것만 — 템플릿은 여기서 뺀다)
    pub vms: &'a [Vm],
    /// 노드 id → 호스트 신뢰 판정(`NodeTrust.status.verdict`, 계획 105). 없는 노드는 모름.
    pub trust: &'a BTreeMap<Uuid, TrustVerdict>,
    /// 기한 없는 API 토큰 수(계획 122)
    pub tokens_without_expiry: usize,
    /// 저장된 비밀 잠그기를 켰고 평문이 남은 기록과 평문 CA 키가 없는지(계획 172)
    pub secrets_sealed: bool,
    /// 지금(unix 초). 오래된 패치 파일로 확인한 결과를 가린다.
    pub now: u64,
}

/// 항목 하나를 판단한 것: 결과와 설명. `fail`은 `warn` 항목이면 `warn`이 된다.
type Verdict = (BaselineResult, Option<String>);

fn pass() -> Verdict {
    (BaselineResult::Pass, None)
}

fn fail(detail: impl Into<String>) -> Verdict {
    (BaselineResult::Fail, Some(detail.into()))
}

/// 항목이 `warn` 항목이 아니어도 가벼운 실패
fn warn(detail: impl Into<String>) -> Verdict {
    (BaselineResult::Warn, Some(detail.into()))
}

fn unknown(detail: impl Into<String>) -> Verdict {
    (BaselineResult::Unknown, Some(detail.into()))
}

/// 참거짓 사실: 참이면 통과, 거짓이면 `detail`로 실패, 없으면 모름
fn fact(value: Option<bool>, detail: &str) -> Verdict {
    match value {
        Some(true) => pass(),
        Some(false) => fail(detail),
        None => unknown(NOT_REPORTED),
    }
}

const NOT_REPORTED: &str = "not reported by the node";

/// 점검한다(설계 §4). 순수 함수 — 클러스터 없이 시험한다.
pub fn evaluate(input: &BaselineInput) -> SecurityBaseline {
    let mut items = Vec::new();
    let mut push = |c: &BaselineCheck, name: &str, (result, detail): Verdict| {
        let result = match result {
            BaselineResult::Fail if c.warn => BaselineResult::Warn,
            r => r,
        };
        items.push(BaselineItem {
            check: c.id.to_string(),
            target: BaselineTarget {
                kind: c.target,
                name: name.to_string(),
            },
            result,
            weight: c.weight,
            detail,
        });
    };
    let of = |kind: TargetKind| CHECKS.iter().filter(move |c| c.target == kind);
    if input.cluster_items {
        for c in of(TargetKind::Cluster) {
            push(c, CLUSTER_TARGET, cluster_check(c.id, input));
        }
        let mut nodes: Vec<&Node> = input.nodes.iter().collect();
        nodes.sort_by(|a, b| a.name.cmp(&b.name));
        for node in nodes {
            for c in of(TargetKind::Node) {
                let trust = input.trust.get(&node.id).copied();
                let verdict = match c.id {
                    "container-node" => container_node(input.vms, node),
                    id => node_check(id, input.settings, trust, node, input.now),
                };
                push(c, &node.name, verdict);
            }
        }
    }
    let mut vms: Vec<&Vm> = input.vms.iter().filter(|v| !v.spec.template).collect();
    vms.sort_by(|a, b| a.name.cmp(&b.name));
    for vm in vms {
        // 컨테이너에는 펌웨어·TPM·암호화가 없다. 그 항목은 묻지 않는다.
        let container = vm.spec.container.is_some();
        for c in of(TargetKind::Vm).filter(|c| (c.id == CONTAINER_NESTING) == container) {
            push(c, &vm.name, vm_check(c.id, input.nodes, vm));
        }
    }
    SecurityBaseline {
        score: score(&items),
        items,
    }
}

/// 통과 무게 ÷ 센 무게 × 100(반올림), `unknown`은 세지 않는다. 센 것이 없으면 100.
pub fn score(items: &[BaselineItem]) -> u8 {
    let (mut passed, mut counted) = (0u64, 0u64);
    for item in items {
        if item.result == BaselineResult::Unknown {
            continue;
        }
        counted += u64::from(item.weight);
        if item.result == BaselineResult::Pass {
            passed += u64::from(item.weight);
        }
    }
    if counted == 0 {
        return 100;
    }
    // 반올림: (2p·100 + c) / 2c
    ((passed * 200 + counted) / (counted * 2)) as u8
}

fn lockdown_mode(settings: &SettingsSpec) -> LockdownMode {
    settings
        .lockdown
        .as_ref()
        .map_or(LockdownMode::Off, |l| l.mode)
}

/// 계획 122 §6: 정책이 기한 없는 토큰을 허락하거나 기한 없는 토큰이 남아 있으면 경고. 정책을 모르는 노드가 있으면 모름.
fn api_token_expiry(input: &BaselineInput) -> Verdict {
    if input
        .nodes
        .iter()
        .any(|n| !n.status.features.iter().any(|f| f == API_TOKEN_POLICY))
    {
        return unknown("some nodes do not support the API token policy");
    }
    let mut why = Vec::new();
    if input.settings.api_tokens().allow_no_expiry {
        why.push("the policy allows tokens without expiry".to_string());
    }
    if input.tokens_without_expiry > 0 {
        why.push(format!(
            "{} API token(s) never expire",
            input.tokens_without_expiry
        ));
    }
    if why.is_empty() {
        pass()
    } else {
        fail(why.join("; "))
    }
}

fn cluster_check(id: &str, input: &BaselineInput) -> Verdict {
    match id {
        "lockdown" => match lockdown_mode(input.settings) {
            LockdownMode::Off => fail("lockdown mode is off"),
            _ => pass(),
        },
        "two-factor" => match &input.settings.two_factor {
            Some(p) if !p.roles.is_empty() || !p.realms.is_empty() => pass(),
            _ => fail("no role or realm requires two-factor authentication"),
        },
        "default-key-provider" => {
            if input
                .nodes
                .iter()
                .any(|n| !n.status.features.iter().any(|f| f == DISK_ENCRYPTION))
            {
                unknown("some nodes do not support disk encryption")
            } else if input.key_providers.iter().any(|p| p.spec.default) {
                pass()
            } else {
                fail("no default key provider")
            }
        }
        "host-trust" => match input.settings.host_trust().mode {
            HostTrustMode::Enforce => pass(),
            HostTrustMode::Audit => warn("host trust is audited but not enforced"),
            HostTrustMode::Off => fail("host trust is off"),
        },
        "stored-secrets" if input.secrets_sealed => pass(),
        "stored-secrets" => fail("stored passwords and keys are not all sealed"),
        "cvm-firmware-same" => cvm_firmware_same(input.nodes),
        "api-token-expiry" => api_token_expiry(input),
        "pdu-legacy" => {
            let mut legacy: Vec<&str> = input
                .pdus
                .iter()
                .filter(|p| p.spec.legacy())
                .map(|p| p.name.as_str())
                .collect();
            legacy.sort_unstable();
            if legacy.is_empty() {
                pass()
            } else {
                fail(format!("PDUs use SNMP v2c or SHA-1: {}", legacy.join(", ")))
            }
        }
        _ => unreachable!("unknown cluster check {id}"),
    }
}

fn container_node(vms: &[Vm], node: &Node) -> Verdict {
    let on = |v: &&Vm| v.spec.shares_kernel() && v.status.node == Some(node.id);
    match vms.iter().filter(on).count() {
        0 => pass(),
        n => fail(format!("{n} containers share the kernel of the node")),
    }
}

fn node_check(
    id: &str,
    settings: &SettingsSpec,
    trust: Option<TrustVerdict>,
    node: &Node,
    now: u64,
) -> Verdict {
    let s = &node.status;
    let sec = s.security.as_ref();
    let get = |f: fn(&NodeSecurity) -> Option<bool>| sec.and_then(f);
    let selinux = sec.and_then(|x| x.selinux);
    let ssh_off = s.lockdown.as_ref().is_some_and(|l| l.ssh == SshState::Off);
    let iso = s.qemu_isolation.as_ref();
    match id {
        "node-lockdown" => match &s.lockdown {
            Some(l) if l.error.is_some() => fail(format!(
                "lockdown failed: {}",
                l.error.as_deref().unwrap_or_default()
            )),
            Some(l) if l.overridden && lockdown_mode(settings) != LockdownMode::Off => {
                fail("lockdown is released on the node")
            }
            Some(_) => pass(),
            None if lockdown_mode(settings) == LockdownMode::Off => pass(),
            None => unknown(NOT_REPORTED),
        },
        "ssh-root-login" => {
            // 잠금으로 sshd가 꺼졌거나, 예외 사용자 드롭인이 root 로그인을 끈 것을 노드가 확인했다(`sshd -T`).
            if ssh_off
                || s.lockdown
                    .as_ref()
                    .is_some_and(|l| l.ssh == SshState::Restricted)
            {
                return pass();
            }
            match get(|x| x.ssh_root_login) {
                Some(true) => fail("sshd permits root login"),
                Some(false) => pass(),
                None => unknown(NOT_REPORTED),
            }
        }
        "ssh-password-auth" => {
            if ssh_off {
                return pass();
            }
            match get(|x| x.ssh_password_auth) {
                Some(true) => fail("sshd permits password authentication"),
                Some(false) => pass(),
                None => unknown(NOT_REPORTED),
            }
        }
        "selinux" => {
            let apparmor = get(|x| x.apparmor);
            if selinux == Some(SelinuxMode::Enforcing) || apparmor == Some(true) {
                pass()
            } else if let (Some(mode), Some(false)) = (selinux, apparmor) {
                fail(format!(
                    "SELinux is {} and AppArmor is off",
                    match mode {
                        SelinuxMode::Enforcing => "enforcing",
                        SelinuxMode::Permissive => "permissive",
                        SelinuxMode::Disabled => "disabled",
                    }
                ))
            } else {
                unknown(NOT_REPORTED)
            }
        }
        "qemu-seccomp" => match iso {
            None => unknown(NOT_REPORTED),
            Some(i) => fact(Some(i.seccomp), "QEMU runs without seccomp"),
        },
        "qemu-user" => match iso {
            None => unknown(NOT_REPORTED),
            Some(i) => match (&i.user, &i.error) {
                (_, Some(e)) => fail(e.clone()),
                (None, None) => fail("QEMU runs as root"),
                (Some(_), None) => pass(),
            },
        },
        "qemu-mcs" => {
            if matches!(
                selinux,
                Some(SelinuxMode::Permissive | SelinuxMode::Disabled)
            ) {
                return pass();
            }
            match iso {
                None => unknown(NOT_REPORTED),
                Some(i) if i.mcs && i.mcs_error.is_none() => pass(),
                Some(i) if selinux == Some(SelinuxMode::Enforcing) => fail(
                    i.mcs_error
                        .clone()
                        .unwrap_or_else(|| "QEMU is not confined with SELinux MCS".into()),
                ),
                Some(_) => unknown(NOT_REPORTED),
            }
        }
        "core-scheduling" => match iso.and_then(|i| i.core_scheduling) {
            None => unknown(NOT_REPORTED),
            Some(CoreScheduling::On | CoreScheduling::NoSmt) => pass(),
            Some(CoreScheduling::Unsupported) => fail("the kernel cannot do core scheduling"),
            Some(CoreScheduling::Off) => fail("core scheduling is turned off"),
        },
        "ksm-shared" => match iso {
            None => unknown(NOT_REPORTED),
            Some(i) => fact(Some(!i.ksm), "KSM merges VM memory"),
        },
        "swap-encryption" => fact(
            get(|x| x.swap_plaintext).map(|p| !p),
            "VM memory can be written to swap that is not encrypted",
        ),
        "cpu-vulnerabilities" => match sec.and_then(|x| x.cpu_vulnerable.as_ref()) {
            None => unknown(NOT_REPORTED),
            Some(v) if v.is_empty() => pass(),
            Some(v) => fail(v.join(", ")),
        },
        "host-secure-boot" => fact(
            get(|x| x.secure_boot),
            "the host did not boot with Secure Boot",
        ),
        "time-sync" => fact(get(|x| x.time_synced), "the clock is not synchronized"),
        "host-firewall" => fact(get(|x| x.host_firewall), "no host firewall is active"),
        // 보안 패치 확인(계획 199)이 먼저다. 그것을 알리지 않는 옛 노드만 APT 확인으로 정한다
        "updates" => match (&s.os_patches, &s.updates) {
            (Some(p), _) if p.counts.total() > 0 => fail(format!(
                "{} security advisories are not installed",
                p.counts.total()
            )),
            (Some(p), _) if p.checked_at.is_none() || p.problem.is_some() || p.error.is_some() => {
                unknown("the last check for security patches did not finish")
            }
            (Some(p), _) if p.reboot_required => fail("installed patches need a reboot"),
            (Some(p), _) if p.advisories_missing => {
                unknown("the patch source has no security advisories")
            }
            (Some(p), _) if p.source_made.as_deref().is_some_and(|m| old_file(m, now)) => {
                unknown("the patch file was made more than 30 days ago")
            }
            (Some(_), _) => pass(),
            (None, Some(u)) if u.checked_at.is_some() && u.error.is_none() => {
                if u.packages.is_empty() {
                    pass()
                } else {
                    fail(format!(
                        "{}{} packages can be upgraded",
                        u.packages.len(),
                        if u.truncated { "+" } else { "" }
                    ))
                }
            }
            _ => unknown("updates are not checked on this node"),
        },
        "host-tpm" => match sec.and_then(|x| x.tpm.as_ref()) {
            None => unknown(NOT_REPORTED),
            Some(t) if !t.present => fail("the host has no TPM"),
            Some(t) => match t.version.as_deref() {
                Some("2.0") => pass(),
                Some(v) => fail(format!("TPM {v} cannot attest (TPM 2.0 is needed)")),
                None => unknown("the TPM version is not known"),
            },
        },
        "measured-boot" => fact(
            get(|x| x.measured_boot),
            "the firmware left no measured boot event log",
        ),
        "ima" => match sec.and_then(|x| x.ima) {
            None => unknown(NOT_REPORTED),
            Some(ImaMode::AppraiseEnforce) => pass(),
            Some(ImaMode::AppraiseLog) => warn("IMA appraisal only logs violations"),
            Some(ImaMode::Measure) => warn("IMA measures but does not appraise"),
            Some(ImaMode::Off) => fail("IMA is off"),
        },
        "kernel-lockdown" => match sec.and_then(|x| x.kernel_lockdown) {
            None => unknown(NOT_REPORTED),
            Some(KernelLockdown::None) => fail("kernel lockdown is off"),
            Some(KernelLockdown::Integrity | KernelLockdown::Confidentiality) => pass(),
        },
        "module-sig" => fact(
            get(|x| x.module_sig_enforce),
            "the kernel loads unsigned modules",
        ),
        "node-trust" => {
            if settings.host_trust().mode == HostTrustMode::Off {
                return unknown("host trust is off");
            }
            match trust {
                Some(TrustVerdict::Trusted) => pass(),
                Some(TrustVerdict::Untrusted) => fail("the node is not trusted"),
                Some(TrustVerdict::Unapproved) => fail("the node is not approved"),
                Some(TrustVerdict::Unavailable) => fail("the node cannot attest (no TPM)"),
                Some(TrustVerdict::Unknown) | None => unknown("no attestation verdict yet"),
            }
        }
        EMULATED_ISOLATION => {
            let isolation = s.containers.as_ref().and_then(|c| c.isolation.as_ref());
            if isolation.is_some_and(|i| i.emulated) {
                fail("containers with strong isolation run without hardware virtualization")
            } else {
                pass()
            }
        }
        "cvm-support" => match &s.confidential {
            None => unknown(NOT_REPORTED),
            Some(c) if CvmTech::ALL.iter().any(|t| c.ready(*t)) => pass(),
            Some(c) => {
                let disabled: Vec<String> = CvmTech::ALL
                    .iter()
                    .filter(|t| c.get(**t).state == CvmState::Disabled)
                    .map(|t| {
                        format!(
                            "{}: {}",
                            t.label(),
                            c.get(*t).reason.as_deref().unwrap_or("disabled")
                        )
                    })
                    .collect();
                if disabled.is_empty() {
                    unknown("the CPU supports neither SEV-SNP nor TDX")
                } else {
                    warn(disabled.join("; "))
                }
            }
        },
        _ => unreachable!("unknown node check {id}"),
    }
}

/// 기술마다 `ready` 노드의 펌웨어 해시가 하나인지(계획 106 §8). 해시를 알리지 않은 노드는 세지 않는다.
fn cvm_firmware_same(nodes: &[Node]) -> Verdict {
    let mut any_ready = false;
    let mut differs = Vec::new();
    for tech in CvmTech::ALL {
        let mut by_hash: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for n in nodes {
            let Some(c) = n.status.confidential.as_ref().map(|c| c.get(tech)) else {
                continue;
            };
            if c.state != CvmState::Ready {
                continue;
            }
            any_ready = true;
            if let Some(sha) = c.firmware_sha256.as_deref() {
                by_hash.entry(sha).or_default().push(&n.name);
            }
        }
        if by_hash.len() > 1 {
            let mut names: Vec<&str> = by_hash.into_values().flatten().collect();
            names.sort();
            differs.push(format!(
                "{} firmware differs: {}",
                tech.label(),
                names.join(", ")
            ));
        }
    }
    if !any_ready {
        unknown(NO_CVM_NODE)
    } else if differs.is_empty() {
        pass()
    } else {
        warn(differs.join("; "))
    }
}

const NO_CVM_NODE: &str = "no node can run confidential VMs";

/// 기밀 VM의 Secure Boot·TPM 항목: 막은 칸을 실패로 세지 않는다(계획 106 §8).
const CVM_COVERED: &str = "confidential VM: the launch measurement covers firmware";

fn vm_check(id: &str, nodes: &[Node], vm: &Vm) -> Verdict {
    let spec = &vm.spec;
    // VM이 놓인(정한) 노드, 없으면 모든 노드 가운데 하나가 `can`을 하는지
    let placed_can = |can: &dyn Fn(&Node) -> bool| match vm.status.node.or(spec.node) {
        Some(id) => nodes.iter().any(|n| n.id == id && can(n)),
        None => nodes.iter().any(can),
    };
    let confidential = spec.confidential.is_some();
    match id {
        "vm-secure-boot" | "vm-tpm" if confidential => {
            (BaselineResult::Pass, Some(CVM_COVERED.into()))
        }
        "vm-secure-boot" => {
            if spec.firmware == Firmware::Uefi && spec.secure_boot {
                return pass();
            }
            // VM이 놓인(정한) 노드, 없으면 모든 노드가 Secure Boot 펌웨어를 못 하면 고칠 길이 없다.
            let capable =
                placed_can(&|n: &Node| n.status.firmware_caps.is_some_and(|c| c.secure_boot));
            if !capable {
                unknown("no Secure Boot firmware on the node")
            } else if spec.firmware != Firmware::Uefi {
                fail("the VM does not boot with UEFI")
            } else {
                fail("Secure Boot is off")
            }
        }
        "vm-tpm" => fact(Some(spec.tpm), "the VM has no vTPM"),
        "vm-encryption" => fact(Some(spec.encryption.is_some()), "the VM is not encrypted"),
        CONTAINER_NESTING => fact(
            Some(spec.container.is_none_or(|c| !c.nesting)),
            "the container may run containers inside",
        ),
        "vm-hardened" => fact(Some(spec.hardened), "the VM is not hardened"),
        "vm-confidential" => {
            let ready = |n: &Node| {
                n.status
                    .confidential
                    .as_ref()
                    .is_some_and(|c| CvmTech::ALL.iter().any(|t| c.ready(*t)))
            };
            if confidential {
                pass()
            } else if placed_can(&ready) {
                fail("could run as a confidential VM")
            } else {
                unknown(NO_CVM_NODE)
            }
        }
        _ => unreachable!("unknown VM check {id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cvm::{CvmState, CvmSupport, CvmTech, NodeConfidential};
    use crate::host_trust::HostTrustSettings;
    use crate::key_provider::{KeyProviderKind, KeyProviderSpec};
    use crate::lockdown::{CockpitState, ConsoleState, LockdownSettings, NodeLockdown};
    use crate::node::{
        FirmwareCaps, NodeSpec, NodeStatus, NodeUpdates, PackageUpdate, QemuIsolation, TpmInfo,
    };
    use crate::os_patch::{OsPatchProblem, OsPatchReport, SeverityCounts};
    use crate::resource::Resource;
    use crate::two_factor::TwoFactorPolicy;
    use crate::vm::VmSpec;
    use BaselineResult::*;

    /// 2027-01-01T00:00:00Z
    const NOW: u64 = 1_798_761_600;

    fn node(name: &str, status: NodeStatus) -> Node {
        let spec: NodeSpec = serde_json::from_value(serde_json::json!({
            "address": "127.0.0.1:7443"
        }))
        .unwrap();
        let mut n = Resource::new(name, spec);
        n.status = status;
        n
    }

    fn vm(name: &str, f: impl FnOnce(&mut VmSpec)) -> Vm {
        let mut spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "q35"
        }))
        .unwrap();
        f(&mut spec);
        Resource::new(name, spec)
    }

    fn lockdown(ssh: SshState) -> NodeLockdown {
        NodeLockdown {
            mode: LockdownMode::Normal,
            ssh,
            cockpit: CockpitState::Absent,
            console: ConsoleState::On,
            missing_users: vec![],
            overridden: false,
            error: None,
        }
    }

    fn settings(mode: LockdownMode) -> SettingsSpec {
        let mut s: SettingsSpec = serde_json::from_value(serde_json::json!({})).unwrap();
        if mode != LockdownMode::Off {
            s.lockdown = Some(LockdownSettings {
                mode,
                exception_users: vec![],
            });
        }
        s
    }

    /// 강화된 노드: 모든 항목 통과
    fn good_status() -> NodeStatus {
        NodeStatus {
            features: vec![DISK_ENCRYPTION.into()],
            qemu_isolation: Some(QemuIsolation {
                seccomp: true,
                user: Some("qemu".into()),
                mcs: true,
                core_scheduling: Some(CoreScheduling::On),
                ..Default::default()
            }),
            lockdown: Some(lockdown(SshState::Off)),
            security: Some(NodeSecurity {
                selinux: Some(SelinuxMode::Enforcing),
                apparmor: Some(false),
                secure_boot: Some(true),
                ssh_root_login: Some(true),
                ssh_password_auth: Some(true),
                cpu_vulnerable: Some(vec![]),
                time_synced: Some(true),
                host_firewall: Some(true),
                tpm: Some(TpmInfo {
                    present: true,
                    version: Some("2.0".into()),
                }),
                measured_boot: Some(true),
                ima: Some(ImaMode::AppraiseEnforce),
                kernel_lockdown: Some(KernelLockdown::Integrity),
                module_sig_enforce: Some(true),
                attest_ready: Some(true),
                swap_plaintext: Some(false),
            }),
            updates: Some(NodeUpdates {
                checked_at: Some(1),
                ..Default::default()
            }),
            firmware_caps: Some(FirmwareCaps {
                tpm: true,
                secure_boot: true,
            }),
            confidential: Some(cvm(support(CvmState::Ready, "aa"), unsupported())),
            ..Default::default()
        }
    }

    fn support(state: CvmState, sha: &str) -> CvmSupport {
        CvmSupport {
            state,
            reason: (state == CvmState::Disabled).then(|| "no firmware".into()),
            slots: None,
            firmware: Some("/fw.fd".into()),
            firmware_sha256: Some(sha.into()),
            qgs: false,
        }
    }

    fn unsupported() -> CvmSupport {
        CvmSupport {
            state: CvmState::Unsupported,
            reason: None,
            slots: None,
            firmware: None,
            firmware_sha256: None,
            qgs: false,
        }
    }

    fn cvm(sev_snp: CvmSupport, tdx: CvmSupport) -> NodeConfidential {
        NodeConfidential { sev_snp, tdx }
    }

    /// 호스트 신뢰 모드를 켠 설정
    fn with_trust(mut s: SettingsSpec, mode: HostTrustMode) -> SettingsSpec {
        s.host_trust = Some(HostTrustSettings {
            mode,
            ..Default::default()
        });
        s
    }

    /// 노드 하나의 항목 결과(항목 id → 결과). 판정은 `trusted`다.
    fn node_results(settings: &SettingsSpec, status: NodeStatus) -> Vec<(String, BaselineResult)> {
        node_results_with(settings, status, Some(TrustVerdict::Trusted))
    }

    fn node_results_with(
        settings: &SettingsSpec,
        status: NodeStatus,
        verdict: Option<TrustVerdict>,
    ) -> Vec<(String, BaselineResult)> {
        let nodes = [node("n1", status)];
        let trust: BTreeMap<Uuid, TrustVerdict> =
            verdict.map(|v| (nodes[0].id, v)).into_iter().collect();
        evaluate(&BaselineInput {
            settings,
            nodes: &nodes,
            key_providers: &[],
            pdus: &[],
            cluster_items: true,
            vms: &[],
            trust: &trust,
            tokens_without_expiry: 0,
            secrets_sealed: true,
            now: NOW,
        })
        .items
        .into_iter()
        .filter(|i| i.target.kind == TargetKind::Node)
        .map(|i| (i.check, i.result))
        .collect()
    }

    fn result_of(results: &[(String, BaselineResult)], id: &str) -> BaselineResult {
        results.iter().find(|(c, _)| c == id).unwrap().1
    }

    #[test]
    fn the_table_has_unique_ids_and_the_designed_weights() {
        let mut ids: Vec<&str> = CHECKS.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), CHECKS.len());
        let warns: Vec<&str> = CHECKS.iter().filter(|c| c.warn).map(|c| c.id).collect();
        assert_eq!(
            warns,
            [
                "cvm-firmware-same",
                "api-token-expiry",
                "pdu-legacy",
                "ssh-password-auth",
                "ksm-shared",
                "swap-encryption",
                "host-secure-boot",
                "host-firewall",
                "updates",
                "host-tpm",
                "measured-boot",
                "cvm-support",
                "container-node",
                "container-isolation-emulated",
                "vm-tpm",
                "vm-hardened",
                "vm-confidential",
                "container-nesting"
            ]
        );
        let total: u32 = CHECKS.iter().map(|c| u32::from(c.weight)).sum();
        assert_eq!(total, 60);
    }

    /// 컨테이너(계획 175): VM의 항목(펌웨어·TPM·암호화)은 묻지 않고, 도는 노드와 격리를 푼 컨테이너를 알린다.
    #[test]
    fn containers_are_shown_on_their_node() {
        use crate::container::ContainerSpec;
        let nodes = [node("n1", good_status()), node("n2", good_status())];
        let ct = |name: &str, nesting: bool| {
            let mut ct = vm(name, |s| {
                s.container = Some(ContainerSpec {
                    nesting,
                    ..Default::default()
                })
            });
            ct.status.node = Some(nodes[0].id);
            ct
        };
        let mut plain = vm("vm", |_| {});
        plain.status.node = Some(nodes[1].id);
        let items = evaluate(&BaselineInput {
            settings: &settings(LockdownMode::Off),
            nodes: &nodes,
            key_providers: &[],
            pdus: &[],
            cluster_items: true,
            vms: &[ct("a", false), ct("b", true), plain],
            trust: &BTreeMap::new(),
            tokens_without_expiry: 0,
            secrets_sealed: true,
            now: NOW,
        })
        .items;
        let of = |name: &str| {
            let of: Vec<_> = items.iter().filter(|i| i.target.name == name).collect();
            of
        };
        let node_item = |name: &str| {
            let item = of(name).into_iter().find(|i| i.check == "container-node");
            let item = item.unwrap();
            (item.result, item.detail.clone())
        };
        let shared = "2 containers share the kernel of the node".to_string();
        assert_eq!(node_item("n1"), (Warn, Some(shared)));
        assert_eq!(node_item("n2"), (Pass, None));
        for (name, result) in [("a", Pass), ("b", Warn)] {
            let of: Vec<_> = of(name).iter().map(|i| (&*i.check, i.result)).collect();
            assert_eq!(of, [("container-nesting", result)]);
        }
        assert!(of("vm").iter().all(|i| i.check != "container-nesting"));
    }

    /// 하드웨어 가상화 없이 강한 격리를 켜게 한 시험용 노드(계획 176)
    #[test]
    fn emulated_isolation_is_a_warning() {
        use crate::container::{NodeContainers, NodeIsolation};
        let of = |emulated| {
            let mut status = good_status();
            status.containers = Some(NodeContainers {
                isolation: Some(NodeIsolation {
                    ready: true,
                    emulated,
                    ..Default::default()
                }),
                ready: true,
                reason: None,
                lxcfs: true,
                no_selinux: false,
            });
            result_of(
                &node_results(&settings(LockdownMode::Off), status),
                EMULATED_ISOLATION,
            )
        };
        assert_eq!((of(false), of(true)), (Pass, Warn));
    }

    #[test]
    fn a_hardened_node_passes_every_node_check() {
        let s = with_trust(settings(LockdownMode::Normal), HostTrustMode::Enforce);
        let results = node_results(&s, good_status());
        assert_eq!(results.len(), 24);
        for (id, r) in &results {
            assert_eq!(*r, Pass, "{id}");
        }
    }

    /// 항목마다 실패(무게 표대로 fail·warn)
    #[test]
    fn each_node_check_fails_or_warns() {
        let s = with_trust(settings(LockdownMode::Normal), HostTrustMode::Audit);
        type Tweak = fn(&mut NodeStatus);
        let cases: [(&str, Tweak, BaselineResult); 21] = [
            (
                "node-lockdown",
                |s| s.lockdown.as_mut().unwrap().overridden = true,
                Fail,
            ),
            (
                "ssh-root-login",
                |s| s.lockdown.as_mut().unwrap().ssh = SshState::On,
                Fail,
            ),
            (
                "ssh-password-auth",
                |s| s.lockdown.as_mut().unwrap().ssh = SshState::Restricted,
                Warn,
            ),
            (
                "selinux",
                |s| s.security.as_mut().unwrap().selinux = Some(SelinuxMode::Permissive),
                Fail,
            ),
            (
                "qemu-seccomp",
                |s| s.qemu_isolation.as_mut().unwrap().seccomp = false,
                Fail,
            ),
            (
                "qemu-user",
                |s| s.qemu_isolation.as_mut().unwrap().error = Some("no user".into()),
                Fail,
            ),
            (
                "qemu-mcs",
                |s| s.qemu_isolation.as_mut().unwrap().mcs = false,
                Fail,
            ),
            (
                "core-scheduling",
                |s| {
                    s.qemu_isolation.as_mut().unwrap().core_scheduling =
                        Some(CoreScheduling::Unsupported)
                },
                Fail,
            ),
            (
                "ksm-shared",
                |s| s.qemu_isolation.as_mut().unwrap().ksm = true,
                Warn,
            ),
            (
                "swap-encryption",
                |s| s.security.as_mut().unwrap().swap_plaintext = Some(true),
                Warn,
            ),
            (
                "cpu-vulnerabilities",
                |s| s.security.as_mut().unwrap().cpu_vulnerable = Some(vec!["mds".into()]),
                Fail,
            ),
            (
                "host-secure-boot",
                |s| s.security.as_mut().unwrap().secure_boot = Some(false),
                Warn,
            ),
            (
                "time-sync",
                |s| s.security.as_mut().unwrap().time_synced = Some(false),
                Fail,
            ),
            (
                "host-firewall",
                |s| s.security.as_mut().unwrap().host_firewall = Some(false),
                Warn,
            ),
            (
                "updates",
                |s| {
                    s.updates.as_mut().unwrap().packages = vec![PackageUpdate {
                        name: "kernel".into(),
                        current: None,
                        candidate: "2".into(),
                    }]
                },
                Warn,
            ),
            (
                "host-tpm",
                |s| s.security.as_mut().unwrap().tpm.as_mut().unwrap().present = false,
                Warn,
            ),
            (
                "measured-boot",
                |s| s.security.as_mut().unwrap().measured_boot = Some(false),
                Warn,
            ),
            (
                "ima",
                |s| s.security.as_mut().unwrap().ima = Some(ImaMode::Off),
                Fail,
            ),
            (
                "kernel-lockdown",
                |s| s.security.as_mut().unwrap().kernel_lockdown = Some(KernelLockdown::None),
                Fail,
            ),
            (
                "module-sig",
                |s| s.security.as_mut().unwrap().module_sig_enforce = Some(false),
                Fail,
            ),
            (
                "cvm-support",
                |s| s.confidential.as_mut().unwrap().sev_snp.state = CvmState::Disabled,
                Warn,
            ),
        ];
        for (id, tweak, want) in cases {
            let mut status = good_status();
            tweak(&mut status);
            let results = node_results(&s, status);
            assert_eq!(result_of(&results, id), want, "{id}");
            // 다른 항목은 그대로 통과한다(잠금이 SSH를 켜면 비밀번호 항목도 sshd를 보는 것처럼 엮인 것 빼고).
            let others: Vec<_> = results
                .iter()
                .filter(|(c, r)| c != id && *r != Pass)
                .filter(|(c, _)| !(id == "ssh-root-login" && c == "ssh-password-auth"))
                .collect();
            assert!(others.is_empty(), "{id}: {others:?}");
        }
    }

    /// 모름: 사실을 알리지 않는 노드(macOS·위트니스·옛 노드) — 잠금 모드가 켜졌으면 잠금 항목까지
    #[test]
    fn a_node_without_facts_is_unknown() {
        let s = with_trust(settings(LockdownMode::Normal), HostTrustMode::Audit);
        let results = node_results_with(&s, NodeStatus::default(), None);
        for (id, r) in &results {
            // 컨테이너가 어디서 도는지는 노드가 아니라 클러스터의 기록이 안다. 알리지 않는 노드는 강한 격리를 켜지 못한다.
            let want = if ["container-node", EMULATED_ISOLATION].contains(&id.as_str()) {
                Pass
            } else {
                Unknown
            };
            assert_eq!(*r, want, "{id}");
        }
        // 잠금이 꺼져 있으면 노드는 설정을 따르는 것이다.
        let results = node_results(&settings(LockdownMode::Off), NodeStatus::default());
        assert_eq!(result_of(&results, "node-lockdown"), Pass);
    }

    /// 엮인 규칙: SSH는 잠금이 끄면 통과, 드롭인이 root만 끔; qemu-mcs는 SELinux가 enforcing이 아니면 통과; 업데이트는
    /// 확인 전·실패면 모름; selinux는 AppArmor로도 통과
    #[test]
    fn linked_rules() {
        let s = settings(LockdownMode::Normal);
        let mut status = good_status();
        status.lockdown = Some(lockdown(SshState::On));
        status.security.as_mut().unwrap().ssh_root_login = Some(false);
        status.security.as_mut().unwrap().ssh_password_auth = None;
        let r = node_results(&s, status);
        assert_eq!(result_of(&r, "ssh-root-login"), Pass);
        assert_eq!(result_of(&r, "ssh-password-auth"), Unknown);

        let mut status = good_status();
        status.lockdown = Some(lockdown(SshState::Restricted));
        status.security.as_mut().unwrap().ssh_password_auth = Some(false);
        let r = node_results(&s, status);
        assert_eq!(result_of(&r, "ssh-root-login"), Pass);
        assert_eq!(result_of(&r, "ssh-password-auth"), Pass);

        let mut status = good_status();
        let sec = status.security.as_mut().unwrap();
        sec.selinux = Some(SelinuxMode::Disabled);
        sec.apparmor = Some(true);
        status.qemu_isolation.as_mut().unwrap().mcs = false;
        let r = node_results(&s, status);
        assert_eq!(result_of(&r, "selinux"), Pass);
        assert_eq!(result_of(&r, "qemu-mcs"), Pass);

        let mut status = good_status();
        status.updates.as_mut().unwrap().checked_at = None;
        assert_eq!(result_of(&node_results(&s, status), "updates"), Unknown);
        let mut status = good_status();
        status.updates = None;
        assert_eq!(result_of(&node_results(&s, status), "updates"), Unknown);

        // 보안 패치 확인(계획 199)이 있으면 그것으로 정한다 — RPM 노드에는 APT 확인이 없고, 폐쇄망은 패치 파일로 확인한다
        let patched = |report: OsPatchReport| {
            let mut status = good_status();
            status.updates = None;
            status.os_patches = Some(OsPatchReport {
                checked_at: Some(1),
                ..report
            });
            result_of(&node_results(&s, status), "updates")
        };
        let counts = SeverityCounts {
            high: 2,
            ..Default::default()
        };
        assert_eq!(patched(OsPatchReport::default()), Pass);
        assert_eq!(
            patched(OsPatchReport {
                counts,
                ..Default::default()
            }),
            Warn
        );
        assert_eq!(
            patched(OsPatchReport {
                reboot_required: true,
                ..Default::default()
            }),
            Warn
        );
        for unknown in [
            OsPatchReport {
                problem: Some(OsPatchProblem::Unreachable),
                ..Default::default()
            },
            OsPatchReport {
                advisories_missing: true,
                ..Default::default()
            },
            // 만든 지 30일이 지난 패치 파일은 그 뒤의 공지를 모른다
            OsPatchReport {
                source_made: Some("2026-12-01T00:00:00Z".into()),
                ..Default::default()
            },
        ] {
            assert_eq!(patched(unknown), Unknown);
        }
        assert_eq!(
            patched(OsPatchReport {
                source_made: Some("2026-12-03T00:00:00Z".into()),
                ..Default::default()
            }),
            Pass
        );
        let mut status = good_status();
        status.os_patches = Some(OsPatchReport::default());
        assert_eq!(result_of(&node_results(&s, status), "updates"), Unknown);

        // 잠금 오류는 설정이 꺼져도 실패, 비상 해제는 설정이 켜졌을 때만 실패
        let mut status = good_status();
        status.lockdown.as_mut().unwrap().overridden = true;
        let r = node_results(&settings(LockdownMode::Off), status);
        assert_eq!(result_of(&r, "node-lockdown"), Pass);
        let mut status = good_status();
        status.lockdown.as_mut().unwrap().error = Some("no systemd".into());
        let r = node_results(&settings(LockdownMode::Off), status);
        assert_eq!(result_of(&r, "node-lockdown"), Fail);
    }

    /// 계획 105: IMA는 측정만이면 경고, TPM 1.2는 실패·판이 모르면 모름, 신뢰 판정은 모드가 꺼지면 모름
    #[test]
    fn host_trust_items() {
        let s = with_trust(settings(LockdownMode::Normal), HostTrustMode::Audit);
        for (mode, want) in [
            (ImaMode::Measure, Warn),
            (ImaMode::AppraiseLog, Warn),
            (ImaMode::AppraiseEnforce, Pass),
        ] {
            let mut status = good_status();
            status.security.as_mut().unwrap().ima = Some(mode);
            assert_eq!(
                result_of(&node_results(&s, status), "ima"),
                want,
                "{mode:?}"
            );
        }
        let mut status = good_status();
        status.security.as_mut().unwrap().kernel_lockdown = Some(KernelLockdown::Confidentiality);
        assert_eq!(
            result_of(&node_results(&s, status), "kernel-lockdown"),
            Pass
        );
        for (version, want) in [(Some("1.2"), Warn), (None, Unknown)] {
            let mut status = good_status();
            status.security.as_mut().unwrap().tpm = Some(TpmInfo {
                present: true,
                version: version.map(Into::into),
            });
            assert_eq!(result_of(&node_results(&s, status), "host-tpm"), want);
        }
        for (verdict, want) in [
            (Some(TrustVerdict::Trusted), Pass),
            (Some(TrustVerdict::Untrusted), Fail),
            (Some(TrustVerdict::Unapproved), Fail),
            (Some(TrustVerdict::Unavailable), Fail),
            (Some(TrustVerdict::Unknown), Unknown),
            (None, Unknown),
        ] {
            let r = node_results_with(&s, good_status(), verdict);
            assert_eq!(result_of(&r, "node-trust"), want, "{verdict:?}");
        }
        // 모드가 꺼지면 판정이 있어도 모름
        let r = node_results_with(
            &settings(LockdownMode::Normal),
            good_status(),
            Some(TrustVerdict::Untrusted),
        );
        assert_eq!(result_of(&r, "node-trust"), Unknown);
    }

    fn cluster_results(
        settings: &SettingsSpec,
        nodes: &[Node],
        providers: &[KeyProvider],
    ) -> Vec<(String, BaselineResult)> {
        evaluate(&BaselineInput {
            settings,
            nodes,
            key_providers: providers,
            pdus: &[],
            cluster_items: true,
            vms: &[],
            trust: &BTreeMap::new(),
            tokens_without_expiry: 0,
            secrets_sealed: true,
            now: NOW,
        })
        .items
        .into_iter()
        .filter(|i| i.target.kind == TargetKind::Cluster)
        .map(|i| {
            assert_eq!(i.target.name, CLUSTER_TARGET);
            (i.check, i.result)
        })
        .collect()
    }

    #[test]
    fn cluster_checks() {
        let nodes = [node("n1", good_status())];
        let provider = |default: bool| {
            Resource::new(
                "main",
                KeyProviderSpec {
                    kind: KeyProviderKind::Builtin {},
                    default,
                    kek_id: "k".into(),
                },
            )
        };
        let mut s = settings(LockdownMode::Off);
        let r = cluster_results(&s, &nodes, &[provider(false)]);
        assert_eq!(
            r,
            [
                ("lockdown".to_string(), Fail),
                ("two-factor".to_string(), Fail),
                ("default-key-provider".to_string(), Fail),
                ("host-trust".to_string(), Fail),
                ("cvm-firmware-same".to_string(), Pass),
                ("api-token-expiry".to_string(), Unknown),
                ("pdu-legacy".to_string(), Pass),
                ("stored-secrets".to_string(), Pass),
            ]
        );
        // 계획 105: 호스트 신뢰 audit는 경고, enforce는 통과
        let r = cluster_results(&with_trust(s.clone(), HostTrustMode::Audit), &nodes, &[]);
        assert_eq!(result_of(&r, "host-trust"), Warn);
        let r = cluster_results(&with_trust(s.clone(), HostTrustMode::Enforce), &nodes, &[]);
        assert_eq!(result_of(&r, "host-trust"), Pass);
        s.lockdown = Some(LockdownSettings {
            mode: LockdownMode::Strict,
            exception_users: vec![],
        });
        // 정책이 있어도 역할·영역이 비면 아무에게도 요구하지 않는다.
        s.two_factor = Some(TwoFactorPolicy::default());
        let r = cluster_results(&s, &nodes, &[provider(true)]);
        assert_eq!(result_of(&r, "lockdown"), Pass);
        assert_eq!(result_of(&r, "two-factor"), Fail);
        assert_eq!(result_of(&r, "default-key-provider"), Pass);
        s.two_factor = Some(TwoFactorPolicy {
            realms: vec!["local".into()],
            ..Default::default()
        });
        assert_eq!(
            result_of(&cluster_results(&s, &nodes, &[]), "two-factor"),
            Pass
        );
        // 계획 122: 기한 없는 토큰이 남았거나 정책이 허락하면 경고, 아니면 통과
        let current = [node(
            "n1",
            NodeStatus {
                features: vec![DISK_ENCRYPTION.into(), API_TOKEN_POLICY.into()],
                ..good_status()
            },
        )];
        let token_check = |s: &SettingsSpec, without: usize| {
            evaluate(&BaselineInput {
                settings: s,
                nodes: &current,
                key_providers: &[],
                pdus: &[],
                cluster_items: true,
                vms: &[],
                trust: &BTreeMap::new(),
                tokens_without_expiry: without,
                secrets_sealed: true,
                now: NOW,
            })
            .items
            .into_iter()
            .find(|i| i.check == "api-token-expiry")
            .unwrap()
        };
        assert_eq!(token_check(&s, 0).result, Pass);
        let found = token_check(&s, 2);
        assert_eq!(found.result, Warn);
        assert_eq!(found.detail.as_deref(), Some("2 API token(s) never expire"));
        let mut allow = s.clone();
        allow.api_tokens = Some(crate::settings::ApiTokenPolicy {
            allow_no_expiry: true,
            ..Default::default()
        });
        assert_eq!(token_check(&allow, 0).result, Warn);
        // 디스크 암호화를 모르는 노드가 있으면 모름
        let old = [node("n1", good_status()), node("n2", NodeStatus::default())];
        assert_eq!(
            result_of(&cluster_results(&s, &old, &[]), "default-key-provider"),
            Unknown
        );
    }

    /// 계획 123 §11: v2c·SHA-1 PDU가 있으면 경고(이름을 detail에).
    #[test]
    fn legacy_pdus_warn() {
        let nodes = [node("n1", good_status())];
        let pdu = |name: &str, extra: serde_json::Value| {
            let mut v = serde_json::json!({ "address": "10.0.0.9", "protocol": "snmp",
                "read": { "user": "u", "password": "p", "priv_password": "q" } });
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            Resource::new(
                name,
                serde_json::from_value::<crate::pdu::PduSpec>(v).unwrap(),
            )
        };
        let s = settings(LockdownMode::Off);
        let check = |pdus: &[crate::pdu::Pdu]| {
            evaluate(&BaselineInput {
                settings: &s,
                nodes: &nodes,
                key_providers: &[],
                pdus,
                cluster_items: true,
                vms: &[],
                trust: &BTreeMap::new(),
                tokens_without_expiry: 0,
                secrets_sealed: true,
                now: NOW,
            })
            .items
            .into_iter()
            .find(|i| i.check == "pdu-legacy")
            .unwrap()
        };
        assert_eq!(check(&[pdu("a", serde_json::json!({}))]).result, Pass);
        let got = check(&[
            pdu(
                "b",
                serde_json::json!({ "auth": "sha1", "allow_legacy": true }),
            ),
            pdu(
                "a",
                serde_json::json!({ "snmp_version": "v2c", "allow_legacy": true }),
            ),
        ]);
        assert_eq!(got.result, Warn);
        assert_eq!(
            got.detail.as_deref(),
            Some("PDUs use SNMP v2c or SHA-1: a, b")
        );
    }

    #[test]
    fn vm_checks_and_templates() {
        let nodes = [node("n1", good_status())];
        let vms = [
            vm("plain", |_| {}),
            vm("tmpl", |s| s.template = true),
            vm("hard", |s| {
                s.firmware = Firmware::Uefi;
                s.secure_boot = true;
                s.tpm = true;
                s.encryption = Some(Default::default());
                s.hardened = true;
            }),
        ];
        let got = evaluate(&BaselineInput {
            settings: &settings(LockdownMode::Off),
            nodes: &nodes,
            key_providers: &[],
            pdus: &[],
            cluster_items: false,
            vms: &vms,
            trust: &BTreeMap::new(),
            tokens_without_expiry: 0,
            secrets_sealed: true,
            now: NOW,
        });
        let rows: Vec<(&str, &str, BaselineResult)> = got
            .items
            .iter()
            .map(|i| (i.target.name.as_str(), i.check.as_str(), i.result))
            .collect();
        assert_eq!(
            rows,
            [
                ("hard", "vm-secure-boot", Pass),
                ("hard", "vm-tpm", Pass),
                ("hard", "vm-encryption", Pass),
                ("hard", "vm-hardened", Pass),
                ("hard", "vm-confidential", Warn),
                ("plain", "vm-secure-boot", Fail),
                ("plain", "vm-tpm", Warn),
                ("plain", "vm-encryption", Fail),
                ("plain", "vm-hardened", Warn),
                ("plain", "vm-confidential", Warn),
            ]
        );
        assert_eq!(got.score, 40);

        // Secure Boot 펌웨어가 없는 노드: 놓인 노드가 못 하면, 놓이지 않았으면 모든 노드가 못 하면 모름
        let mut no_sb = good_status();
        no_sb.firmware_caps = None;
        let nodes = [node("n1", good_status()), node("n2", no_sb)];
        let on = |n: &Node| {
            let mut v = vm("v", |_| {});
            v.status.node = Some(n.id);
            v
        };
        let sb = |vms: &[Vm], nodes: &[Node]| {
            evaluate(&BaselineInput {
                settings: &settings(LockdownMode::Off),
                nodes,
                key_providers: &[],
                pdus: &[],
                cluster_items: false,
                vms,
                trust: &BTreeMap::new(),
                tokens_without_expiry: 0,
                secrets_sealed: true,
                now: NOW,
            })
            .items[0]
                .result
        };
        assert_eq!(sb(&[on(&nodes[0])], &nodes), Fail);
        assert_eq!(sb(&[on(&nodes[1])], &nodes), Unknown);
        assert_eq!(sb(&[vm("v", |_| {})], &nodes), Fail);
        assert_eq!(sb(&[vm("v", |_| {})], &nodes[1..]), Unknown);
    }

    /// 계획 106 §8: 노드 `cvm-support`(ready 통과·disabled만 경고·unsupported·값 없음 모름)
    #[test]
    fn cvm_support_item() {
        let s = settings(LockdownMode::Normal);
        let with = |c: Option<NodeConfidential>| {
            let mut status = good_status();
            status.confidential = c;
            let nodes = [node("n1", status)];
            let got = evaluate(&BaselineInput {
                settings: &s,
                nodes: &nodes,
                key_providers: &[],
                pdus: &[],
                cluster_items: true,
                vms: &[],
                trust: &BTreeMap::new(),
                tokens_without_expiry: 0,
                secrets_sealed: true,
                now: NOW,
            });
            let item = got
                .items
                .into_iter()
                .find(|i| i.check == "cvm-support")
                .unwrap();
            (item.result, item.detail)
        };
        let ready = || support(CvmState::Ready, "aa");
        let disabled = || support(CvmState::Disabled, "aa");
        assert_eq!(with(Some(cvm(ready(), unsupported()))), (Pass, None));
        assert_eq!(with(Some(cvm(disabled(), ready()))), (Pass, None));
        assert_eq!(
            with(Some(cvm(disabled(), unsupported()))),
            (Warn, Some("SEV-SNP: no firmware".into()))
        );
        assert_eq!(
            with(Some(cvm(disabled(), disabled()))),
            (Warn, Some("SEV-SNP: no firmware; TDX: no firmware".into()))
        );
        assert_eq!(with(Some(cvm(unsupported(), unsupported()))).0, Unknown);
        assert_eq!(with(None), (Unknown, Some(NOT_REPORTED.into())));
    }

    /// 계획 106 §8: 클러스터 `cvm-firmware-same` — 기술마다 ready 노드의 펌웨어 해시가 하나면 통과, 여럿이면 경고, ready 노드가
    /// 없으면 모름
    #[test]
    fn cvm_firmware_same_item() {
        let s = settings(LockdownMode::Normal);
        let judge = |nodes: &[Node]| {
            let got = evaluate(&BaselineInput {
                settings: &s,
                nodes,
                key_providers: &[],
                pdus: &[],
                cluster_items: true,
                vms: &[],
                trust: &BTreeMap::new(),
                tokens_without_expiry: 0,
                secrets_sealed: true,
                now: NOW,
            });
            let item = got
                .items
                .into_iter()
                .find(|i| i.check == "cvm-firmware-same")
                .unwrap();
            (item.result, item.detail)
        };
        let with = |name: &str, c: Option<NodeConfidential>| {
            let mut status = good_status();
            status.confidential = c;
            node(name, status)
        };
        let snp = |sha: &str| Some(cvm(support(CvmState::Ready, sha), unsupported()));
        let tdx = |sha: &str| Some(cvm(unsupported(), support(CvmState::Ready, sha)));
        // 하나
        assert_eq!(
            judge(&[with("a", snp("aa")), with("b", snp("aa"))]),
            (Pass, None)
        );
        // 기술이 다르면 따로 센다.
        assert_eq!(
            judge(&[with("a", snp("aa")), with("b", tdx("bb"))]),
            (Pass, None)
        );
        // disabled 노드의 다른 펌웨어는 세지 않는다.
        let off = Some(cvm(support(CvmState::Disabled, "cc"), unsupported()));
        assert_eq!(judge(&[with("a", snp("aa")), with("b", off)]), (Pass, None));
        // 둘
        assert_eq!(
            judge(&[
                with("c", snp("bb")),
                with("a", snp("aa")),
                with("b", snp("aa")),
            ]),
            (Warn, Some("SEV-SNP firmware differs: a, b, c".into()))
        );
        assert_eq!(
            judge(&[with("a", tdx("aa")), with("b", tdx("bb"))]),
            (Warn, Some("TDX firmware differs: a, b".into()))
        );
        // ready 노드 없음
        assert_eq!(
            judge(&[
                with("a", None),
                with("b", Some(cvm(unsupported(), unsupported())))
            ])
            .0,
            Unknown
        );
    }

    /// 계획 106 §8: VM `vm-confidential`(기밀 VM 통과, 놓인 노드·아무 노드가 ready면 경고, 아니면 모름)과 기밀 VM의
    /// `vm-secure-boot`·`vm-tpm` 통과+설명
    #[test]
    fn confidential_vm_items() {
        let mut plain_node = good_status();
        plain_node.confidential = None;
        let nodes = [node("n1", good_status()), node("n2", plain_node)];
        let judge = |vm: &Vm, nodes: &[Node]| -> Vec<(String, BaselineResult, Option<String>)> {
            evaluate(&BaselineInput {
                settings: &settings(LockdownMode::Off),
                nodes,
                key_providers: &[],
                pdus: &[],
                cluster_items: false,
                vms: std::slice::from_ref(vm),
                trust: &BTreeMap::new(),
                tokens_without_expiry: 0,
                secrets_sealed: true,
                now: NOW,
            })
            .items
            .into_iter()
            .map(|i| (i.check, i.result, i.detail))
            .collect()
        };
        let row = |rows: &[(String, BaselineResult, Option<String>)], id: &str| {
            rows.iter()
                .find(|(c, _, _)| c == id)
                .map(|(_, r, d)| (*r, d.clone()))
                .unwrap()
        };
        let covered = Some("confidential VM: the launch measurement covers firmware".to_string());
        let cvm_vm = vm("c", |s| s.confidential = Some(CvmTech::SevSnp));
        let rows = judge(&cvm_vm, &nodes);
        assert_eq!(row(&rows, "vm-confidential"), (Pass, None));
        assert_eq!(row(&rows, "vm-secure-boot"), (Pass, covered.clone()));
        assert_eq!(row(&rows, "vm-tpm"), (Pass, covered));
        // 보통 VM: 놓인 노드가 ready면 경고, 아니면 모름
        let on = |n: &Node| {
            let mut v = vm("v", |_| {});
            v.status.node = Some(n.id);
            v
        };
        let warned = (Warn, Some("could run as a confidential VM".to_string()));
        assert_eq!(
            row(&judge(&on(&nodes[0]), &nodes), "vm-confidential"),
            warned
        );
        assert_eq!(
            row(&judge(&on(&nodes[1]), &nodes), "vm-confidential").0,
            Unknown
        );
        // 놓이지 않았으면 아무 노드
        let free = vm("v", |_| {});
        assert_eq!(row(&judge(&free, &nodes), "vm-confidential"), warned);
        assert_eq!(
            row(&judge(&free, &nodes[1..]), "vm-confidential").0,
            Unknown
        );
        // 보통 VM의 Secure Boot·TPM은 그대로
        let rows = judge(&free, &nodes);
        assert_eq!(row(&rows, "vm-secure-boot").0, Fail);
        assert_eq!(row(&rows, "vm-tpm").0, Warn);
    }

    #[test]
    fn the_score_rounds_and_skips_unknown_items() {
        let item = |result, weight| BaselineItem {
            check: "x".into(),
            target: BaselineTarget {
                kind: TargetKind::Node,
                name: "n".into(),
            },
            result,
            weight,
            detail: None,
        };
        assert_eq!(score(&[]), 100);
        assert_eq!(score(&[item(Unknown, 3)]), 100);
        assert_eq!(score(&[item(Pass, 2), item(Fail, 1)]), 67);
        assert_eq!(score(&[item(Pass, 1), item(Warn, 2)]), 33);
        assert_eq!(score(&[item(Pass, 1), item(Fail, 1), item(Unknown, 5)]), 50);
        assert_eq!(score(&[item(Pass, 1), item(Fail, 7)]), 13); // 12.5 → 13
        assert_eq!(score(&[item(Fail, 3)]), 0);
    }

    #[test]
    fn an_item_serializes_with_snake_case_names() {
        let item = BaselineItem {
            check: "ssh-root-login".into(),
            target: BaselineTarget {
                kind: TargetKind::Node,
                name: "n1".into(),
            },
            result: Warn,
            weight: 1,
            detail: None,
        };
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "check": "ssh-root-login",
                "target": { "kind": "node", "name": "n1" },
                "result": "warn",
                "weight": 1
            })
        );
        assert_eq!(serde_json::from_value::<BaselineItem>(json).unwrap(), item);
    }
}
