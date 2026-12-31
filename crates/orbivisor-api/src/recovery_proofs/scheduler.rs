//! 복구 증명 실행기(계획 202 설계 §3.2): 리더가 틱마다 일정마다 순수 상태 기계 [`plan`]이 정한 할 일을 한다. 기록을 먼저
//! 저장하지 못하고 리더가 바뀌어도, 만든 복구 시험은 라벨로, 만든 보고서는 이름으로 찾아 이어 간다.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::backup::{Backup, BackupSpec};
use orbivisor_types::node::RECOVERY_PROOF;
use orbivisor_types::recovery_check::{ERR_BUSY, RecoveryCheck, RecoveryCheckSpec};
use orbivisor_types::recovery_proof::report::{
    KEEP_REPORTS, RecoveryReport, RecoveryReportSpec, ReportBody,
};
use orbivisor_types::recovery_proof::{
    ProofAction, ProofObservation, ProofOutcome, ProofResult, RECOVERY_PROOF_LABEL, RecoveryProof,
    RecoveryProofSpec, choose, overdue, plan,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::StoragePoolSpec;
use orbivisor_types::vm::VmSpec;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::reports_of;
use crate::audit::system_entry;
use crate::backups::now;
use crate::cluster::{cluster_info, missing_feature};
use crate::error::ApiError;
use crate::recovery_checks::{CreateRecoveryCheck, start_check};
use crate::state::AppState;

/// 한 틱에 일정 하나로 하는 걸음 수의 한도
const STEPS_PER_TICK: usize = 8;
/// 시험 VM을 복원한 뒤에도 풀에 남길 몫(퍼센트)
const POOL_SPARE: u64 = 10;

#[derive(Debug, Clone)]
pub struct RecoveryProofSchedulerConfig {
    pub tick: Duration,
}

impl Default for RecoveryProofSchedulerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(10),
        }
    }
}

/// 복구 증명 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct RecoveryProofScheduler {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl RecoveryProofScheduler {
    pub fn spawn(state: Arc<AppState>, config: RecoveryProofSchedulerConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, config, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    state: Arc<AppState>,
    config: RecoveryProofSchedulerConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        // 선거 중에는 기록이 오래 걸릴 수 있으므로 종료 요청과 겨룬다.
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(tick(&state)) => {}
        }
    }
}

async fn tick(state: &Arc<AppState>) {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        return;
    }
    // 새 리더는 이전 커밋을 아직 적용하지 않았을 수 있으므로 장벽 뒤에 목록을 읽는다.
    if cluster.read_barrier().await.is_err() {
        return;
    }
    // 복구 보류(계획 143-3) 중에는 예약 작업을 하지 않는다.
    if crate::restore_hold::active(cluster) {
        return;
    }
    if !missing_feature(cluster, RECOVERY_PROOF).is_ok_and(|old| old.is_empty()) {
        return;
    }
    let Ok((_, proofs)) = cluster.list::<RecoveryProofSpec>() else {
        return;
    };
    for proof in &proofs {
        if let Err(e) = Box::pin(advance(state, proof.clone())).await {
            tracing::warn!(proof = %proof.name, error = %e.message, "recovery proof step failed");
        }
    }
    if let Err(e) = prune(cluster, &proofs).await {
        tracing::warn!(error = %e, "cannot delete old recovery reports");
    }
}

/// 일정 하나를 할 일이 없을 때까지, 한도 안에서 나아가게 한다.
async fn advance(state: &Arc<AppState>, mut proof: RecoveryProof) -> Result<(), ApiError> {
    for _ in 0..STEPS_PER_TICK {
        let obs = observe(&state.cluster, &proof)?;
        let action = plan(&proof, &obs);
        let mut next = proof.status.clone();
        match action {
            ProofAction::Wait => return Ok(()),
            ProofAction::Schedule(at) => next.next_run = at,
            ProofAction::Begin => {
                let vms = state.cluster.list::<VmSpec>()?.1;
                let backups = state.cluster.list::<BackupSpec>()?.1;
                let ids: HashSet<Uuid> = vms.iter().map(|vm| vm.id).collect();
                next.forget(|id| ids.contains(&id));
                next.begin(choose(&proof, &vms, &backups, obs.now), obs.now);
            }
            ProofAction::Check { index } => match Box::pin(check(state, &proof, index)).await? {
                Started::Check(id) => {
                    if let Some(item) = next.run.as_mut().and_then(|r| r.items.get_mut(index)) {
                        item.check = Some(id);
                    }
                }
                Started::Not(outcome) => next.record(index, outcome),
                Started::Later => return Ok(()),
            },
            ProofAction::Record { index, outcome } => next.record(index, outcome),
            ProofAction::Finish => {
                next.last_report = Some(Box::pin(report(state, &proof)).await?);
                next.runs = next.run.take().map_or(next.runs, |r| r.number);
            }
        }
        match state
            .cluster
            .update_status_checked::<RecoveryProofSpec>(proof.id, proof.revision, &next)
            .await
        {
            Ok(revision) => {
                proof.status = next;
                proof.revision = revision;
            }
            // 그사이 사람이 고쳤으면 이번 걸음을 버린다. 다음 틱에 기록에서 다시 한다.
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn observe(cluster: &Cluster, proof: &RecoveryProof) -> Result<ProofObservation, ClusterError> {
    let mut obs = ProofObservation {
        now: now(),
        ..Default::default()
    };
    if let Some(run) = &proof.status.run {
        let checks = cluster.list::<RecoveryCheckSpec>()?.1;
        let mine: HashSet<Uuid> = run.items.iter().filter_map(|i| i.check).collect();
        obs.busy = checks.iter().any(|c| c.status.state.is_active());
        obs.checks = (checks.into_iter())
            .filter(|c| mine.contains(&c.id))
            .map(|c| (c.id, c))
            .collect();
    }
    Ok(obs)
}

enum Started {
    Check(Uuid),
    /// 만들 수 없어 이 결과로 정한다.
    Not(ProofOutcome),
    /// 다음 틱에 다시
    Later,
}

/// 회차의 `index`번째 VM의 복구 시험을 만든다.
async fn check(
    state: &Arc<AppState>,
    proof: &RecoveryProof,
    index: usize,
) -> Result<Started, ApiError> {
    let failed =
        |why: String| Started::Not(ProofOutcome::unchecked(ProofResult::Failed, now(), why));
    let Some(run) = &proof.status.run else {
        return Ok(Started::Later);
    };
    let Some(point) = run.items.get(index).and_then(|i| i.point.as_ref()) else {
        return Ok(failed("no backup was chosen".into()));
    };
    let label = proof.label(run.number);
    // 만들고 기록을 저장하기 전에 리더가 바뀌었으면 그 시험이 있다.
    let made = |c: &RecoveryCheck| {
        c.labels.get(RECOVERY_PROOF_LABEL) == Some(&label) && c.spec.backups.contains(&point.backup)
    };
    let checks = state.cluster.list::<RecoveryCheckSpec>()?.1;
    if let Some(c) = checks.iter().find(|c| made(c)) {
        return Ok(Started::Check(c.id));
    }
    let Some(backup) = state.cluster.get::<BackupSpec>(point.backup)? else {
        return Ok(failed(format!(
            "backup {} was deleted before it was tested",
            point.name
        )));
    };
    let Some(wait) = proof.spec.wait_for(&backup) else {
        return Ok(failed(
            "the VM has no guest agent channel, so only running can be checked".into(),
        ));
    };
    if let Some(why) = no_room(&state.cluster, &proof.spec.pool, &backup)? {
        return Ok(Started::Not(ProofOutcome::unchecked(
            ProofResult::Skipped,
            now(),
            why,
        )));
    }
    let req = CreateRecoveryCheck {
        pool: proof.spec.pool.clone(),
        networks: proof.spec.networks.clone(),
        wait: Some(wait),
        timeout_secs: Some(proof.spec.timeout_secs),
        settle_secs: Some(proof.spec.settle_secs),
        ..Default::default()
    };
    let labels = [(RECOVERY_PROOF_LABEL.to_string(), label.clone())].into();
    match Box::pin(start_check(state, vec![backup], &req, labels)).await {
        Ok(check) => Ok(Started::Check(check.id)),
        Err(e) if e.code == ERR_BUSY => Ok(Started::Later),
        Err(e) if e.status.is_client_error() => Ok(failed(e.message)),
        Err(e) => Err(e),
    }
}

/// 시험 VM을 복원하면 풀이 거의 차는지. 크기를 모르는 풀은 복원이 판단한다.
fn no_room(cluster: &Cluster, pool: &str, backup: &Backup) -> Result<Option<String>, ClusterError> {
    let status = cluster
        .get_by_name::<StoragePoolSpec>(pool)?
        .map(|p| p.status);
    let Some((total, free)) = status.and_then(|s| Some((s.total_bytes?, s.available_bytes?)))
    else {
        return Ok(None);
    };
    let needs: u64 = backup.status.disks.iter().map(|d| d.stored_bytes).sum();
    let left = free.saturating_sub(needs);
    Ok((left < total / 100 * POOL_SPARE).then(|| {
        format!(
            "storage pool {pool} has {} MiB free; a test needs {} MiB and must leave {POOL_SPARE}% of the pool free",
            free >> 20,
            needs >> 20
        )
    }))
}

/// 보고서의 이름. 일정 이름은 다시 쓸 수 있으므로 id로 짓는다.
fn report_name(proof: Uuid, number: u64) -> String {
    format!("{}-{number}", proof.simple())
}

/// 회차의 보고서를 만들어 서명하고 저장한다 → 본문의 SHA-256. 이미 만든 회차면 그것을 쓴다.
async fn report(state: &Arc<AppState>, proof: &RecoveryProof) -> Result<String, ApiError> {
    let cluster = &state.cluster;
    let Some(run) = &proof.status.run else {
        return Err(ApiError::internal("no run to report"));
    };
    let name = report_name(proof.id, run.number);
    if let Some(made) = cluster.get_by_name::<RecoveryReportSpec>(&name)? {
        let hash = made.spec.signed.hash();
        return hash.ok_or_else(|| ApiError::internal("the stored report cannot be read"));
    }
    let signer = (state.node_signer.as_ref())
        .ok_or_else(|| ApiError::internal("this node cannot sign with its key"))?;
    let info = cluster_info(state)?;
    let vms = cluster.list::<VmSpec>()?.1;
    let at = now();
    let body = ReportBody {
        schema: ReportBody::SCHEMA,
        cluster_id: orbivisor_peer::pki::cluster_identity(&info.spec)
            .map_err(ApiError::internal)?,
        cluster: info.shown_name().to_string(),
        version: orbivisor_types::version::BUILD.to_string(),
        proof: proof.id,
        proof_name: proof.name.clone(),
        number: run.number,
        previous: proof.status.last_report.clone(),
        started_at: run.started_at,
        finished_at: at,
        level: proof.spec.level,
        max_age_days: proof.spec.max_age_days,
        target_rto_secs: proof.spec.target_rto_secs,
        covered: vms.iter().filter(|vm| proof.covers(vm)).count() as u32,
        items: run.items.clone(),
        overdue: (overdue(proof, &vms, at).iter())
            .map(|vm| vm.name.clone())
            .collect(),
    };
    let (signed, hash) = body
        .sign(signer, &info.spec.ca_cert_pem)
        .map_err(ApiError::internal)?;
    let spec = RecoveryReportSpec {
        proof: proof.id,
        number: run.number,
        finished_at: at,
        proven: body.count(ProofResult::Proven),
        failed: body.count(ProofResult::Failed),
        no_point: body.count(ProofResult::NoPoint),
        skipped: body.count(ProofResult::Skipped),
        signed,
    };
    let detail = format!(
        "report {} of recovery proof {}: {} proven, {} failed, {} without a backup, {} skipped; sha256 {hash}",
        run.number, proof.name, spec.proven, spec.failed, spec.no_point, spec.skipped
    );
    let report: RecoveryReport = Resource::new(name, spec);
    cluster.create(&report).await?;
    // 감사 기록의 사슬에 해시를 남겨, 뒤에 보고서를 바꿔치기하면 드러나게 한다.
    let target = AuditTarget {
        kind: "recovery-proofs".into(),
        key: proof.name.clone(),
    };
    state
        .audit
        .record(system_entry("recovery-proof.report", target, detail));
    Ok(hash)
}

/// 일정마다 [`KEEP_REPORTS`]개를 넘는 옛 보고서와 지운 일정의 보고서를 지운다.
async fn prune(cluster: &Cluster, proofs: &[RecoveryProof]) -> Result<(), ClusterError> {
    let mut old: Vec<RecoveryReport> = Vec::new();
    for proof in proofs {
        old.extend(
            reports_of(cluster, proof.id)?
                .into_iter()
                .skip(KEEP_REPORTS),
        );
    }
    let alive: HashSet<Uuid> = proofs.iter().map(|p| p.id).collect();
    let all = cluster.list::<RecoveryReportSpec>()?.1;
    old.extend(all.into_iter().filter(|r| !alive.contains(&r.spec.proof)));
    for report in old {
        cluster
            .delete::<RecoveryReportSpec>(report.id, None)
            .await?;
    }
    Ok(())
}
