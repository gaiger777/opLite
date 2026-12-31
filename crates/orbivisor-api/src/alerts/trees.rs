//! 조건 트리(계획 82 §3)의 잎 읽기. 경보 엔진(노드 tick·리더 tick)과 지금 평가(`POST /alert-rules/-preview`)가 같이 쓴다.
//!
//! - **노드 자리**: [`NodeWorld`](이 노드의 최근 표본·자기 레코드·이 노드의 VM·풀·인증서·끝난 Task)로 대상(이 노드, 이 노드의
//!   VM, 이 노드가 보는 풀)마다 [`tree::evaluate`]한다. 이벤트 잎(`task_failed`·`ha_recovery`)은 Raft의 끝난 Task로 "지난
//!   N초 안에 일어났음"을 본다(재시작해도 같은 답).
//! - **리더 자리**: 잎마다 지금 리더 경보가 쓰는 판정(노드 오프라인·합류·백업·저장소·인증서·드리프트·DR·링크·SDN)을 대상별
//!   참·거짓·모름으로 모은 뒤 대상마다 평가한다. 어느 잎에 없는 대상은 그 잎을 모름으로 본다(거짓으로 새지 않음).
//!
//! 잎 타이머([`LeafTimers`])는 메모리에만 둔다(경보 키마다, 규칙의 조건이 바뀌면 비움).

use std::collections::{BTreeMap, HashMap};

use orbivisor_cluster::Cluster;
use orbivisor_types::alert::hw;
use orbivisor_types::alert::sdn::{SdnFinding, SdnInputs};
use orbivisor_types::alert::tree::{self, LeafSeen, LeafTimers, TermOn, TermRef, Truth, Verdict};
use orbivisor_types::alert::{AlertCondition, AlertRuleSpec, AlertSubject, SubjectKind};
use orbivisor_types::metrics::{NodeSample, VmSample};
use orbivisor_types::network::{Network, NetworkSpec};
use orbivisor_types::node::Node;
use orbivisor_types::physical::{self, FaultSeverity};
use orbivisor_types::storage::{StoragePool, is_shared};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use uuid::Uuid;

use super::power::PowerSeen;

/// 경보 키마다 잎 타이머와 그 타이머를 잰 조건(조건이 바뀌면 경로가 다른 잎을 가리킬 수 있어 비운다)
pub(crate) type Timers = HashMap<String, (AlertCondition, LeafTimers)>;

/// `key` 경보의 타이머. 조건이 바뀌었으면 비운다.
fn timers_for<'t>(timers: &'t mut Timers, key: String, c: &AlertCondition) -> &'t mut LeafTimers {
    let entry = timers
        .entry(key)
        .or_insert_with(|| (c.clone(), LeafTimers::default()));
    if entry.0 != *c {
        *entry = (c.clone(), LeafTimers::default());
    }
    &mut entry.1
}

/// 조건에 이런 잎이 있는지(맨 위가 잎이면 그것)
pub(crate) fn has_leaf(c: &AlertCondition, f: impl Fn(&AlertCondition) -> bool) -> bool {
    tree::leaves(c).iter().any(|(_, t)| f(t.condition))
}

/// 지금 평가용: 모든 항의 `for_secs`를 뗀 조건(지속 시간은 따지지 않는다)과 뗀 것이 있었는지
pub(crate) fn without_durations(c: &AlertCondition) -> (AlertCondition, bool) {
    fn strip(c: &mut AlertCondition, found: &mut bool) {
        if let AlertCondition::All { of }
        | AlertCondition::Any { of }
        | AlertCondition::Not { of } = c
        {
            for t in of {
                *found |= t.for_secs > 0;
                t.for_secs = 0;
                strip(&mut t.condition, found);
            }
        }
    }
    let mut c = c.clone();
    let mut found = false;
    strip(&mut c, &mut found);
    (c, found)
}

/// Task 종류 이름(`vm-start` …)
pub(crate) fn op_name(op: &TaskOp) -> String {
    serde_json::to_value(op)
        .ok()
        .and_then(|v| v.get("kind").and_then(|k| k.as_str()).map(str::to_string))
        .unwrap_or_default()
}

// ---- 노드 자리 ----

/// 노드 자리 트리의 입력(한 tick에 한 번 모음)
#[derive(Default)]
pub(crate) struct NodeWorld {
    /// 이 노드(위트니스가 아님)
    pub me: Option<Node>,
    pub nodes: Vec<Node>,
    /// 이 노드의 최근 표본(없으면 노드 지표 잎은 모름)
    pub sample: Option<NodeSample>,
    /// 이 노드의 VM과 그 최근 표본
    pub vms: Vec<Vm>,
    pub vm_samples: HashMap<Uuid, VmSample>,
    pub pools: Vec<StoragePool>,
    /// 가장 먼저 끝나는 인증서까지 남은 날(모르면 None)
    pub cert_days: Option<f64>,
    /// 지난 한 시간 안에 이 노드에서 끝난 Task(이벤트 잎)
    pub tasks: Vec<Task>,
    /// 링크 잎의 영향 판정에 쓰는 네트워크
    pub networks: Vec<Network>,
}

/// 끝난 Task를 볼 만큼(ms) — 이벤트 잎 `within_secs`의 상한
const TASK_WINDOW_MS: i64 = tree::MAX_WITHIN_SECS as i64 * 1000;

impl NodeWorld {
    /// 이 노드에서 지난 한 시간 안에 끝난 Task(Raft). 읽지 못하면 None
    pub(crate) fn recent_tasks(cluster: &Cluster, me: Uuid, now: i64) -> Option<Vec<Task>> {
        let (_, tasks) = cluster.list::<TaskSpec>().ok()?;
        Some(
            tasks
                .into_iter()
                .filter(|t| t.spec.node == me && t.status.state.is_finished())
                .filter(|t| {
                    t.status
                        .finished_at
                        .is_some_and(|at| now - at as i64 <= TASK_WINDOW_MS)
                })
                .collect(),
        )
    }

    /// 이벤트 잎: 대상(`vm`이면 그 VM, 아니면 이 노드)에서 그 일이 마지막으로 끝난 때
    fn last_event(&self, c: &AlertCondition, vm: Option<Uuid>) -> Option<i64> {
        self.tasks
            .iter()
            .filter(|t| vm.is_none_or(|id| t.spec.target == id))
            .filter(|t| match c {
                AlertCondition::TaskFailed { ops } => {
                    t.status.state == TaskState::Failed
                        && (ops.is_empty() || ops.iter().any(|o| *o == op_name(&t.spec.op)))
                }
                AlertCondition::HaRecovery => matches!(t.spec.op, TaskOp::VmHaRecover { .. }),
                _ => false,
            })
            .filter_map(|t| t.status.finished_at.map(|at| at as i64))
            .max()
    }

    /// 노드 잎 하나(대상이 이 노드이거나 VM의 호스트 잎)
    fn node_leaf(&self, me: &Node, c: &AlertCondition) -> LeafSeen {
        match c {
            AlertCondition::NodeMetric { .. } => {
                LeafSeen::observed(self.sample.as_ref().and_then(|s| c.observe_node(s)))
            }
            AlertCondition::CertificateExpiring { days } => match self.cert_days {
                Some(left) => LeafSeen::State {
                    truth: Truth::from_bool(left < f64::from(*days)),
                    value: Some(left.max(0.0).floor()),
                    detail: None,
                },
                None => LeafSeen::unknown(),
            },
            AlertCondition::TaskFailed { .. } | AlertCondition::HaRecovery => LeafSeen::Event {
                last: self.last_event(c, None),
            },
            AlertCondition::NodeLinkDown { .. } | AlertCondition::BondDegraded => {
                link_leaf(me, c, &self.networks)
            }
            c if c.is_hw() => hw_leaf(me, c),
            _ => LeafSeen::unknown(),
        }
    }

    /// VM 잎 하나
    fn vm_leaf(&self, vm: &Vm, c: &AlertCondition) -> LeafSeen {
        match c {
            AlertCondition::VmMetric { .. } if vm.status.phase == VmPhase::Running => {
                LeafSeen::observed(self.vm_samples.get(&vm.id).and_then(|s| c.observe_vm(s)))
            }
            AlertCondition::VmFailed => LeafSeen::State {
                truth: Truth::from_bool(vm.status.phase == VmPhase::Failed),
                value: None,
                detail: None,
            },
            AlertCondition::TaskFailed { .. } | AlertCondition::HaRecovery => LeafSeen::Event {
                last: self.last_event(c, Some(vm.id)),
            },
            _ => LeafSeen::unknown(),
        }
    }

    /// 노드 자리 규칙 하나를 이 노드가 보는 대상마다 평가한다. 유지 보수 중인 노드는 보지 않는다(활성 경보는 알림 없이
    /// 빠진다 — 노드 지표 규칙과 같음). 타이머는 `timers`에서 경보 키(`rule`·대상)로 찾는다.
    pub(crate) fn verdicts(
        &self,
        rule: Uuid,
        spec: &AlertRuleSpec,
        timers: &mut Timers,
        now: i64,
    ) -> Vec<(AlertSubject, Verdict)> {
        let Some(me) = self.me.as_ref().filter(|m| !m.spec.maintenance) else {
            return Vec::new();
        };
        if !spec.applies_to_node(&me.name) {
            return Vec::new();
        }
        let c = &spec.condition;
        let mut out = Vec::new();
        let mut eval = |subject: AlertSubject, leaf: &mut dyn FnMut(TermRef<'_>) -> LeafSeen| {
            let t = timers_for(timers, subject.key(rule), c);
            let v = tree::evaluate(c, t, now, &mut |_, term| leaf(term));
            out.push((subject, v));
        };
        match c.subject_kind() {
            SubjectKind::Node => {
                let subject = node_subject(me);
                eval(subject, &mut |t| self.node_leaf(me, t.condition));
            }
            SubjectKind::Vm => {
                for vm in self.vms.iter().filter(|v| spec.applies_to_vm(&v.name)) {
                    let subject = AlertSubject {
                        kind: SubjectKind::Vm,
                        id: vm.id,
                        name: vm.name.clone(),
                        node: Some(me.name.clone()),
                        port: None,
                        component: None,
                    };
                    eval(subject, &mut |t| match t.on {
                        TermOn::Host => self.node_leaf(me, t.condition),
                        TermOn::Subject => self.vm_leaf(vm, t.condition),
                    });
                }
            }
            SubjectKind::Pool => {
                for (name, ps) in &me.status.pools {
                    let Some(pool) = self
                        .pools
                        .iter()
                        .find(|p| p.name == *name && p.id == ps.pool_id)
                    else {
                        continue;
                    };
                    // 공유 풀은 준비된 온라인 노드 가운데 id가 가장 작은 노드가 본다(단일 조건과 같음).
                    if is_shared(pool) {
                        let evaluator = self
                            .nodes
                            .iter()
                            .filter(|n| !n.spec.witness && n.status.online)
                            .filter(|n| {
                                n.status
                                    .pools
                                    .get(name)
                                    .is_some_and(|s| s.ready && s.pool_id == pool.id)
                            })
                            .map(|n| n.id)
                            .min();
                        if evaluator != Some(me.id) {
                            continue;
                        }
                    }
                    let subject = AlertSubject {
                        kind: SubjectKind::Pool,
                        id: pool.id,
                        name: pool.name.clone(),
                        node: Some(me.name.clone()),
                        port: None,
                        component: None,
                    };
                    eval(subject, &mut |t| match t.condition {
                        AlertCondition::PoolUsage { .. } if ps.ready => LeafSeen::observed(
                            t.condition.observe_pool(ps.total_bytes, ps.available_bytes),
                        ),
                        _ => LeafSeen::unknown(),
                    });
                }
            }
            _ => {}
        }
        out
    }
}

pub(super) fn node_subject(n: &Node) -> AlertSubject {
    AlertSubject {
        kind: SubjectKind::Node,
        id: n.id,
        name: n.name.clone(),
        node: Some(n.name.clone()),
        port: None,
        component: None,
    }
}

/// 링크 잎: 맞는 포트·본딩이 하나라도 끊겼거나(저하) 참, 그 이름들을 설명으로(`eno1 down, eno2 down`). `speed_drop`이면
/// 기억한 속도보다 낮게 붙은 포트도(`eno3 runs at 1 Gb/s (was 10 Gb/s)`, 계획 82). 오프라인·유지 보수 노드의 상태는
/// 낡았으므로 모름이다.
fn link_leaf(node: &Node, c: &AlertCondition, networks: &[Network]) -> LeafSeen {
    if !node.status.online || node.spec.maintenance {
        return LeafSeen::unknown();
    }
    let (faults, drops): (Vec<_>, Vec<_>) = match c {
        AlertCondition::NodeLinkDown {
            ports,
            role,
            speed_drop,
        } => {
            let faults = physical::link_faults(node, *role, ports.as_deref(), networks);
            let drops = if *speed_drop {
                physical::speed_drops(node, *role, ports.as_deref())
            } else {
                Vec::new()
            };
            (faults, drops)
        }
        AlertCondition::BondDegraded => (
            physical::bond_faults(node)
                .into_iter()
                .filter(|f| f.severity == FaultSeverity::Degraded)
                .collect(),
            Vec::new(),
        ),
        _ => return LeafSeen::unknown(),
    };
    let parts: Vec<String> = faults
        .iter()
        .map(|f| format!("{} {}", f.port, f.severity.as_str()))
        .chain(drops.iter().map(|d| d.describe()))
        .collect();
    LeafSeen::State {
        truth: Truth::from_bool(!parts.is_empty()),
        value: None,
        detail: (!parts.is_empty()).then(|| parts.join(", ")),
    }
}

/// 하드웨어 잎(계획 82 §7.4): 노드 레코드의 요약으로 — 맞는 부품이 하나라도 있으면 참(그 부품들을 설명으로), 요약을 믿을
/// 수 없으면(오프라인·유지 보수·요약 없음) 모름. `hw_event`는 이벤트 잎(마지막 이벤트 때)이다.
pub(crate) fn hw_leaf(node: &Node, c: &AlertCondition) -> LeafSeen {
    if let AlertCondition::HwEvent { level } = c {
        // 요약을 믿을 수 없으면 모름이다(리뷰 2 — "이벤트 없음" 거짓으로 펴지 않는다)
        return match hw::last_event(*level, node) {
            Some(last) => LeafSeen::Event {
                last: last.map(|(at, _)| at),
            },
            None => LeafSeen::unknown(),
        };
    }
    match hw::findings(c, node) {
        Some(found) => LeafSeen::State {
            truth: Truth::from_bool(!found.is_empty()),
            value: None,
            detail: hw::join(&found),
        },
        None => LeafSeen::unknown(),
    }
}

// ---- 리더 자리 ----

/// 리더 잎 하나의 대상별 판정: 대상 id → (대상, 참·거짓·모름, 설명)
type LeafFindings = HashMap<Uuid, (AlertSubject, Option<bool>, Option<String>)>;

/// 리더 자리 트리의 Raft 입력(SDN 잎이 있을 때만 SDN 쪽을 읽음)
pub(crate) struct LeaderWorld<'a> {
    pub cluster: &'a Cluster,
    pub nodes: &'a [Node],
    /// SDN 잎의 입력(없으면 SDN 잎은 모름)
    pub sdn: Option<SdnInputs<'a>>,
    /// 오프라인 노드의 전원 읽기(리더 경보 엔진의 것 — 없으면 `node_power_off` 잎은 오프라인 노드에서 모름)
    pub power: Option<&'a HashMap<Uuid, PowerSeen>>,
    /// 대기 노드인데 BMC가 켜졌다고 처음 답한 때(전원 관리자의 게시판 — 리더가 아니면 비었다, 계획 93-6)
    pub powered_on: std::collections::BTreeMap<Uuid, u64>,
}

fn from_bools(list: Vec<(AlertSubject, bool, Option<String>)>) -> LeafFindings {
    list.into_iter()
        .map(|(s, holds, d)| (s.id, (s, Some(holds), d)))
        .collect()
}

/// 리더 잎 하나를 대상마다 본다. 목록을 읽지 못하면 None(규칙을 이번 tick에 그대로 둔다).
fn leader_leaf(
    w: &LeaderWorld<'_>,
    spec: &AlertRuleSpec,
    t: &TermRef<'_>,
    now: i64,
) -> Option<LeafFindings> {
    let c = t.condition;
    use super::engine::{
        advisory_findings, audit_chain_findings, audit_retention_findings, audit_write_findings,
        bgp_findings, bucket_full_findings, bucket_key_findings, ceph_fs_findings, dhcp_findings,
        drift_findings, evpn_findings, fc_port_findings, ft_findings, joined_findings,
        key_provider_findings, lock_host_findings, lockdown_findings, mirror_findings,
        os_patch_findings, path_down_findings, proof_findings, ransomware_findings, realm_findings,
        recovery_check_findings, remote_token_findings, renew_findings, replica_findings,
        reuse_findings, rpo_findings, s3_findings, secrets_locked_findings, share_failed_findings,
        share_full_findings, source_returned, store_findings, suspicion_findings, token_findings,
        usb_findings, verify_findings, vm_trust_findings, waiting_findings, wake_failed_findings,
        wire_findings,
    };
    let applies = |n: &&Node| spec.applies_to_node(&n.name);
    Some(match c {
        AlertCondition::NodeOffline => w
            .nodes
            .iter()
            .filter(applies)
            .filter(|n| !n.spec.maintenance)
            .map(|n| (n.id, (node_subject(n), Some(!n.status.online), None)))
            .collect(),
        AlertCondition::NodeJoined => from_bools(joined_findings(spec, w.nodes, now)),
        AlertCondition::BackupVerifyFailed => from_bools(verify_findings(w.cluster)?),
        AlertCondition::BackupSuspicious => from_bools(suspicion_findings(w.cluster)?),
        AlertCondition::RecoveryCheckFailed => from_bools(recovery_check_findings(w.cluster)?),
        AlertCondition::RecoveryProofFailed | AlertCondition::RecoveryProofOverdue => {
            from_bools(proof_findings(w.cluster, c, crate::auth::unix_now())?)
        }
        AlertCondition::RansomwareSuspected => {
            let mut f = ransomware_findings(w.cluster)?;
            f.retain(|(vm, _, _)| spec.applies_to_vm(&vm.name));
            from_bools(f)
        }
        AlertCondition::RemediationWaiting => from_bools(waiting_findings(w.cluster)?),
        AlertCondition::VmTrustViolated => from_bools(vm_trust_findings(w.cluster)?),
        AlertCondition::BackupStoreUnavailable => from_bools(store_findings(w.cluster, w.nodes)?),
        AlertCondition::CertificateRenewFailed { failures } => {
            from_bools(renew_findings(w.cluster, *failures)?)
        }
        AlertCondition::ApplySetDrift => from_bools(drift_findings(w.cluster)?),
        AlertCondition::PoolLockHostConflict => from_bools(lock_host_findings(w.cluster, w.nodes)?),
        AlertCondition::PoolPathDown => from_bools(path_down_findings(w.cluster, w.nodes)?),
        AlertCondition::NodeWakeFailed => from_bools(wake_failed_findings(
            w.cluster,
            spec,
            w.nodes,
            &w.powered_on,
            now,
        )?),
        AlertCondition::KeyProviderUnreachable => from_bools(key_provider_findings(spec, w.nodes)),
        AlertCondition::NodeSecretsLocked => {
            from_bools(secrets_locked_findings(w.cluster, spec, w.nodes)?)
        }
        AlertCondition::WireEncryptionFailed => {
            from_bools(wire_findings(w.cluster, spec, w.nodes)?)
        }
        AlertCondition::PortMirrorFailed => from_bools(mirror_findings(w.cluster, spec, w.nodes)?),
        AlertCondition::RouterBgpDown => from_bools(bgp_findings(w.cluster, spec, w.nodes)?),
        AlertCondition::OsSecurityUpdates => from_bools(os_patch_findings(spec, w.nodes)),
        AlertCondition::EvpnDown => from_bools(evpn_findings(w.cluster, spec, w.nodes)?),
        AlertCondition::DhcpFailing => from_bools(dhcp_findings(spec, w.nodes)),
        AlertCondition::AuditChainBroken => from_bools(audit_chain_findings(spec, w.nodes)),
        AlertCondition::AuditWriteFailed => from_bools(audit_write_findings(spec, w.nodes)),
        AlertCondition::AuditRetentionShort => from_bools(audit_retention_findings(spec, w.nodes)),
        AlertCondition::UsbDisconnected => from_bools(usb_findings(w.cluster, spec)?),
        AlertCondition::NodeFcPortDown => from_bools(fc_port_findings(spec, w.nodes)),
        AlertCondition::CephFsDown | AlertCondition::CephFsNoStandby => {
            from_bools(ceph_fs_findings(w.cluster, c, w.nodes)?)
        }
        AlertCondition::S3Down | AlertCondition::S3GatewayDown => {
            from_bools(s3_findings(w.cluster, spec, c, w.nodes)?)
        }
        AlertCondition::BucketNearlyFull => from_bools(bucket_full_findings(w.cluster)?),
        AlertCondition::BucketKeyExpiring => from_bools(bucket_key_findings(w.cluster, now)?),
        AlertCondition::ShareNearlyFull => from_bools(share_full_findings(w.cluster)?),
        AlertCondition::ShareFailed => from_bools(share_failed_findings(w.cluster, spec)?),
        AlertCondition::FtUnprotected
        | AlertCondition::FtFailover
        | AlertCondition::FtSeedFailed => from_bools(ft_findings(w.cluster, spec, c, now)?),
        AlertCondition::SecurityAdvisory => {
            from_bools(advisory_findings(w.cluster, spec, w.nodes)?)
        }
        AlertCondition::NodeLockdownOverridden => {
            from_bools(lockdown_findings(w.cluster, spec, w.nodes)?)
        }
        AlertCondition::TokenExpiring { days } => {
            from_bools(token_findings(w.cluster, *days, crate::auth::unix_now())?)
        }
        AlertCondition::RemoteTokenExpiring { days } => from_bools(remote_token_findings(
            w.cluster,
            *days,
            crate::auth::unix_now(),
        )?),
        AlertCondition::RealmCredentialExpiring { days } => {
            from_bools(realm_findings(w.cluster, *days, crate::auth::unix_now())?)
        }
        AlertCondition::TokenReuseDetected => from_bools(reuse_findings(w.cluster)?),
        AlertCondition::DrRpoExceeded { .. } => from_bools(rpo_findings(w.cluster, c)?),
        AlertCondition::DrSourceReturned { .. } => from_bools(source_returned(w.cluster, c)?),
        AlertCondition::DrReplicaFailed { .. } => from_bools(replica_findings(w.cluster, c)?),
        AlertCondition::NodeLinkDown { .. } | AlertCondition::BondDegraded => {
            let networks = if matches!(c, AlertCondition::NodeLinkDown { .. }) {
                w.cluster.list::<NetworkSpec>().ok()?.1
            } else {
                Vec::new()
            };
            w.nodes
                .iter()
                .filter(applies)
                .map(|n| {
                    let (holds, detail) = match link_leaf(n, c, &networks) {
                        LeafSeen::State { truth, detail, .. } => (as_bool(truth), detail),
                        LeafSeen::Event { .. } => (None, None),
                    };
                    (n.id, (node_subject(n), holds, detail))
                })
                .collect()
        }
        // 하드웨어 잎(계획 82): 노드 레코드로. 이벤트 잎(`hw_event`)은 여기서 `within`을 잰다(리더 트리의 잎 판정은 상태다).
        AlertCondition::HwEvent { level } => w
            .nodes
            .iter()
            .filter(applies)
            .map(|n| {
                let found = hw::last_event(*level, n).map(|last| match last {
                    Some((at, text)) if now - at <= t.within_ms() => (
                        true,
                        Some(format!("{text} ({} ago)", tree::elapsed(now - at))),
                    ),
                    _ => (false, None),
                });
                let (holds, detail) = match found {
                    Some((h, d)) => (Some(h), d),
                    None => (None, None),
                };
                (n.id, (node_subject(n), holds, detail))
            })
            .collect(),
        c if c.is_hw() => w
            .nodes
            .iter()
            .filter(applies)
            .map(|n| {
                let (holds, detail) = match hw::findings(c, n) {
                    Some(found) => (Some(!found.is_empty()), hw::join(&found)),
                    None => (None, None),
                };
                (n.id, (node_subject(n), holds, detail))
            })
            .collect(),
        // 전원 꺼짐(계획 82): 온라인 노드는 거짓, 오프라인 노드는 리더가 BMC로 읽은 전원
        AlertCondition::NodePowerOff => w
            .nodes
            .iter()
            .filter(applies)
            .filter(|n| !n.spec.maintenance && !n.spec.witness)
            .map(|n| {
                let (holds, detail) = if n.status.online {
                    (Some(false), None)
                } else {
                    match w.power.and_then(|p| p.get(&n.id)) {
                        Some(seen) => (seen.holds(), Some(seen.text())),
                        None => (None, None),
                    }
                };
                (n.id, (node_subject(n), holds, detail))
            })
            .collect(),
        c if c.is_sdn() && !c.is_event() => {
            let Some(inputs) = &w.sdn else {
                return Some(HashMap::new());
            };
            let leaf_spec = AlertRuleSpec {
                condition: c.clone(),
                ..spec.clone()
            };
            orbivisor_types::alert::sdn::evaluate(&leaf_spec, inputs)
                .into_iter()
                .map(
                    |SdnFinding {
                         subject,
                         holds,
                         detail,
                     }| (subject.id, (subject, holds, detail)),
                )
                .collect()
        }
        // 노드 자리 잎·이벤트 잎은 리더 트리에 오지 않는다(검증).
        _ => HashMap::new(),
    })
}

fn as_bool(t: Truth) -> Option<bool> {
    match t {
        Truth::True => Some(true),
        Truth::False => Some(false),
        Truth::Unknown => None,
    }
}

/// 리더 자리 규칙 하나를 대상마다 평가한다. 대상은 잎들이 본 대상을 합친 것(VM 규칙의 호스트 잎만 있는 트리는 VM마다 그
/// 호스트의 판정). 잎 목록을 읽지 못하면 None이다.
pub(crate) fn leader_verdicts(
    w: &LeaderWorld<'_>,
    rule: Uuid,
    spec: &AlertRuleSpec,
    timers: &mut Timers,
    now: i64,
) -> Option<Vec<(AlertSubject, Verdict)>> {
    let c = &spec.condition;
    let mut by_path: HashMap<String, LeafFindings> = HashMap::new();
    let mut universe: BTreeMap<Uuid, AlertSubject> = BTreeMap::new();
    for (path, t) in tree::leaves(c) {
        let found = leader_leaf(w, spec, &t, now)?;
        if t.on == TermOn::Subject {
            for (id, (s, _, _)) in &found {
                universe.entry(*id).or_insert_with(|| s.clone());
            }
        }
        by_path.insert(path, found);
    }
    // VM 규칙(호스트 잎만): 호스트가 있는 VM마다
    let mut hosts: HashMap<Uuid, Uuid> = HashMap::new();
    if c.subject_kind() == SubjectKind::Vm {
        let (_, vms) = w.cluster.list::<VmSpec>().ok()?;
        for vm in vms.iter().filter(|v| spec.applies_to_vm(&v.name)) {
            let Some(host) = vm.status.node.or(vm.spec.node) else {
                continue;
            };
            let node = w.nodes.iter().find(|n| n.id == host);
            hosts.insert(vm.id, host);
            universe.insert(
                vm.id,
                AlertSubject {
                    kind: SubjectKind::Vm,
                    id: vm.id,
                    name: vm.name.clone(),
                    node: node.map(|n| n.name.clone()),
                    port: None,
                    component: None,
                },
            );
        }
    }
    let mut out = Vec::new();
    for (id, subject) in universe {
        let timers = timers_for(timers, subject.key(rule), c);
        let v = tree::evaluate(c, timers, now, &mut |path, t| {
            let key = match t.on {
                TermOn::Host => hosts.get(&id).copied(),
                TermOn::Subject => Some(id),
            };
            match key.and_then(|k| by_path.get(path).and_then(|f| f.get(&k))) {
                Some((_, holds, detail)) => LeafSeen::State {
                    truth: holds.map_or(Truth::Unknown, Truth::from_bool),
                    value: None,
                    detail: detail.clone(),
                },
                None => LeafSeen::unknown(),
            }
        });
        out.push((subject, v));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use orbivisor_types::alert::tree::Term;
    use orbivisor_types::metrics::NodeSample;
    use orbivisor_types::node::{NodeSpec, NodeStatus};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::task::{TaskSpec, TaskStatus};
    use serde_json::json;

    use super::*;

    const NOW: i64 = 1_700_000_000_000;

    fn spec(c: serde_json::Value) -> AlertRuleSpec {
        serde_json::from_value(json!({"condition": c, "severity": "warning", "targets": []}))
            .unwrap()
    }

    fn node(maintenance: bool) -> Node {
        let mut n: Node = Resource::new(
            "svc01",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "127.0.0.1:1".into(),
                maintenance,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        n.status = NodeStatus {
            online: true,
            ..NodeStatus::default()
        };
        n
    }

    /// 리뷰 2: 하드웨어 요약이 없는 노드(옛 노드·아직 읽지 않음)의 `hw_event` 잎은 거짓이 아니라 모름이다.
    #[test]
    fn hw_event_without_a_summary_is_unknown() {
        let c = AlertCondition::HwEvent {
            level: orbivisor_types::alert::HwLevel::Warning,
        };
        assert!(matches!(
            hw_leaf(&node(false), &c),
            LeafSeen::State {
                truth: Truth::Unknown,
                ..
            }
        ));
        let mut known = node(false);
        known.status.hardware = Some(Default::default());
        assert!(matches!(
            hw_leaf(&known, &c),
            LeafSeen::Event { last: None }
        ));
    }

    fn sample(cpu: f32) -> NodeSample {
        NodeSample::from_values(NOW, &[Some(cpu)])
    }

    fn failed_task(me: Uuid, op: TaskOp, ago_ms: i64) -> Task {
        let mut t: Task = Resource::new(
            "t",
            TaskSpec {
                op,
                target: Uuid::from_u128(9),
                node: me,
            },
        );
        t.status = TaskStatus {
            state: TaskState::Failed,
            finished_at: Some((NOW - ago_ms) as u64),
            ..TaskStatus::default()
        };
        t
    }

    #[test]
    fn previews_drop_every_duration() {
        let c: AlertCondition = serde_json::from_value(json!({"kind": "all", "of": [
            {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90, "for_secs": 300},
            {"kind": "any", "for_secs": 60, "of": [
                {"kind": "node_offline"}, {"kind": "node_joined"}]}]}))
        .unwrap();
        let (stripped, found) = without_durations(&c);
        assert!(found);
        let terms: Vec<&Term> = stripped.terms().iter().collect();
        assert!(terms.iter().all(|t| t.for_secs == 0));
        let (_, found) = without_durations(&stripped);
        assert!(!found);
        assert!(has_leaf(&c, |c| matches!(c, AlertCondition::NodeJoined)));
        assert!(!has_leaf(&c, |c| matches!(c, AlertCondition::VmFailed)));
    }

    /// 규칙의 조건이 바뀌면 그 경보의 잎 타이머를 비운다(경로가 다른 잎을 가리킬 수 있다).
    #[test]
    fn timers_reset_when_the_condition_changes() {
        let a = spec(json!({"kind": "all", "of": [
            {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90, "for_secs": 60},
            {"kind": "node_metric", "metric": "mem_percent", "op": "lt", "value": 101}]}));
        let mut w = NodeWorld {
            me: Some(node(false)),
            sample: Some(sample(95.0)),
            ..NodeWorld::default()
        };
        let mut timers = Timers::new();
        let rule = Uuid::from_u128(1);
        let v = w.verdicts(rule, &a, &mut timers, NOW);
        assert_eq!(v[0].1.truth, Truth::False);
        // 메모리 값이 없어 모름이지만 CPU 잎 타이머는 이어진다.
        w.sample = Some(sample(96.0));
        let v = w.verdicts(rule, &a, &mut timers, NOW + 61_000);
        assert_eq!(v[0].1.truth, Truth::Unknown);
        assert_eq!(v[0].1.result.of[0].truth, Truth::True);
        let b = spec(json!({"kind": "all", "of": [
            {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 80, "for_secs": 60},
            {"kind": "node_metric", "metric": "mem_percent", "op": "lt", "value": 101}]}));
        let v = w.verdicts(rule, &b, &mut timers, NOW + 62_000);
        assert_eq!(v[0].1.result.of[0].truth, Truth::False);
    }

    /// 유지 보수 중인 노드는 보지 않고, 이벤트 잎은 지난 `within` 안에 끝난 Task로 본다.
    #[test]
    fn node_trees_skip_maintenance_and_read_recent_tasks() {
        let s = spec(json!({"kind": "any", "of": [
            {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90},
            {"kind": "task_failed", "ops": ["vm-start"], "within_secs": 600}]}));
        let w = NodeWorld {
            me: Some(node(true)),
            ..NodeWorld::default()
        };
        assert!(
            w.verdicts(Uuid::nil(), &s, &mut Timers::new(), NOW)
                .is_empty()
        );
        let me = node(false);
        let mut w = NodeWorld {
            tasks: vec![failed_task(me.id, TaskOp::VmStart, 120_000)],
            me: Some(me.clone()),
            sample: Some(sample(10.0)),
            ..NodeWorld::default()
        };
        let v = w.verdicts(Uuid::nil(), &s, &mut Timers::new(), NOW);
        assert_eq!(v[0].0.name, "svc01");
        assert_eq!(v[0].1.truth, Truth::True);
        assert_eq!(
            v[0].1.matched[0].text,
            "task_failed(ops=[vm-start]): 2m ago"
        );
        // 창 밖이거나 다른 종류면 거짓
        w.tasks = vec![failed_task(me.id, TaskOp::VmStart, 700_000)];
        let v = w.verdicts(Uuid::nil(), &s, &mut Timers::new(), NOW);
        assert_eq!(v[0].1.truth, Truth::False);
        w.tasks = vec![failed_task(me.id, TaskOp::VmStop, 1_000)];
        let v = w.verdicts(Uuid::nil(), &s, &mut Timers::new(), NOW);
        assert_eq!(v[0].1.truth, Truth::False);
    }
}
