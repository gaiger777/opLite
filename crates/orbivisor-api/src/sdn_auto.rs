//! SDN 자동 관리자(계획 92 §5): 리더에서만 `SdnSpec.auto`대로 첫 중앙을 세우고, 들어오는(아직 chassis가 아닌) 노드에
//! chassis를 깔고, 중앙을 홀수로 늘리고 오래 꺼진 중앙을 바꾼다. 무엇을 할지는 순수 판단
//! [`orbivisor_types::sdn::auto::plan`]이 Raft만 보고 정하고, 일은 API 처리기와 같은 몸([`crate::sdn_ops`])으로 한다 — 검사·409·
//! `pending` 잡기가 한 곳이다. 노드마다의 시도·물러서기는 `SdnStatus.auto`(Raft)에 있어 리더가 바뀌어도 이어 가고, "꺼진 지
//! 얼마"만 리더 메모리다(리더가 바뀌면 다시 센다 — 늦게 바꾸는 쪽이라 안전).
//!
//! 2초마다 클러스터 revision이 바뀌었으면, 아니어도 30초마다 한 번 본다. 만든 Task는 백업 일정처럼 사람 없이 생기고(요청자
//! 레이블 없음), 감사 로그에는 자리 옮기기(`placement.move`)처럼 시스템 항목 `sdn.auto`(설명 `sdn auto: …`)로 남긴다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::alert::AlertRuleSpec;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::auto::{
    AutoAction, AutoInputs, AutoNodeState, AutoRole, Outcome, backoff, node_shape, plan,
    record_outcome,
};
use orbivisor_types::sdn::{SDN_NAME, Sdn, SdnPhase, SdnSpec};
use orbivisor_types::task::{Task, TaskSpec, TaskState};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct SdnAutoKeeperConfig {
    /// 바뀜을 몰아 받는 간격(이 간격마다 revision이 바뀌었으면 다시 본다)
    pub tick: Duration,
    /// 바뀜이 없어도 다시 보는 간격(물러서기 시각·꺼진 지 얼마)
    pub full: Duration,
}

impl Default for SdnAutoKeeperConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(2),
            full: Duration::from_secs(30),
        }
    }
}

/// SDN 자동 관리 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct SdnAutoKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl SdnAutoKeeper {
    pub fn spawn(state: Arc<AppState>, config: SdnAutoKeeperConfig) -> Self {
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
    config: SdnAutoKeeperConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut keeper = SdnAutoTicker::new(state.clone());
    // (마지막으로 본 revision, 그때)
    let mut last: Option<(u64, tokio::time::Instant)> = None;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let cluster = &state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            last = None;
            keeper.offline_since.clear();
            continue;
        }
        let revision = cluster.revision();
        if last.is_some_and(|(r, at)| r == revision && at.elapsed() < config.full) {
            continue;
        }
        if last.is_none() && cluster.read_barrier().await.is_err() {
            // 새 리더는 앞 커밋을 다 적용한 뒤에 본다.
            continue;
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(keeper.tick_once(crate::auth::unix_now())) => {
                last = Some((state.cluster.revision(), tokio::time::Instant::now()));
            }
        }
    }
}

/// 끝난 Task의 실패: (오류, 원인 코드)
type Failure = (String, Option<String>);

/// 한 틱의 일(시험이 시계를 주고 직접 부른다)
pub struct SdnAutoTicker {
    state: Arc<AppState>,
    /// 꺼진 노드를 처음 본 때(유닉스 초)
    offline_since: BTreeMap<Uuid, u64>,
}

impl SdnAutoTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            state,
            offline_since: BTreeMap::new(),
        }
    }

    fn cluster(&self) -> &Cluster {
        &self.state.cluster
    }

    /// 리더면 한 번 본다: 끝난 Task를 기록하고, 판단대로 일을 하고, 대기 까닭·마지막 일을 쓰고, 자동으로 처음 준비된 SDN에
    /// SDN 경보 묶음을 깐다. 리더가 아니거나 자동 관리가 없으면 아무것도 하지 않는다. 무엇이든 했으면 참
    pub async fn tick_once(&mut self, now: u64) -> bool {
        let cluster = self.cluster();
        if cluster.members().leader != Some(cluster.id()) {
            self.offline_since.clear();
            return false;
        }
        let Ok(Some(sdn)) = cluster.get_by_name::<SdnSpec>(SDN_NAME) else {
            return false;
        };
        if sdn.spec.auto.is_none() {
            return false;
        }
        let Ok((_, nodes)) = cluster.list::<NodeSpec>() else {
            return false;
        };
        let Ok((_, tasks)) = cluster.list::<TaskSpec>() else {
            return false;
        };
        // 꺼진 지 얼마
        let ids: BTreeSet<Uuid> = nodes.iter().map(|n| n.id).collect();
        self.offline_since.retain(|id, _| ids.contains(id));
        for n in &nodes {
            if n.status.online {
                self.offline_since.remove(&n.id);
            } else {
                self.offline_since.entry(n.id).or_insert(now);
            }
        }
        let mut did = self.record_finished(&sdn, &nodes, &tasks, now).await;
        #[cfg_attr(not(any(test, feature = "sdn-multinode-it")), allow(unused_mut))]
        let Ok(Some(mut sdn)) = self.cluster().get_by_name::<SdnSpec>(SDN_NAME) else {
            return did;
        };
        #[cfg(any(test, feature = "sdn-multinode-it"))]
        test_replace_after(&mut sdn);
        let unfinished: Vec<Task> = tasks
            .into_iter()
            .filter(|t| t.spec.op.is_sdn() && !t.status.state.is_finished())
            .collect();
        let voters: BTreeSet<Uuid> = self
            .cluster()
            .members()
            .voters
            .keys()
            .map(|n| n.0)
            .collect();
        let decided = plan(&AutoInputs {
            sdn: &sdn,
            nodes: &nodes,
            unfinished_sdn_tasks: &unfinished,
            voters: &voters,
            now,
            offline_since: &self.offline_since,
        });
        let name = |id: Uuid| {
            nodes
                .iter()
                .find(|n| n.id == id)
                .map_or_else(|| id.to_string(), |n| n.name.clone())
        };
        let attempt = |id: Uuid| {
            sdn.status
                .auto
                .as_ref()
                .and_then(|a| a.nodes.get(&id))
                .map_or(1, |r| r.attempts + 1)
        };
        let mut last_action: Option<String> = None;
        for action in decided.actions {
            did = true;
            match action {
                AutoAction::Record { node, state } => {
                    self.write(|a| match &state {
                        Some(s) => a.nodes.insert(node, s.clone()).as_ref() != Some(s),
                        None => a.nodes.remove(&node).is_some(),
                    })
                    .await;
                }
                AutoAction::Init { node } => {
                    let what = format!(
                        "setting up OVN on {} (attempt {})",
                        name(node),
                        attempt(node)
                    );
                    let mut note = String::new();
                    let r = crate::sdn_ops::init(&self.state, &node.to_string(), None, &mut |d| {
                        note = d
                    })
                    .await
                    .map(|t| vec![t]);
                    last_action = self
                        .started(r, node, AutoRole::Init, &what, &note, now)
                        .await
                        .or(last_action);
                }
                AutoAction::InstallChassis { node } => {
                    let what = format!(
                        "installing chassis on {} (attempt {})",
                        name(node),
                        attempt(node)
                    );
                    let mut note = String::new();
                    let r = crate::sdn_ops::install_chassis(
                        &self.state,
                        &[node.to_string()],
                        false,
                        &mut |d| note = d,
                    )
                    .await
                    .map(|(t, _)| t);
                    last_action = self
                        .started(r, node, AutoRole::Chassis, &what, &note, now)
                        .await
                        .or(last_action);
                }
                AutoAction::AddCentral { node } => {
                    let what = format!("adding central {} (attempt {})", name(node), attempt(node));
                    let mut note = String::new();
                    let r = crate::sdn_ops::add_central(&self.state, &node.to_string(), &mut |d| {
                        note = d
                    })
                    .await
                    .map(|(t, _)| vec![t]);
                    last_action = self
                        .started(r, node, AutoRole::Central, &what, &note, now)
                        .await
                        .or(last_action);
                }
                AutoAction::RebuildCentral { node } => {
                    let what = format!(
                        "rebuilding the OVN central on {} (attempt {})",
                        name(node),
                        attempt(node)
                    );
                    let mut note = String::new();
                    let r =
                        crate::sdn_ops::rebuild_central(&self.state, &node.to_string(), &mut |d| {
                            note = d
                        })
                        .await
                        .map(|t| vec![t]);
                    last_action = self
                        .started(r, node, AutoRole::Central, &what, &note, now)
                        .await
                        .or(last_action);
                }
                AutoAction::RemoveCentral { node } => {
                    let mut note = String::new();
                    match crate::sdn_ops::remove_central(&self.state, &node.to_string(), &mut |d| {
                        note = d
                    })
                    .await
                    {
                        Ok(_) => {
                            self.audit(&note);
                            last_action = Some(format!("removing central {}", name(node)));
                        }
                        Err(e) => tracing::info!(node = %name(node), error = %e.message,
                            "SDN automatic management cannot remove an OVN central yet"),
                    }
                }
            }
        }
        // 대기 까닭·마지막 일(바뀔 때만)
        let waiting = decided.waiting;
        self.write(|a| {
            let mut changed = a.waiting != waiting;
            a.waiting = waiting.clone();
            if let Some(l) = &last_action
                && a.last_action.as_ref() != Some(l)
            {
                a.last_action = Some(l.clone());
                changed = true;
            }
            changed
        })
        .await;
        did |= self.install_sdn_rules(&sdn).await;
        did
    }

    /// 기록이 기다리는 Task가 끝났으면(또는 없어졌으면) 그 결과를 적는다. Task 끝(`tasks::sdn::finished`)이 먼저 적었으면
    /// 기록이 이미 그 Task를 기다리지 않으므로 아무것도 하지 않는다(노드가 꺼져 정리 작업이 끝낸 Task 따위를 받는다).
    async fn record_finished(&self, sdn: &Sdn, nodes: &[Node], tasks: &[Task], now: u64) -> bool {
        let Some(state) = &sdn.status.auto else {
            return false;
        };
        // (Task, 실패면 (오류, 코드), 노드 모양)
        let mut done: Vec<(Uuid, Option<Failure>, Option<String>)> = Vec::new();
        for (node, r) in &state.nodes {
            let Some(id) = r.task else { continue };
            let shape = nodes.iter().find(|n| n.id == *node).map(node_shape);
            match tasks.iter().find(|t| t.id == id) {
                Some(t) if !t.status.state.is_finished() => {}
                Some(t) if t.status.state == TaskState::Succeeded => done.push((id, None, shape)),
                Some(t) => done.push((
                    id,
                    Some((
                        t.status
                            .error
                            .clone()
                            .unwrap_or_else(|| "the task failed".into()),
                        t.status.failure.as_ref().map(|f| f.code.clone()),
                    )),
                    shape,
                )),
                None => done.push((id, Some((format!("task {id} is gone"), None)), shape)),
            }
        }
        if done.is_empty() {
            return false;
        }
        self.write(|a| {
            let mut changed = false;
            for (task, failure, shape) in &done {
                let outcome = match failure {
                    None => Outcome::Succeeded,
                    Some((error, code)) => Outcome::Failed {
                        error,
                        code: code.as_deref(),
                        shape: shape.clone(),
                    },
                };
                changed |= record_outcome(a, *task, outcome, now).is_some();
            }
            changed
        })
        .await;
        true
    }

    /// 만든 Task를 노드 기록에 적고(마지막 일을 돌려준다) 감사 항목을 남긴다. 만들지 못했으면(409·400 — 그사이 바뀐 상태)
    /// 까닭을 적고 첫 물러서기만큼 기다린다(시도 수는 세지 않는다 — Task가 실패한 것이 아니다).
    async fn started(
        &self,
        result: Result<Vec<Task>, crate::error::ApiError>,
        node: Uuid,
        role: AutoRole,
        what: &str,
        note: &str,
        now: u64,
    ) -> Option<String> {
        match result {
            Ok(tasks) => {
                let id = tasks.first()?.id;
                self.write(|a| {
                    let next = AutoNodeState::started(a.nodes.get(&node), role, id);
                    a.nodes.insert(node, next);
                    true
                })
                .await;
                self.audit(note);
                Some(what.to_string())
            }
            Err(e) => {
                tracing::info!(error = %e.message, "SDN automatic management could not start: {what}");
                let message = e.message.clone();
                self.write(|a| {
                    let r = a.nodes.entry(node).or_insert_with(|| AutoNodeState {
                        role,
                        task: None,
                        attempts: 0,
                        last_error: None,
                        last_code: None,
                        next_at: None,
                        blocked: false,
                        blocked_on: None,
                    });
                    r.role = role;
                    r.last_error = Some(message.clone());
                    r.next_at = Some(now + backoff(r.attempts.max(1)));
                    true
                })
                .await;
                None
            }
        }
    }

    fn audit(&self, note: &str) {
        if note.is_empty() {
            return;
        }
        let target = AuditTarget {
            kind: "sdn".into(),
            key: SDN_NAME.into(),
        };
        self.state.audit.record(system_entry(
            "sdn.auto",
            target,
            format!("sdn auto: {note}"),
        ));
    }

    /// `SdnStatus.auto`를 `change`로 바꾼다(없으면 만들어 넘긴다, 거짓이면 쓰지 않음).
    async fn write(&self, mut change: impl FnMut(&mut orbivisor_types::sdn::SdnAutoState) -> bool) {
        let result = crate::tasks::sdn::update_sdn(self.cluster(), |s| {
            let mut a = s.auto.clone().unwrap_or_default();
            if !change(&mut a) {
                return false;
            }
            s.auto = Some(a);
            true
        })
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, "cannot record SDN automatic management");
        }
    }

    /// 자동 관리로 SDN이 준비되면 SDN 경보 묶음(계획 67 "SDN 경보 켜기" 열, 대상 없음)을 한 번 깐다. 같은 이름의 규칙은 둔다.
    /// 기본 안전 규칙이 같은 조건을 맡으면([`orbivisor_types::alert::sdn::COVERED_BY_DEFAULT`]) 그 규칙은 깔지 않는다.
    /// 손으로 세운 SDN에 자동 관리를 켜면 켜는 쪽이 표지를 미리 세운다(계획 92-3 — 지금처럼 버튼).
    async fn install_sdn_rules(&self, sdn: &Sdn) -> bool {
        let installed = sdn
            .status
            .auto
            .as_ref()
            .is_some_and(|a| a.sdn_rules_installed);
        if installed || sdn.status.phase != SdnPhase::Ready || sdn.status.centrals.is_empty() {
            return false;
        }
        use orbivisor_types::alert::sdn::{COVERED_BY_DEFAULT, default_rules};
        let lb_metrics =
            crate::cluster::require_feature(self.cluster(), orbivisor_types::node::LB_METRICS)
                .is_ok();
        let lb_tls =
            crate::cluster::require_feature(self.cluster(), orbivisor_types::node::LB_TLS).is_ok();
        let lb_proxy =
            crate::cluster::require_feature(self.cluster(), orbivisor_types::node::LB_PROXY)
                .is_ok();
        for (name, spec) in default_rules(&[]) {
            // 섞인 버전에서는 옛 노드가 모르는 조건을 깔지 않는다(나중에 "SDN 경보 켜기"로 더한다).
            if (spec.condition.is_lb_metrics() && !lb_metrics)
                || (spec.condition.is_lb_tls() && !lb_tls)
                || (spec.condition.is_lb_proxy() && !lb_proxy)
            {
                continue;
            }
            // 같은 이름, 또는 같은 조건을 맡는 기본 안전 규칙이 있으면 둔다.
            let covering = COVERED_BY_DEFAULT
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, d)| *d);
            let mut present = false;
            for n in std::iter::once(name).chain(covering) {
                match self.cluster().get_by_name::<AlertRuleSpec>(n) {
                    Ok(found) => present |= found.is_some(),
                    Err(_) => return false,
                }
            }
            if present {
                continue;
            }
            let rule = Resource::new(name, spec);
            match self.cluster().create(&rule).await {
                Ok(_) | Err(ClusterError::Rejected(Rejection::NameTaken { .. })) => {}
                Err(e) => {
                    tracing::debug!(rule = name, error = %e, "cannot add an SDN alert rule");
                    return false;
                }
            }
        }
        self.write(|a| {
            let changed = !a.sdn_rules_installed;
            a.sdn_rules_installed = true;
            changed
        })
        .await;
        tracing::info!("installed the SDN alert rules (SDN set up automatically)");
        true
    }
}

/// 시험 전용(계획 92-5 `sdn-multinode-it`): `ORBIVISOR_TEST_SDN_REPLACE_AFTER_SECS`가 있으면 판단에서만 꺼진 중앙을 바꾸기까지의
/// 시간을 그 값으로 본다(검사 하한 300초 아래도 — Raft의 spec은 그대로). 배포 빌드에는 없다.
#[cfg(any(test, feature = "sdn-multinode-it"))]
fn test_replace_after(sdn: &mut Sdn) {
    let secs = std::env::var("ORBIVISOR_TEST_SDN_REPLACE_AFTER_SECS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok());
    if let (Some(secs), Some(auto)) = (secs, sdn.spec.auto.as_mut()) {
        auto.replace_after_secs = secs;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn zone_label_matches_the_cluster() {
        assert_eq!(
            orbivisor_types::sdn::auto::ZONE_LABEL,
            orbivisor_cluster::ZONE_LABEL
        );
    }
}
