//! 클러스터 업그레이드(계획 118 — 설계 2026-12-17 §4 "무중단(롤링) 업그레이드"): 사전 점검과 계획 미리 보기, 만들기, 일시정지·
//! 이어 가기·중단·다시 시도·건너뛰기. 실행은 리더의 [`manager::UpgradeManager`]가 Raft의 상태로 한다(리더가 바뀌어도 이어 간다).
//!
//! 계획: 노드 차례는 위트니스 처음(조율하지 않음 — 직접 올림), 이름 순, 지금 리더 마지막. 노드마다 비우기 시뮬레이션
//! ([`crate::simulate_api::simulate_upgrade_drain`])으로 VM이 갈 곳·예상 시간·HA 예비를 보고, 라이브로 옮길 수 없는 VM은
//! 고를 수 있는 처리(꺼서 옮기기·잠깐 멈춤·건너뛰기)를 낸다.

pub mod manager;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{List, lookup};
use crate::scheduler::{Inventory, disk_moves};
use crate::state::AppState;
use crate::update_bundles::Chosen;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::admission;
use orbivisor_types::backup::default_backup_name;
use orbivisor_types::node::{
    CLUSTER_UPGRADE, Node, NodeSpec, OS_PATCHING, UPDATE_BUNDLES, UPGRADE_ROLLBACK,
};
use orbivisor_types::os_patch::{OsPatchProblem, OsPatchReport, OsPatchScope};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::state_check::{StateProblemLevel, StateReport};
use orbivisor_types::task::{TaskOp, TaskSpec, TaskState};
use orbivisor_types::upgrade::{
    CheckLevel, ClusterUpgrade, ClusterUpgradeSpec, ClusterUpgradeStatus, Decision, PackageStep,
    PlanNode, PlanVm, RestartMode, RollbackSpec, UpgradeCheck, UpgradeNode, UpgradeOptions,
    UpgradePlan, UpgradeState, VmAction, node_eta_secs, order_nodes, skips_versions,
};
use orbivisor_types::version;
use orbivisor_types::vm::{PowerState, Vm};
use uuid::Uuid;

pub use manager::{UpgradeManager, UpgradeManagerConfig};

/// 꾸러미 이름(노드 업데이트가 알린 새 판을 읽는다)
const PACKAGE: &str = "orbivisor";

/// 앞 판 확인(계획 179)과 롤백 앞의 상태 백업이 이보다 오래되면 다시 해야 한다(초).
const ROLLBACK_FRESH_SECS: u64 = 3600;

/// HVF(macOS) 노드는 VM을 옮기지 못한다.
const HVF: &str = "qemu-hvf";

fn check(code: &str, level: CheckLevel, message: impl Into<String>) -> UpgradeCheck {
    UpgradeCheck {
        code: code.into(),
        level,
        message: message.into(),
        nodes: Vec::new(),
        vms: Vec::new(),
        params: BTreeMap::new(),
    }
}

/// 노드 업데이트가 알린 orbivisor의 새 판
fn candidate(node: &Node) -> Option<String> {
    node.status
        .updates
        .as_ref()?
        .packages
        .iter()
        .find(|p| p.name == PACKAGE)
        .map(|p| p.candidate.clone())
}

/// 노드 업데이트가 커널 꾸러미를 알렸다(재부팅이 필요하다).
pub(crate) fn kernel_update(node: &Node) -> bool {
    node.status.updates.as_ref().is_some_and(|u| {
        u.packages
            .iter()
            .any(|p| p.name.starts_with("linux-image") || p.name.starts_with("kernel"))
    })
}

/// 라이브로 옮길 수 없는 까닭: 영어 한 줄·갈래(`hvf`·`gpu`·`confidential`·`local_cdrom`)·값
type Unmovable = (String, &'static str, BTreeMap<String, String>);

/// VM이 고를 수 있는 처리와 기본, 라이브로 옮길 수 없는 까닭
fn classify(
    vm: &Vm,
    node: &Node,
    inv: &Inventory,
    gpu_default: Option<orbivisor_types::gpu::GpuMovePolicy>,
) -> (Vec<VmAction>, VmAction, Option<Unmovable>) {
    use orbivisor_types::gpu::GpuMovePolicy;
    if node.status.hypervisor == HVF {
        return (
            vec![VmAction::Stay, VmAction::Skip],
            VmAction::Stay,
            Some((
                "hvf node (VMs cannot migrate)".into(),
                "hvf",
                BTreeMap::new(),
            )),
        );
    }
    if let Some(why) = crate::scheduler::cold_only(vm) {
        let default = match crate::scheduler::gpu_policy(vm, gpu_default) {
            GpuMovePolicy::Restart => VmAction::Cold,
            _ => VmAction::Stay,
        };
        let code = match why {
            "has GPUs" => "gpu",
            "container" => "container",
            _ => "confidential",
        };
        return (
            vec![VmAction::Cold, VmAction::Stay, VmAction::Skip],
            default,
            Some((format!("{why} (not migrated live)"), code, BTreeMap::new())),
        );
    }
    if let (Some(reason), Some((iso, pool))) = (
        crate::vms::local_cdrom(vm, inv),
        crate::vms::local_cdrom_iso(vm, inv),
    ) {
        let params = BTreeMap::from([("iso".to_string(), iso), ("pool".to_string(), pool)]);
        return (
            vec![VmAction::Stay, VmAction::Skip],
            VmAction::Stay,
            Some((reason, "local_cdrom", params)),
        );
    }
    (
        vec![
            VmAction::Live,
            VmAction::Cold,
            VmAction::Stay,
            VmAction::Skip,
        ],
        VmAction::Live,
        None,
    )
}

/// `packages: file`이면 고른 묶음. 묶음과 꾸러미 단계가 맞지 않으면 400
fn chosen_bundle(
    c: &orbivisor_cluster::Cluster,
    opts: &UpgradeOptions,
) -> Result<Option<Chosen>, ApiError> {
    match (opts.packages, &opts.bundle) {
        (PackageStep::File, Some(key)) => Ok(Some(crate::update_bundles::choose(c, key)?)),
        (PackageStep::File, None) => Err(ApiError::bad_request("packages \"file\" needs a bundle")),
        (_, Some(_)) => Err(ApiError::bad_request(
            "a bundle is only used with packages \"file\"",
        )),
        (_, None) if opts.rollback => Err(ApiError::bad_request(
            "a rollback needs packages \"file\" and a bundle",
        )),
        (_, None) => Ok(None),
    }
}

/// 묶음을 준비하지 못한 노드
fn not_ready<'a>(b: &Chosen, nodes: impl Iterator<Item = &'a Node>) -> Option<UpgradeCheck> {
    let names: Vec<String> = nodes
        .filter_map(|n| Some(format!("{} ({})", n.name, b.not_ready.get(&n.id)?)))
        .collect();
    if names.is_empty() {
        return None;
    }
    let mut k = check(
        "bundle_not_ready",
        CheckLevel::Blocking,
        "some nodes have not prepared the update bundle",
    );
    k.nodes = names;
    Some(k)
}

/// 묶음의 판으로 내려갈 수 있는지(계획 179): 내려갈 노드마다 방금 한 확인이 있고, 앞 판이 읽지 못하는 기록이 없어야 한다. 잃는 칸은
/// `accept_loss`면 주의다. 둘째 값은 내려가는 동안 쓸 수 있는 기능
fn rollback_checks(
    b: &Chosen,
    nodes: &[Node],
    accept_loss: bool,
    now: u64,
) -> (Vec<UpgradeCheck>, Vec<String>) {
    let order = |n: &Node| {
        let v = n.status.version.as_deref()?;
        Some(version::compare(v, &b.version))
    };
    let nodes = || nodes.iter().filter(|n| !n.spec.witness);
    let going: Vec<&Node> = nodes()
        .filter(|n| order(n).is_some_and(|o| o.is_gt()))
        .collect();
    let lower: Vec<String> = nodes()
        .filter(|n| order(n).is_some_and(|o| o.is_lt()))
        .map(|n| n.name.clone())
        .collect();
    let blocking = |code: &str, message: String, nodes: Vec<String>| {
        let mut k = check(code, CheckLevel::Blocking, message);
        k.params.insert("version".into(), b.version.clone());
        k.nodes = nodes;
        k
    };
    if going.is_empty() || !lower.is_empty() {
        let why = if going.is_empty() {
            format!("no node runs a version newer than {}", b.version)
        } else {
            format!("some nodes already run a version older than {}", b.version)
        };
        return (vec![blocking("rollback_not_older", why, lower)], Vec::new());
    }
    let mut out: Vec<UpgradeCheck> = not_ready(b, going.iter().copied()).into_iter().collect();
    let (mut unchecked, mut failed) = (Vec::new(), Vec::new());
    let mut reports: Vec<(&str, &StateReport)> = Vec::new();
    for n in going {
        let seen = b.rollback.get(&n.id).filter(|s| {
            Some(&s.from) == n.status.version.as_ref() && s.at + ROLLBACK_FRESH_SECS > now
        });
        match seen.map(|s| (&s.report, &s.error)) {
            Some((Some(report), None)) => reports.push((&n.name, report)),
            Some((_, Some(e))) => failed.push(format!("{} ({e})", n.name)),
            _ => unchecked.push(n.name.clone()),
        }
    }
    let named = |level| -> Vec<String> {
        reports
            .iter()
            .filter_map(|(n, r)| Some(format!("{n} ({})", crate::rollback_check::named(r, level)?)))
            .collect()
    };
    let mut add = |code, message: String, nodes: Vec<String>| {
        if !nodes.is_empty() {
            out.push(blocking(code, message, nodes));
        }
    };
    let v = &b.version;
    add(
        "rollback_unchecked",
        format!(
            "some nodes have not checked in the last hour whether {v} can read the current state"
        ),
        unchecked,
    );
    add(
        "rollback_failed",
        format!("some nodes could not check whether {v} can read the current state"),
        failed,
    );
    add(
        "rollback_unreadable",
        format!("{v} cannot read some records; delete them or turn off what they belong to first"),
        named(StateProblemLevel::Unreadable),
    );
    add(
        "rollback_lossy",
        format!("{v} would drop some settings of these records"),
        named(StateProblemLevel::Lossy),
    );
    if accept_loss && let Some(k) = out.iter_mut().find(|k| k.code == "rollback_lossy") {
        k.level = CheckLevel::Warning;
    }
    // 같은 묶음이라 노드마다 같지만, 판마다 꾸러미가 다를 수 있어 모두가 아는 것만 남긴다.
    let mut features = reports
        .first()
        .map_or(Vec::new(), |(_, r)| r.features.clone());
    features.retain(|f| reports.iter().all(|(_, r)| r.features.contains(f)));
    (out, features)
}

/// 내려갈 판에 알려진 취약점이 있는지(가져온 권고 파일, 계획 143-5b)
fn vulnerable(
    c: &orbivisor_cluster::Cluster,
    version: &str,
) -> Result<Option<UpgradeCheck>, ApiError> {
    use orbivisor_types::advisory::{ADVISORIES_NAME, AdvisoriesSpec, affects};
    let stored = c.get_by_name::<AdvisoriesSpec>(ADVISORIES_NAME)?;
    let known = stored.map(|a| a.spec.advisories()).unwrap_or_default();
    let ids: Vec<String> = known
        .into_iter()
        .filter(|a| a.component == "orbivisord" && affects(&a.affected, version) == Some(true))
        .map(|a| format!("{} ({})", a.id, a.severity.as_str()))
        .collect();
    if ids.is_empty() {
        return Ok(None);
    }
    let mut k = check(
        "rollback_vulnerable",
        CheckLevel::Warning,
        format!("{version} has known vulnerabilities: {}", ids.join(", ")),
    );
    k.params.insert("version".into(), version.into());
    k.params.insert("ids".into(), ids.join(", "));
    Ok(Some(k))
}

/// 묶음으로 올릴 수 있는지: 노드마다 준비됐는지, 낮은 판이 아닌지, 할 일이 있는지
fn bundle_checks(b: &Chosen, nodes: &[Node]) -> Vec<UpgradeCheck> {
    let mut out = Vec::new();
    let nodes: Vec<&Node> = nodes.iter().filter(|n| !n.spec.witness).collect();
    let behind = |n: &&&Node| n.status.version.as_deref() != Some(&b.version);
    let newer: Vec<String> = nodes
        .iter()
        .filter_map(|n| {
            let v = n.status.version.as_deref()?;
            orbivisor_types::version::compare(v, &b.version)
                .is_gt()
                .then(|| format!("{} ({v})", n.name))
        })
        .collect();
    if !newer.is_empty() {
        let mut k = check(
            "bundle_older",
            CheckLevel::Blocking,
            format!("some nodes already run a newer version than {}", b.version),
        );
        k.params.insert("version".into(), b.version.clone());
        k.nodes = newer;
        out.push(k);
        return out;
    }
    if nodes.iter().filter(behind).count() == 0 {
        let mut k = check(
            "bundle_same",
            CheckLevel::Blocking,
            format!("every node already runs {}", b.version),
        );
        k.params.insert("version".into(), b.version.clone());
        out.push(k);
    }
    out.extend(not_ready(b, nodes.iter().filter(behind).copied()));
    out
}

/// 앞으로 예약할 수 있는 날
const MAX_SCHEDULE_DAYS: u64 = 90;

/// OS 패치와 예약(계획 199)의 칸이 서로 맞는지. 어긋나면 400
fn check_os_options(opts: &UpgradeOptions, now_ms: u64) -> Result<(), ApiError> {
    if opts.os_scope.is_some() && opts.packages != PackageStep::Os {
        return Err(ApiError::bad_request(
            "os_scope is only used with packages \"os\"",
        ));
    }
    let Some(at) = opts.start_at else {
        return Ok(());
    };
    if opts.rollback {
        // 앞 버전이 지금 기록을 읽을 수 있는지는 한 시간만 믿는다(계획 179).
        return Err(ApiError::bad_request("a rollback cannot be scheduled"));
    }
    if at <= now_ms || at > now_ms + MAX_SCHEDULE_DAYS * 86_400_000 {
        return Err(ApiError::bad_request(format!(
            "start_at must be in the future, at most {MAX_SCHEDULE_DAYS} days ahead"
        )));
    }
    Ok(())
}

/// 예약한 것을 만들 때 고른 것(시작할 때 계획을 다시 세운다)
fn options_of(spec: &ClusterUpgradeSpec) -> UpgradeOptions {
    UpgradeOptions {
        packages: spec.packages,
        restart: spec.restart,
        move_back: spec.move_back,
        vm_actions: spec.vm_actions.clone(),
        allow_no_quorum_margin: spec.allow_no_quorum_margin,
        bundle: spec.bundle.map(|b| b.to_string()),
        os_scope: spec.os_scope,
        ..Default::default()
    }
}

/// 시작을 막는 점검들의 글
fn blocked_by(plan: &UpgradePlan) -> String {
    let blocking = (plan.checks.iter()).filter(|k| k.level == CheckLevel::Blocking);
    let texts: Vec<&str> = blocking.map(|k| k.message.as_str()).collect();
    texts.join("; ")
}

/// OS 패치를 할 수 있는지(계획 199): 노드마다 확인한 결과가 있고, 저장소에 닿고, 할 일이 있는지
fn os_checks(nodes: &[Node], scope: OsPatchScope, source: Option<Uuid>) -> Vec<UpgradeCheck> {
    let mut out = Vec::new();
    let nodes: Vec<&Node> = nodes.iter().filter(|n| !n.spec.witness).collect();
    let mut add = |code: &str, message: &str, nodes: Vec<String>| {
        if !nodes.is_empty() {
            let mut k = check(code, CheckLevel::Blocking, message);
            k.nodes = nodes;
            out.push(k);
        }
    };
    let named = |pick: &dyn Fn(&OsPatchReport) -> bool| -> Vec<String> {
        let picked = nodes.iter().filter(|n| {
            let r = n.status.os_patches.as_ref();
            r.is_some_and(|r| r.manager.is_some() && pick(r))
        });
        picked.map(|n| n.name.clone()).collect()
    };
    let unsupported = nodes.iter().filter(|n| {
        let r = n.status.os_patches.as_ref();
        r.is_none_or(|r| r.manager.is_none())
    });
    add(
        "os_patches_unsupported",
        "some nodes have neither dnf nor apt, so their OS cannot be patched here",
        unsupported.map(|n| n.name.clone()).collect(),
    );
    add(
        "os_patches_unchecked",
        "some nodes have not checked for security updates yet; check them now",
        named(&|r| r.checked_at.is_none() && r.error.is_none()),
    );
    add(
        "os_patches_source_changed",
        "the patch source was changed and some nodes have not checked it yet; wait a moment",
        named(&|r| r.checked_at.is_some() && r.source != source),
    );
    add(
        "os_patches_source",
        "some nodes cannot use the chosen patch file",
        named(&|r| r.source == source && r.problem == Some(OsPatchProblem::Source)),
    );
    if scope == OsPatchScope::Security {
        add(
            "os_patches_no_advisories",
            "the patch file has no security advisories (an installation DVD does not); install all updates instead",
            named(&|r| r.source == source && r.error.is_none() && r.advisories_missing),
        );
    }
    add(
        "os_patches_unreachable",
        "some nodes cannot reach their package repositories; connect them to a repository first",
        named(&|r| r.problem == Some(OsPatchProblem::Unreachable)),
    );
    add(
        "os_patches_failed",
        "the last security update check failed on some nodes",
        named(&|r| r.problem == Some(OsPatchProblem::Failed)),
    );
    if out.is_empty() && !nodes.iter().any(|n| os_work(n, scope)) {
        out.push(check(
            "os_patches_none",
            CheckLevel::Blocking,
            "every node already has the security updates installed",
        ));
    }
    out
}

/// 이 노드에 설치할 패치나 재부팅이 남았는지
fn os_work(node: &Node, scope: OsPatchScope) -> bool {
    let r = node.status.os_patches.as_ref();
    r.is_some_and(|r| r.has_work(scope))
}

/// 사전 점검과 계획, 그리고 그대로 만들 업그레이드. `own`은 시작하려는 예약한 업그레이드다(자신은 "도는 업그레이드"가 아니다).
pub(crate) fn build_plan(
    state: &AppState,
    opts: &UpgradeOptions,
    own: Option<Uuid>,
) -> Result<(UpgradePlan, ClusterUpgradeSpec), ApiError> {
    let c = &state.cluster;
    let settings = c
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .map(|s| s.spec)
        .unwrap_or_default();
    let mut nodes = c.list::<NodeSpec>()?.1;
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    let members = c.members();
    let leader = members.leader.map(|n| n.0);
    let inv0 = Inventory::load(c)?;
    let snap = crate::admission::snapshot(c)?;
    let limits = snap.limits;
    let tasks = c.list::<TaskSpec>()?.1;
    let gpu_default = crate::scheduler::cluster_gpu_policy(c);
    let mut checks = Vec::new();
    let bundle = chosen_bundle(c, opts)?;
    check_os_options(opts, orbivisor_types::task::now_ms())?;
    let os = (opts.packages == PackageStep::Os).then(|| opts.os_scope.unwrap_or_default());

    // 도는 업그레이드
    if let Some(u) = c
        .list::<ClusterUpgradeSpec>()?
        .1
        .iter()
        .find(|u| Some(u.id) != own && !u.status.state.is_finished())
    {
        let mut k = check(
            "upgrade_running",
            CheckLevel::Blocking,
            format!("cluster upgrade {:?} has not finished", u.name),
        );
        k.params.insert("name".into(), u.name.clone());
        checks.push(k);
    }
    // 과반수 여유: 투표 노드 하나가 다시 켜지는 동안에도 과반수가 남아야 한다.
    let voters = members.voters.len();
    if voters < 3 {
        let level = if opts.allow_no_quorum_margin {
            CheckLevel::Warning
        } else {
            CheckLevel::Blocking
        };
        let mut k = check(
            "quorum_margin",
            level,
            format!(
                "the cluster has {voters} voting node(s); while one restarts there is no quorum (writes stop for seconds and HA leases may lapse) — add a witness, or allow it"
            ),
        );
        k.params.insert("voters".into(), voters.to_string());
        checks.push(k);
    }
    let offline: Vec<String> = nodes
        .iter()
        .filter(|n| !n.status.online)
        .map(|n| n.name.clone())
        .collect();
    if !offline.is_empty() {
        let mut k = check(
            "offline",
            CheckLevel::Blocking,
            "some nodes are offline; bring them back or remove them first",
        );
        k.nodes = offline;
        checks.push(k);
    }
    let maintenance: Vec<String> = nodes
        .iter()
        .filter(|n| n.spec.maintenance && !n.spec.witness)
        .map(|n| n.name.clone())
        .collect();
    if !maintenance.is_empty() {
        let mut k = check(
            "maintenance",
            CheckLevel::Warning,
            "some nodes are already in maintenance; the upgrade takes them out when it is done",
        );
        k.nodes = maintenance;
        checks.push(k);
    }
    if opts.packages == PackageStep::Apt {
        let unsupported: Vec<String> = nodes
            .iter()
            .filter(|n| !n.spec.witness && n.status.updates.is_none())
            .map(|n| n.name.clone())
            .collect();
        if !unsupported.is_empty() {
            let mut k = check(
                "updates",
                CheckLevel::Blocking,
                "some nodes do not check for updates (no apt); use an uploaded update file, or upgrade them by hand and skip the package step",
            );
            k.nodes = unsupported;
            checks.push(k);
        }
        let failed: Vec<String> = nodes
            .iter()
            .filter(|n| n.status.updates.as_ref().is_some_and(|u| u.error.is_some()))
            .map(|n| n.name.clone())
            .collect();
        if !failed.is_empty() {
            let mut k = check(
                "updates_failed",
                CheckLevel::Warning,
                "the last update check failed on some nodes",
            );
            k.nodes = failed;
            checks.push(k);
        }
    }
    if let Some(scope) = os {
        checks.extend(os_checks(&nodes, scope, crate::os_patch_files::chosen(c)));
    }
    let mut rollback = None;
    if let Some(b) = &bundle {
        if opts.rollback {
            let now = crate::backups::now();
            let (found, features) = rollback_checks(b, &nodes, opts.accept_loss, now);
            checks.extend(found);
            checks.extend(vulnerable(c, &b.version)?);
            rollback = Some(RollbackSpec {
                features,
                accept_loss: opts.accept_loss,
            });
        } else {
            checks.extend(bundle_checks(b, &nodes));
        }
    }
    // 도는 이동·비우기·업그레이드·다시 켜기, 백업
    let busy: Vec<String> = tasks
        .iter()
        .filter(|t| !t.status.state.is_finished())
        .filter(|t| {
            matches!(
                t.spec.op,
                TaskOp::VmMigrate { .. }
                    | TaskOp::NodeDrain
                    | TaskOp::NodeUpgrade
                    | TaskOp::NodePackageInstall { .. }
                    | TaskOp::NodeOsPatch { .. }
                    | TaskOp::NodeRestart { .. }
                    | TaskOp::SanPrepare { .. }
                    | TaskOp::VmMoveCold { .. }
                    | TaskOp::VmFtProtect
            )
        })
        .filter_map(|t| {
            serde_json::to_value(&t.spec.op)
                .ok()
                .and_then(|v| v["kind"].as_str().map(str::to_string))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !busy.is_empty() {
        let mut k = check(
            "busy",
            CheckLevel::Blocking,
            format!(
                "migrations, drains or upgrades are running ({}); wait for them to finish",
                busy.join(", ")
            ),
        );
        k.params.insert("kinds".into(), busy.join(", "));
        checks.push(k);
    }
    let backups = tasks
        .iter()
        .filter(|t| {
            t.status.state == TaskState::Running && matches!(t.spec.op, TaskOp::VmBackup { .. })
        })
        .count();
    if backups > 0 {
        let mut k = check(
            "backups",
            CheckLevel::Warning,
            format!("{backups} backup(s) are running; their VMs move after the backup finishes"),
        );
        k.params.insert("count".into(), backups.to_string());
        checks.push(k);
    }
    // 계획 143-1: 업그레이드 전에 최근 상태 백업이 있으면 좋다(막지 않음).
    let hours = if opts.rollback {
        1
    } else {
        crate::state_backup::RECENT_SECS / 3600
    };
    if crate::state_backup::no_recent_backup(c, crate::backups::now(), hours * 3600)? {
        let mut k = check(
            "state_backup",
            CheckLevel::Warning,
            format!(
                "no cluster state backup succeeded in the last {hours} hour(s); take one before upgrading (Settings or `orbivisorctl state-backup run`)"
            ),
        );
        k.params.insert("hours".into(), hours.to_string());
        checks.push(k);
    }
    // 판(위트니스는 이 업그레이드가 다루지 않는다)
    let versions = || {
        let nodes = nodes.iter().filter(|n| !n.spec.witness);
        nodes.filter_map(|n| n.status.version.clone())
    };
    let from_version = versions().min_by(|a, b| {
        orbivisor_types::upgrade::major_minor(a)
            .cmp(&orbivisor_types::upgrade::major_minor(b))
            .then(a.cmp(b))
    });
    // 내려가면 가장 높은 판에서 온다.
    let from_version = if opts.rollback {
        versions().max_by(|a, b| version::compare(a, b))
    } else {
        from_version
    };
    // OS 패치는 Orbivisor의 버전을 바꾸지 않는다.
    let from_version = from_version.filter(|_| os.is_none());
    let to_version = match &bundle {
        Some(b) => Some(b.version.clone()),
        None if os.is_some() => None,
        None => nodes.iter().filter_map(candidate).max(),
    };
    if let (Some(from), Some(to)) = (&from_version, &to_version)
        && !opts.rollback
        && skips_versions(from, to)
    {
        checks.push(check(
            "version_skip",
            CheckLevel::Warning,
            format!(
                "{from} -> {to} skips versions; the tested path is from the previous minor version"
            ),
        ));
    }
    // 데이터 형식(docs/reliability.md): 섞여 있으면 앞선 업그레이드가 끝나지 않았다.
    let formats: BTreeSet<Option<u32>> = nodes.iter().map(|n| n.status.data_format).collect();
    if formats.len() > 1 {
        let mut k = check(
            "data_format",
            CheckLevel::Warning,
            "nodes report different data formats; a previous upgrade may not have finished (new nodes read old data, old nodes may not read new data)",
        );
        k.nodes = nodes
            .iter()
            .map(|n| {
                format!(
                    "{} ({})",
                    n.name,
                    n.status
                        .data_format
                        .map_or("unknown".to_string(), |f| f.to_string())
                )
            })
            .collect();
        checks.push(k);
    }

    // 노드 차례와 노드마다의 비우기
    let order = order_nodes(
        &nodes
            .iter()
            .map(|n| (n.id, n.name.clone(), n.spec.witness))
            .collect::<Vec<_>>(),
        leader,
    );
    let mut inv = inv0.clone();
    let mut plan_nodes = Vec::new();
    let mut spec_nodes = Vec::new();
    let mut vm_actions = BTreeMap::new();
    let mut unmovable = Vec::new();
    let mut not_placed = Vec::new();
    let mut reserve_nodes = Vec::new();
    let mut assumed = Vec::new();
    let mut eta_total = 0;
    for id in order {
        let Some(n) = nodes.iter().find(|n| n.id == id) else {
            continue;
        };
        let (mbps, guessed) = crate::admission::link_mbps(n, &snap.settings);
        if guessed && !n.spec.witness {
            assumed.push(n.name.clone());
        }
        let reboot = match opts.restart {
            // 묶음에는 커널이 없다.
            RestartMode::Auto => match os {
                Some(scope) => {
                    (n.status.os_patches.as_ref()).is_some_and(|r| r.expects_reboot(scope))
                }
                None => bundle.is_none() && kernel_update(n),
            },
            RestartMode::Daemon => false,
            RestartMode::Reboot => true,
        };
        let role = if n.spec.witness {
            "witness"
        } else if Some(n.id) == leader {
            "leader"
        } else {
            "node"
        };
        let mut pn = PlanNode {
            node: n.id,
            name: n.name.clone(),
            role: role.into(),
            version: n.status.version.clone(),
            candidate: match &bundle {
                Some(b) => Some(b.version.clone()),
                None if os.is_some() => None,
                None => candidate(n),
            },
            data_format: n.status.data_format,
            packages: match os {
                Some(scope) => (n.status.os_patches.as_ref()).map_or(0, |r| r.packages(scope)),
                None => n
                    .status
                    .updates
                    .as_ref()
                    .map_or(0, |u| u32::try_from(u.packages.len()).unwrap_or(u32::MAX)),
            },
            reboot,
            skip: None,
            vms: Vec::new(),
            eta_secs: 0,
        };
        if n.spec.witness {
            pn.skip = Some("a witness node; upgrade its package yourself (it runs no VMs)".into());
            spec_nodes.push(UpgradeNode {
                node: n.id,
                name: n.name.clone(),
                skip: pn.skip.clone(),
            });
            plan_nodes.push(pn);
            continue;
        }
        // 묶음의 판을 이미 도는 노드는 비우지 않는다(중단한 업그레이드를 다시 시작할 때).
        if let Some(b) = &bundle
            && n.status.version.as_deref() == Some(&b.version)
        {
            pn.skip = Some(format!("already runs {}", b.version));
            spec_nodes.push(UpgradeNode {
                node: n.id,
                name: n.name.clone(),
                skip: pn.skip.clone(),
            });
            plan_nodes.push(pn);
            continue;
        }
        // 설치할 것도 재부팅할 것도 없는 노드는 비우지 않는다.
        if let Some(scope) = os
            && !os_work(n, scope)
        {
            pn.skip = Some("no security updates to install".into());
            pn.reboot = false;
            spec_nodes.push(UpgradeNode {
                node: n.id,
                name: n.name.clone(),
                skip: pn.skip.clone(),
            });
            plan_nodes.push(pn);
            continue;
        }
        let mut running: Vec<&Vm> = inv0
            .vms
            .iter()
            .filter(|v| {
                v.spec.node == Some(n.id) && v.spec.power == PowerState::Running && !v.spec.template
            })
            .collect();
        running.sort_by(|a, b| {
            let p = |v: &Vm| v.spec.ha.as_ref().map_or(50, |h| h.priority);
            p(b).cmp(&p(a))
                .then(a.spec.memory_mib.cmp(&b.spec.memory_mib))
                .then(a.name.cmp(&b.name))
        });
        let mut stay = BTreeSet::new();
        for vm in &running {
            let (choices, default, reason) = classify(vm, n, &inv0, gpu_default);
            let action = opts
                .vm_actions
                .get(&vm.id)
                .copied()
                .filter(|a| choices.contains(a))
                .unwrap_or(default);
            if matches!(action, VmAction::Stay | VmAction::Skip) {
                stay.insert(vm.id);
            }
            if action != VmAction::Live {
                vm_actions.insert(vm.id, action);
            }
            if reason.is_some() {
                unmovable.push(vm.name.clone());
            }
            let disk_bytes: u64 = disk_moves(&vm.spec, &inv0, None)
                .iter()
                .filter_map(|m| inv0.volumes.iter().find(|v| v.id == m.volume))
                .map(|v| v.spec.size_bytes)
                .sum();
            let (reason, reason_code, reason_params) = match reason {
                Some((text, code, params)) => (Some(text), Some(code.to_string()), params),
                None => (None, None, BTreeMap::new()),
            };
            pn.vms.push(PlanVm {
                vm: vm.id,
                name: vm.name.clone(),
                memory_mib: u64::from(vm.spec.memory_mib),
                disk_bytes,
                action,
                choices,
                reason,
                reason_code,
                reason_params,
                to: None,
                to_name: None,
                eta_secs: None,
            });
        }
        if let Some(v) = pn.vms.iter().find(|v| v.action == VmAction::Skip) {
            pn.skip = Some(format!("VM {} is set to skip this node", v.name));
            spec_nodes.push(UpgradeNode {
                node: n.id,
                name: n.name.clone(),
                skip: pn.skip.clone(),
            });
            plan_nodes.push(pn);
            continue;
        }
        let before = inv.clone();
        let (moved, blocked, reserve) =
            crate::simulate_api::simulate_upgrade_drain(&mut inv, &settings, n.id, &stay);
        let share = admission::slot_bps(admission::link_bytes(mbps), limits.pct, limits.send);
        let mut moves = Vec::new();
        for v in pn.vms.iter_mut() {
            if let Some(m) = moved.iter().find(|m| m.vm == v.vm) {
                v.to = Some(m.to);
                v.to_name = Some(m.to_name.clone());
                if running.iter().any(|r| r.id == v.vm && r.spec.ft.is_some()) {
                    // 넘기기: 메모리도 디스크도 복사하지 않는다
                    v.eta_secs = Some(5);
                } else if v.action == VmAction::Live {
                    v.eta_secs = admission::eta_secs(v.memory_mib << 20, v.disk_bytes, share, 0);
                } else {
                    // 꺼서 옮기기: 끄기·켜기
                    v.eta_secs = Some(60);
                }
                moves.push((v.eta_secs.unwrap_or(0), 1));
            } else if let Some((_, why)) = blocked.iter().find(|(id, _)| *id == v.vm)
                && v.action == VmAction::Live
            {
                not_placed.push(format!("{} ({})", v.name, why.reason));
                if v.reason.is_none() {
                    // 갈래가 있으면 화면이 제 말로 옮긴다
                    v.reason = Some(why.reason.clone());
                    v.reason_code = why.code.clone();
                    v.reason_params = why.params.clone();
                }
            }
        }
        if reserve == Some(false) {
            reserve_nodes.push(n.name.clone());
        }
        pn.eta_secs = node_eta_secs(&moves, limits.send, opts.packages, reboot, opts.move_back);
        eta_total += pn.eta_secs;
        if opts.move_back {
            inv = before;
        }
        spec_nodes.push(UpgradeNode {
            node: n.id,
            name: n.name.clone(),
            skip: None,
        });
        plan_nodes.push(pn);
    }
    if !not_placed.is_empty() {
        let mut k = check(
            "evacuation",
            CheckLevel::Blocking,
            "some VMs have nowhere to go while their node is upgraded; free capacity, or choose cold move, stay or skip for them",
        );
        k.vms = not_placed;
        checks.push(k);
    }
    if !reserve_nodes.is_empty() {
        let mut k = check(
            "ha_reserve",
            CheckLevel::Blocking,
            "emptying these nodes breaks the HA reserve (ha_reserve); free capacity or lower the reserve",
        );
        k.nodes = reserve_nodes;
        checks.push(k);
    }
    if !unmovable.is_empty() {
        let mut k = check(
            "unmovable_vms",
            CheckLevel::Warning,
            "some VMs cannot migrate live; choose cold move, stay (paused with the node) or skip (keep the node as is)",
        );
        k.vms = unmovable;
        checks.push(k);
    }
    let can_start = !checks.iter().any(|k| k.level == CheckLevel::Blocking);
    let spec = ClusterUpgradeSpec {
        packages: opts.packages,
        restart: opts.restart,
        move_back: opts.move_back,
        vm_actions,
        nodes: spec_nodes,
        from_version: from_version.clone(),
        to_version: to_version.clone(),
        bundle: bundle.map(|b| b.id),
        rollback,
        os_scope: os,
        start_at: opts.start_at,
        allow_no_quorum_margin: opts.start_at.is_some() && opts.allow_no_quorum_margin,
    };
    Ok((
        UpgradePlan {
            checks,
            can_start,
            nodes: plan_nodes,
            eta_secs: eta_total,
            limits,
            assumed_links: assumed,
            from_version,
            to_version,
        },
        spec,
    ))
}

/// 사전 점검과 계획(기본 선택: 꾸러미 apt, 다시 켜기 자동, 되돌리기 없음)
#[utoipa::path(get, path = "/cluster-upgrades/check", tag = "cluster",
    responses((status = 200, body = UpgradePlan), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn check_upgrade(
    State(state): State<Arc<AppState>>,
) -> Result<Json<UpgradePlan>, ApiError> {
    Ok(Json(
        build_plan(&state, &UpgradeOptions::default(), None)?.0,
    ))
}

/// 고른 것(꾸러미 단계, 다시 켜기, 되돌리기, VM별 처리)으로 사전 점검과 계획을 낸다. 앞 판이 읽지 못하는 기록의 이름은 관리자만 본다.
#[utoipa::path(post, path = "/cluster-upgrades/preview", tag = "cluster",
    request_body = UpgradeOptions,
    responses((status = 200, body = UpgradePlan), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_upgrade(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(opts): Json<UpgradeOptions>,
) -> Result<Json<UpgradePlan>, ApiError> {
    let mut plan = build_plan(&state, &opts, None)?.0;
    if !crate::rollback_check::sees_names(&state, &principal) {
        let names = ["rollback_unreadable", "rollback_lossy"];
        let checks = plan.checks.iter_mut();
        for k in checks.filter(|k| names.contains(&k.code.as_str())) {
            for n in &mut k.nodes {
                n.truncate(n.find(" (").unwrap_or(n.len()));
            }
        }
    }
    Ok(Json(plan))
}

/// 업그레이드를 시작한다(202 — 리더가 곧 첫 노드를 유지보수로 바꾼다). 모든 노드가 `cluster-upgrade`를 알아야 하고(409
/// `cluster_upgrading`), 막는 점검이 있으면 409 `upgrade_precheck_failed`(`details.checks`)다.
#[utoipa::path(post, path = "/cluster-upgrades", tag = "cluster",
    request_body = UpgradeOptions,
    responses((status = 202, body = Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_upgrade(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(opts): Json<UpgradeOptions>,
) -> Result<(StatusCode, Json<ClusterUpgrade>), ApiError> {
    let c = &state.cluster;
    require_feature(c, CLUSTER_UPGRADE)?;
    if opts.packages == PackageStep::File {
        require_feature(c, UPDATE_BUNDLES)?;
    }
    if opts.rollback {
        require_feature(c, UPGRADE_ROLLBACK)?;
    }
    if opts.packages == PackageStep::Os || opts.start_at.is_some() {
        require_feature(c, OS_PATCHING)?;
    }
    crate::ca_rotation::refuse_during_rotation(&crate::cluster::cluster_info(&state)?.spec)?;
    let (plan, spec) = build_plan(&state, &opts, None)?;
    if !plan.can_start {
        let blocking: Vec<&UpgradeCheck> = plan
            .checks
            .iter()
            .filter(|k| k.level == CheckLevel::Blocking)
            .collect();
        let why = blocked_by(&plan);
        let mut e = ApiError::conflict(
            "upgrade_precheck_failed",
            format!("the upgrade cannot start: {why}"),
        );
        e.details = Some(serde_json::json!({ "checks": blocking }));
        return Err(e);
    }
    // 상태의 시각은 유닉스 ms, 이름은 초 단위 시각으로 짓는다.
    let at = orbivisor_types::task::now_ms();
    let mut upgrade: ClusterUpgrade =
        Resource::new(default_backup_name("upgrade", at / 1000), spec);
    upgrade.status = ClusterUpgradeStatus::new(&upgrade.spec, at, Some(principal.name.clone()));
    match c.create(&upgrade).await {
        Ok(revision) => upgrade.revision = revision,
        // 같은 때 만든 것, 겹침 키(끝나지 않은 업그레이드는 하나뿐)
        Err(ClusterError::Rejected(Rejection::NameTaken { .. }))
        | Err(ClusterError::Rejected(Rejection::InUse { .. })) => {
            return Err(ApiError::conflict(
                "upgrade_running",
                "another cluster upgrade has not finished",
            ));
        }
        Err(e) => return Err(e.into()),
    }
    audit.detail(format!(
        "cluster-upgrade {} {} (nodes {}; packages {:?}{}, restart {:?}{})",
        match upgrade.spec.start_at {
            Some(at) => format!("schedule at {}", at / 1000),
            None => "start".into(),
        },
        upgrade.name,
        upgrade
            .spec
            .nodes
            .iter()
            .map(|n| n.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        upgrade.spec.packages,
        match (upgrade.spec.bundle, &upgrade.spec.to_version) {
            (Some(id), Some(v)) => {
                let what = match (opts.rollback, opts.accept_loss) {
                    (true, true) => "rollback, loss accepted, to ",
                    (true, false) => "rollback to ",
                    _ => "",
                };
                format!(" ({what}update-bundle {v} {id})")
            }
            _ => String::new(),
        },
        upgrade.spec.restart,
        if upgrade.spec.move_back {
            ", move back"
        } else {
            ""
        }
    ));
    Ok((StatusCode::ACCEPTED, Json(upgrade)))
}

/// 업그레이드 목록(새것부터)
#[utoipa::path(get, path = "/cluster-upgrades", tag = "cluster",
    responses((status = 200, body = List<Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_upgrades(
    State(state): State<Arc<AppState>>,
) -> Result<Json<List<ClusterUpgrade>>, ApiError> {
    let (revision, mut items) = state.cluster.list::<ClusterUpgradeSpec>()?;
    items.sort_by_key(|u| std::cmp::Reverse(u.id));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/cluster-upgrades/{key}", tag = "cluster",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_upgrade(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<ClusterUpgrade>, ApiError> {
    Ok(Json(lookup::<ClusterUpgradeSpec>(&state.cluster, &key)?))
}

/// 상태를 `edit`으로 바꿔 쓴다(그사이 실행기가 썼으면 다시 읽어). `edit`이 `None`이면 쓰지 않는다. 끝난 업그레이드는 409
/// `upgrade_finished`.
async fn mark(
    state: &AppState,
    key: &str,
    edit: impl Fn(&ClusterUpgrade) -> Result<Option<ClusterUpgradeStatus>, ApiError>,
) -> Result<ClusterUpgrade, ApiError> {
    let c = &state.cluster;
    for _ in 0..10 {
        let u = lookup::<ClusterUpgradeSpec>(c, key)?;
        if u.status.state.is_finished() {
            return Err(ApiError::conflict(
                "upgrade_finished",
                format!("cluster upgrade {:?} has finished", u.name),
            ));
        }
        let Some(status) = edit(&u)? else {
            return Ok(u);
        };
        match c
            .update_status_checked::<ClusterUpgradeSpec>(u.id, u.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => return lookup::<ClusterUpgradeSpec>(c, &u.id.to_string()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the cluster upgrade kept changing; try again",
    ))
}

fn not_blocked(u: &ClusterUpgrade) -> ApiError {
    ApiError::conflict(
        "upgrade_not_blocked",
        format!(
            "cluster upgrade {:?} is not stopped at a failed step",
            u.name
        ),
    )
}

/// 일시정지: 하던 단계(돌고 있는 Task)는 끝까지 가고 다음 단계를 시작하지 않는다.
#[utoipa::path(post, path = "/cluster-upgrades/{key}/actions/pause", tag = "cluster",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn pause_upgrade(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<ClusterUpgrade>, ApiError> {
    let u = mark(&state, &key, |u| {
        if u.status.state != UpgradeState::Running || u.status.pause_requested {
            return Ok(None);
        }
        let mut s = u.status.clone();
        s.pause_requested = true;
        Ok(Some(s))
    })
    .await?;
    audit.detail(format!("cluster-upgrade pause {}", u.name));
    Ok(Json(u))
}

/// 일시정지한 업그레이드를 이어 간다.
#[utoipa::path(post, path = "/cluster-upgrades/{key}/actions/resume", tag = "cluster",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn resume_upgrade(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<ClusterUpgrade>, ApiError> {
    crate::ca_rotation::refuse_during_rotation(&crate::cluster::cluster_info(&state)?.spec)?;
    let u = mark(&state, &key, |u| {
        let mut s = u.status.clone();
        s.pause_requested = false;
        if s.state == UpgradeState::Paused {
            s.state = UpgradeState::Running;
        }
        Ok((s != u.status).then_some(s))
    })
    .await?;
    audit.detail(format!("cluster-upgrade resume {}", u.name));
    Ok(Json(u))
}

/// 중단: 지금 노드를 유지보수에서 풀고 끝낸다(꾸러미·다시 켜기가 이미 시작했으면 그 노드는 끝까지 간다).
#[utoipa::path(post, path = "/cluster-upgrades/{key}/actions/abort", tag = "cluster",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn abort_upgrade(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<ClusterUpgrade>, ApiError> {
    let u = mark(&state, &key, |u| {
        if u.status.state == UpgradeState::Aborting || u.status.abort_requested {
            return Ok(None);
        }
        let mut s = u.status.clone();
        s.abort_requested = true;
        Ok(Some(s))
    })
    .await?;
    audit.detail(format!("cluster-upgrade abort {}", u.name));
    Ok(Json(u))
}

async fn decide(
    state: &AppState,
    key: &str,
    decision: Decision,
) -> Result<ClusterUpgrade, ApiError> {
    mark(state, key, |u| {
        if u.status.state != UpgradeState::Blocked {
            return Err(not_blocked(u));
        }
        let mut s = u.status.clone();
        s.decision = Some(decision);
        Ok(Some(s))
    })
    .await
}

/// 멈춘(실패한) 단계를 다시 한다. 멈춰 있지 않으면 409 `upgrade_not_blocked`.
#[utoipa::path(post, path = "/cluster-upgrades/{key}/actions/retry", tag = "cluster",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn retry_upgrade(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<ClusterUpgrade>, ApiError> {
    let u = decide(&state, &key, Decision::Retry).await?;
    audit.detail(format!("cluster-upgrade retry {}", u.name));
    Ok(Json(u))
}

/// 멈춘 노드를 건너뛴다(유지보수를 풀고 다음 노드로). 멈춰 있지 않으면 409 `upgrade_not_blocked`.
#[utoipa::path(post, path = "/cluster-upgrades/{key}/actions/skip", tag = "cluster",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn skip_upgrade_node(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<ClusterUpgrade>, ApiError> {
    let u = decide(&state, &key, Decision::Skip).await?;
    audit.detail(format!("cluster-upgrade skip {}", u.name));
    Ok(Json(u))
}

/// 끝난 업그레이드를 지운다. 끝나지 않았으면 409 `upgrade_running`.
#[utoipa::path(delete, path = "/cluster-upgrades/{key}", tag = "cluster",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_upgrade(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<StatusCode, ApiError> {
    let u = lookup::<ClusterUpgradeSpec>(&state.cluster, &key)?;
    if !u.status.state.is_finished() {
        return Err(ApiError::conflict(
            "upgrade_running",
            format!(
                "cluster upgrade {:?} has not finished; abort it first",
                u.name
            ),
        ));
    }
    match state
        .cluster
        .delete::<ClusterUpgradeSpec>(u.id, Some(u.revision))
        .await
    {
        Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
        Err(e) => return Err(e.into()),
    }
    audit.detail(format!("cluster-upgrade delete {}", u.name));
    Ok(StatusCode::NO_CONTENT)
}
