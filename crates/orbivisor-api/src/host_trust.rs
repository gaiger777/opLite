//! 호스트 신뢰(계획 105 §3.3–3.5): 리더 루프와 API.
//!
//! - 리더([`HostTrustKeeper`]·한 틱은 [`HostTrustTicker`]): 설정 `host_trust.mode`가 off가 아니고 위트니스 아닌 모든 노드가
//!   기능 `host-trust`를 알리는 동안, 노드마다 10분에 한 번 `NodeTrust.status.challenge`(32바이트 난수)를 쓰고(없으면
//!   `NodeTrust`를 만든다) 노드가 `NodeStatus.attestation`으로 답한 quote를 [`attest::verify`]로 판정한다([`evaluate`]).
//!   상태는 판정·까닭·바뀐 PCR·검증한 quote 시각이 바뀔 때와 challenge를 쓸 때만 쓴다.
//! - TPM 신원(계획 168): quote에 실린 신원으로 노드마다 한 번 AK가 EK와 같은 TPM에 있음을 증명받는다([`prove`]). 승인은 증명된
//!   키만 받고, 이미 승인한 노드가 [`TrustTiming::proof_grace_ms`] 안에 증명하지 못하면 `untrusted`다.
//! - API: `GET /nodes/{key}/trust`(판정과 PCR 비교 표), `GET /node-trust`(볼 수 있는 노드 모두 — 목록 화면·CLI `TRUST` 열),
//!   `POST /nodes/{key}/trust/approve`(루트 `cluster.admin`, 이름 확인), `DELETE /nodes/{key}/trust/approve`(승인 취소).
//! - 실행 파일 감시(계획 170): 노드가 `NodeStatus.exec_watch`로 알린 모르는 파일을 `POST /nodes/{key}/trust/files`로 승인하고
//!   `DELETE /nodes/{key}/trust/files/{sha256}`로 거둔다(루트 `cluster.admin`).
//! - 강제(`enforce`)는 스케줄러의 [`crate::scheduler::Inventory`]가 신뢰되지 않은 노드를 거른다([`untrusted_nodes`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::attest;
use orbivisor_types::folder::FolderSpec;
use orbivisor_types::host_trust::{
    ApprovedFile, Challenge, Credential, ExecLogCheck, HostTrustMode, HostTrustSettings, KeyProof,
    MAX_APPROVED_FILES, MAX_UNKNOWN_FILES, MAX_UNKNOWN_FOLDERS, NodeExecWatch, NodeTrust,
    NodeTrustSpec, NodeTrustStatus, TrustApproval, TrustFolders, TrustVerdict, UnknownFile,
};
use orbivisor_types::node::{
    EXEC_WATCH, HOST_TRUST, Node, NodeSpec, TPM_IDENTITY, TRUST_PLACEMENT, all_have,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::tpm_identity::{self, CheckedIdentity, check_identity};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use orbivisor_types::{ima, rpm_header};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use rustls_pki_types::CertificateDer;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;
use crate::tpm_cert;

/// 판정의 시간 문턱(유닉스 ms). 시험이 줄여 쓴다.
#[derive(Debug, Clone, Copy)]
pub struct TrustTiming {
    /// 노드마다 새 challenge를 쓰는 간격(10분)
    pub challenge_every_ms: i64,
    /// challenge 뒤 노드의 답을 기다리는 시간(2분) — 그동안은 앞 판정을 그대로 둔다.
    pub answer_wait_ms: i64,
    /// 답이 없어도 `trusted`를 두는 시간(마지막 판정부터 15분 — 노드 재시작·느린 TPM)
    pub trusted_grace_ms: i64,
    /// 승인한 노드가 키를 증명해야 하는 시간(24시간 — 계획 168 앞에 승인한 노드가 롤링 업그레이드를 마칠 때까지)
    pub proof_grace_ms: i64,
}

impl Default for TrustTiming {
    fn default() -> Self {
        Self {
            challenge_every_ms: 10 * 60_000,
            answer_wait_ms: 2 * 60_000,
            trusted_grace_ms: 15 * 60_000,
            proof_grace_ms: 24 * 60 * 60_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HostTrustKeeperConfig {
    /// 리더가 판정을 다시 보는 간격
    pub tick: Duration,
    pub timing: TrustTiming,
}

impl Default for HostTrustKeeperConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(15),
            timing: TrustTiming::default(),
        }
    }
}

/// 호스트 신뢰 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct HostTrustKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    /// 실행 기록 확인(계획 170-2). quote를 기다리는 일이 판정을 늦추지 않게 따로 돈다.
    exec_log: JoinHandle<()>,
}

impl HostTrustKeeper {
    pub fn spawn(state: Arc<AppState>, config: HostTrustKeeperConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            exec_log: tokio::spawn(crate::exec_log::run(state.clone(), config.tick)),
            task: tokio::spawn(run(state, config, rx)),
        }
    }

    pub async fn shutdown(self) {
        self.exec_log.abort();
        let _ = self.exec_log.await;
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    state: Arc<AppState>,
    config: HostTrustKeeperConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let ticker = HostTrustTicker {
        timing: config.timing,
        ..HostTrustTicker::new(state.clone())
    };
    let mut leading = false;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let cluster = &state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            leading = false;
            continue;
        }
        // 새 리더는 앞 커밋을 다 적용한 뒤에 본다.
        if !leading {
            if cluster.read_barrier().await.is_err() {
                continue;
            }
            leading = true;
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(ticker.tick_once()) => {}
        }
    }
}

/// 한 틱의 일(시험이 직접 부른다)
pub struct HostTrustTicker {
    state: Arc<AppState>,
    pub timing: TrustTiming,
    /// 신뢰를 잃은 노드에서 옮기는 중이거나 옮길 곳을 찾지 못한 VM(계획 205)
    holds: tokio::sync::Mutex<crate::trust_placement::Holds>,
}

impl HostTrustTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            state,
            timing: TrustTiming::default(),
            holds: Default::default(),
        }
    }

    /// 지금 시각으로 [`Self::tick_at`]
    pub async fn tick_once(&self) -> bool {
        self.tick_at(now_ms()).await
    }

    /// 리더면 노드마다 challenge를 내고 판정해 바뀐 `NodeTrust`만 쓴다. 쓴 것이 있으면 참. 리더가 아니거나, 모드가
    /// off거나, 기능을 모르는 노드가 있거나, 읽지 못하면 아무것도 하지 않는다.
    pub async fn tick_at(&self, now: i64) -> bool {
        let cluster = &self.state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            return false;
        }
        let Ok(settings) = crate::settings::current(cluster) else {
            return false;
        };
        let policy = settings.spec.host_trust();
        if policy.mode == HostTrustMode::Off {
            return false;
        }
        let (Ok((_, nodes)), Ok((_, trusts))) =
            (cluster.list::<NodeSpec>(), cluster.list::<NodeTrustSpec>())
        else {
            return false;
        };
        // 신뢰를 요구하는 VM(계획 205)은 읽지 못하면 이번 틱을 거른다(위반을 푼 것으로 적지 않게).
        let (Ok((_, vms)), Ok((_, folders))) =
            (cluster.list::<VmSpec>(), cluster.list::<FolderSpec>())
        else {
            return false;
        };
        let folders = TrustFolders::new(&folders);
        let nodes: Vec<&Node> = nodes.iter().filter(|n| !n.spec.witness).collect();
        if nodes.is_empty() || !nodes.iter().all(|n| advertises(n)) {
            return false;
        }
        let mut wrote = false;
        for node in nodes {
            let existing = trusts.iter().find(|t| t.id == node.id);
            let prev = existing.map(|t| t.status.clone()).unwrap_or_default();
            let mut next = prev.clone();
            if next
                .challenge
                .as_ref()
                .is_none_or(|c| now - c.issued_at >= self.timing.challenge_every_ms)
                || rebooted(&next, node)
                || reselected(&next, node, &policy.pcrs)
            {
                let Some(challenge) = new_challenge(now) else {
                    return wrote;
                };
                next.challenge = Some(challenge);
                // 비밀은 challenge마다 새로 낸다(늦은 답을 받지 않게).
                next.credential = None;
            }
            let approved = existing.and_then(|t| t.spec.approved.as_ref());
            prove(&mut next, approved, node, &policy.pcrs, now);
            next = evaluate(&next, approved, node, &policy.pcrs, now, &self.timing);
            settle(&mut next, node, now);
            next.violating = violating(&next, node, &vms, &folders, now);
            let after = next.clone();
            let result = match existing {
                None => {
                    let mut trust: NodeTrust = Resource::new(&node.name, NodeTrustSpec::default());
                    trust.id = node.id;
                    trust.status = next;
                    cluster.create(&trust).await
                }
                Some(_) if next == prev => continue,
                // 승인 API가 그사이 쓴 것을 덮지 않는다(다음 틱에 다시 본다).
                Some(t) => {
                    cluster
                        .update_status_checked::<NodeTrustSpec>(t.id, t.revision, &next)
                        .await
                }
            };
            match result {
                Ok(_) => {
                    wrote = true;
                    self.record_violations(node, &prev, &after, &vms);
                }
                Err(e) => {
                    tracing::debug!(node = %node.name, error = %e, "cannot write the node trust")
                }
            }
        }
        crate::trust_placement::move_off(&self.state, &mut *self.holds.lock().await, now).await;
        wrote
    }

    /// 위반의 시작과 끝을 감사에 남긴다(계획 205 §5).
    fn record_violations(
        &self,
        node: &Node,
        before: &NodeTrustStatus,
        after: &NodeTrustStatus,
        vms: &[Vm],
    ) {
        let name = |id: &Uuid| {
            let vm = vms.iter().find(|v| v.id == *id);
            vm.map_or_else(|| id.to_string(), |v| v.name.clone())
        };
        let write = |action: &str, id: &Uuid, why: String| {
            let target = orbivisor_types::audit::AuditTarget {
                kind: "vms".into(),
                key: name(id),
            };
            let detail = format!("node {}: {why}", node.name);
            (self.state.audit).record(crate::audit::system_entry(action, target, detail));
        };
        let why = after.doubt(None).unwrap_or_default();
        for id in after
            .violating
            .iter()
            .filter(|v| !before.violating.contains(v))
        {
            write("vm.trust_violated", id, why.clone());
        }
        for id in before
            .violating
            .iter()
            .filter(|v| !after.violating.contains(v))
        {
            write(
                "vm.trust_restored",
                id,
                "no longer on an untrusted node".into(),
            );
        }
    }
}

/// 신뢰된 노드를 요구하는데 이 노드에서 돌거나 이 노드가 켜지 않아 기다리는 VM(id 순). 노드가 위반이 아니면 비었다.
fn violating(
    status: &NodeTrustStatus,
    node: &Node,
    vms: &[Vm],
    folders: &TrustFolders,
    now: i64,
) -> Vec<Uuid> {
    if !status.violates(now) {
        return Vec::new();
    }
    let mut ids: Vec<Uuid> = vms
        .iter()
        .filter(|v| runs_on(v, node.id) || waits_on(v, node.id))
        .filter(|v| folders.requirement(&v.spec).is_some())
        .map(|v| v.id)
        .collect();
    ids.sort();
    ids
}

/// VM의 QEMU가 그 노드에서 도는지
pub(crate) fn runs_on(vm: &Vm, node: Uuid) -> bool {
    vm.status.node == Some(node) && matches!(vm.status.phase, VmPhase::Running | VmPhase::Migrating)
}

/// 켜야 하는 VM이 그 노드에 꺼져 있는지. 노드가 신뢰를 잃었으면 켜지 않고 기다린다.
pub(crate) fn waits_on(vm: &Vm, node: Uuid) -> bool {
    vm.spec.node == Some(node)
        && vm.spec.power == PowerState::Running
        && vm.status.phase == VmPhase::Stopped
}

/// 노드가 기능 `host-trust`를 알린다.
fn advertises(node: &Node) -> bool {
    node.status.features.iter().any(|f| f == HOST_TRUST)
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// 새 challenge(32바이트 난수 hex)
pub(crate) fn new_challenge(now: i64) -> Option<Challenge> {
    let mut nonce = [0u8; 32];
    SystemRandom::new().fill(&mut nonce).ok()?;
    Some(Challenge {
        nonce: attest::hex(&nonce),
        issued_at: now,
    })
}

/// 노드의 최신 quote에 실린, quote가 맞는 신원. quote가 없거나 틀리면 None, 신원이 틀리면 Err.
fn identity_of(
    status: &NodeTrustStatus,
    node: &Node,
    pcrs: &[u8],
) -> Option<Result<CheckedIdentity, String>> {
    let challenge = status.challenge.as_ref()?;
    let att = node.status.attestation.as_ref()?;
    if attest::verify(None, challenge, att, pcrs).verdict != TrustVerdict::Unapproved {
        return None;
    }
    let id = att.identity.as_ref()?;
    Some(check_identity(id, &att.ak_public))
}

/// 키 증명을 한 걸음 나아가게 한다(계획 168 §3): 증명하지 않은 (AK, EK)에 비밀을 내고, 노드가 푼 답의 sha256이 맞으면 증명을 적는다.
fn prove(
    next: &mut NodeTrustStatus,
    approved: Option<&TrustApproval>,
    node: &Node,
    pcrs: &[u8],
    now: i64,
) {
    if let Some(Ok(id)) = identity_of(next, node, pcrs) {
        let same = |ak: &str, ek: &str| ak == id.ak && ek == id.ek;
        if next.proven.as_ref().is_some_and(|p| same(&p.ak, &p.ek)) {
            next.credential = None;
        } else {
            next.proven = None;
            let issued = next.credential.as_ref().filter(|c| same(&c.ak, &c.ek));
            let answer = node.status.attestation.as_ref();
            match issued {
                Some(c) if answer.is_some_and(|a| opens(c, a.activation.as_deref())) => {
                    next.proven = Some(KeyProof {
                        ak: id.ak,
                        ek: id.ek,
                        at: now,
                    });
                    next.credential = None;
                }
                Some(_) => {}
                None => next.credential = new_credential(&id),
            }
        }
    }
    next.unproven_since = match approved {
        Some(a) if !proves(next, a) => Some(next.unproven_since.unwrap_or(now)),
        _ => None,
    };
}

/// 노드의 답(hex)이 그 비밀인지
fn opens(credential: &Credential, answer: Option<&str>) -> bool {
    answer
        .filter(|a| a.len() == 64)
        .and_then(|a| hex::decode(a).ok())
        .is_some_and(|s| attest::hex(digest(&SHA256, &s).as_ref()) == credential.secret_sha256)
}

/// EK와 AK 이름으로 새 비밀을 잠근다. 비밀은 여기서 버리고 sha256만 남긴다.
fn new_credential(id: &CheckedIdentity) -> Option<Credential> {
    let mut secret = zeroize::Zeroizing::new([0u8; 32]);
    SystemRandom::new().fill(&mut secret[..]).ok()?;
    let blob = tpm_identity::make_credential(id, &secret)
        .map_err(|e| tracing::debug!(error = %e, "cannot make a TPM credential"))
        .ok()?;
    Some(Credential {
        blob: STANDARD.encode(blob),
        secret_sha256: attest::hex(digest(&SHA256, &secret[..]).as_ref()),
        ak: id.ak.clone(),
        ek: id.ek.clone(),
    })
}

/// 승인한 키가 증명됐는지
fn proves(status: &NodeTrustStatus, approved: &TrustApproval) -> bool {
    status.proven.as_ref().is_some_and(|p| {
        ak_fingerprint(&approved.ak_public).as_ref() == Some(&p.ak)
            && approved.ek.as_ref().is_none_or(|ek| *ek == p.ek)
    })
}

/// 노드에 TPM 2.0이 없거나 quote를 만들 수 없으면 그 까닭(`unavailable`). 사실을 알리지 않은 노드는 모른다(None).
fn tpm_unavailable(node: &Node) -> Option<&'static str> {
    let security = node.status.security.as_ref()?;
    match &security.tpm {
        Some(t) if !t.present => return Some("the node has no TPM"),
        Some(t) if t.version.as_deref().is_some_and(|v| v != "2.0") => {
            return Some("the node's TPM is not a TPM 2.0");
        }
        _ => {}
    }
    (security.attest_ready == Some(false))
        .then_some("the node cannot make TPM quotes (no attestation key)")
}

/// 노드 하나의 판정(설계 §3.3). `prev`의 challenge에 노드가 답한 quote가 있으면 검증하고, 없으면 challenge 뒤
/// `answer_wait_ms` 동안은 앞 판정을 두고, 그 뒤에는 `unknown`이다 — 앞 판정이 `trusted`면 마지막 판정부터
/// `trusted_grace_ms`까지는 그대로. 판정·까닭·바뀐 PCR·quote 시각이 바뀌면 `checked_at`을 `now`로 한다.
pub(crate) fn evaluate(
    prev: &NodeTrustStatus,
    approved: Option<&TrustApproval>,
    node: &Node,
    pcrs: &[u8],
    now: i64,
    timing: &TrustTiming,
) -> NodeTrustStatus {
    let (verdict, reason, changed, last_quote_at) = if let Some(why) = tpm_unavailable(node) {
        (
            TrustVerdict::Unavailable,
            Some(why.to_string()),
            Vec::new(),
            prev.last_quote_at,
        )
    } else {
        let Some(challenge) = &prev.challenge else {
            return prev.clone();
        };
        match &node.status.attestation {
            Some(att) if att.nonce.eq_ignore_ascii_case(&challenge.nonce) => {
                let mut out = attest::verify(approved, challenge, att, pcrs);
                // 부팅의 id는 노드가 말하지만 TPM 재시작 횟수는 TPM이 서명한다. 다시 부팅하고도 앞 부팅인 척하면 여기서 드러난다. 그 뒤
                // 관리자가 다시 승인했으면 새로 센다.
                let approved_again = approved.is_some_and(|a| {
                    prev.checked_at
                        .is_some_and(|checked| a.approved_at > checked)
                });
                if out.verdict == TrustVerdict::Trusted
                    && !approved_again
                    && prev.boot_id.is_some()
                    && prev.boot_id == att.boot_id
                    && prev.reset_count.is_some()
                    && prev.reset_count != attest::reset_count(att)
                {
                    out.verdict = TrustVerdict::Untrusted;
                    out.reason =
                        Some("the TPM was reset but the node still reports the same boot".into());
                }
                let overdue = prev
                    .unproven_since
                    .is_some_and(|since| now - since >= timing.proof_grace_ms);
                if out.verdict == TrustVerdict::Trusted
                    && overdue
                    && approved.is_some_and(|a| !proves(prev, a))
                {
                    out.verdict = TrustVerdict::Untrusted;
                    out.reason = Some(match identity_of(prev, node, pcrs) {
                        Some(Err(e)) => format!("the TPM key is not proven: {e}"),
                        Some(Ok(_)) => "the TPM key is not proven: the TPM did not open the \
                                        leader's credential"
                            .into(),
                        None => "the TPM key is not proven: the node does not report its TPM \
                                 identity (upgrade it)"
                            .into(),
                    });
                }
                (out.verdict, out.reason, out.changed_pcrs, Some(att.at))
            }
            _ => {
                if now - challenge.issued_at < timing.answer_wait_ms {
                    return prev.clone();
                }
                if prev.verdict == TrustVerdict::Trusted
                    && prev
                        .checked_at
                        .is_some_and(|c| now - c < timing.trusted_grace_ms)
                {
                    return prev.clone();
                }
                (
                    TrustVerdict::Unknown,
                    Some("no quote for the latest challenge".to_string()),
                    Vec::new(),
                    prev.last_quote_at,
                )
            }
        }
    };
    let mut next = prev.clone();
    if (verdict, &reason, &changed, last_quote_at)
        != (
            prev.verdict,
            &prev.reason,
            &prev.changed_pcrs,
            prev.last_quote_at,
        )
    {
        next.verdict = verdict;
        next.reason = reason;
        next.changed_pcrs = changed;
        next.last_quote_at = last_quote_at;
        next.checked_at = Some(now);
    }
    next
}

/// 지금 신뢰되지 않은 노드(위트니스 빼고) → 까닭: 판정이 `trusted`가 아니거나, 모든 노드가 `trust-placement`를 알면 이번 부팅이 아직
/// 확인되지 않았다(계획 205). 모드가 off면 비었다.
pub(crate) fn untrusted_nodes(
    cluster: &Cluster,
    mode: HostTrustMode,
    nodes: &[Node],
) -> Result<BTreeMap<Uuid, String>, ClusterError> {
    if mode == HostTrustMode::Off {
        return Ok(BTreeMap::new());
    }
    let boots = all_have(nodes, TRUST_PLACEMENT);
    let trusts: BTreeMap<Uuid, NodeTrustStatus> = cluster
        .list::<NodeTrustSpec>()?
        .1
        .into_iter()
        .map(|t| (t.id, t.status))
        .collect();
    Ok(nodes
        .iter()
        .filter(|n| !n.spec.witness)
        .filter_map(|n| {
            let boot = n.status.boot_id.as_deref().filter(|_| boots);
            let status = trusts.get(&n.id).cloned().unwrap_or_default();
            status.doubt(boot).map(|why| (n.id, why))
        })
        .collect())
}

/// 노드가 다시 부팅했는데 지금 challenge의 답은 앞 부팅의 것인지(계획 205 §4). 그러면 10분을 기다리지 않고 새로 낸다.
fn rebooted(status: &NodeTrustStatus, node: &Node) -> bool {
    let (Some(c), Some(att)) = (&status.challenge, &node.status.attestation) else {
        return false;
    };
    node.status.boot_id.is_some()
        && att.boot_id != node.status.boot_id
        && att.nonce.eq_ignore_ascii_case(&c.nonce)
}

/// 지금 challenge의 답이 설정의 PCR 선택을 바꾸기 전의 것인지. 그러면 새로 낸다: 답을 기다리는 동안 앞 판정을 두므로, 선택을 바꿨다고
/// 모든 노드가 신뢰를 잃고 VM이 옮겨지지 않는다(계획 205).
fn reselected(status: &NodeTrustStatus, node: &Node, pcrs: &[u8]) -> bool {
    let (Some(c), Some(att)) = (&status.challenge, &node.status.attestation) else {
        return false;
    };
    let want: BTreeSet<u8> = pcrs.iter().copied().collect();
    att.nonce.eq_ignore_ascii_case(&c.nonce) && !att.pcrs.keys().eq(want.iter())
}

/// 새 판정에 딸린 것(계획 205): 확인한 부팅과 신뢰를 잃은 때
fn settle(next: &mut NodeTrustStatus, node: &Node, now: i64) {
    if next.verdict != TrustVerdict::Trusted {
        next.untrusted_since.get_or_insert(now);
        return;
    }
    next.untrusted_since = None;
    if let (Some(c), Some(att)) = (&next.challenge, &node.status.attestation)
        && att.nonce.eq_ignore_ascii_case(&c.nonce)
    {
        next.boot_id = att.boot_id.clone();
        next.reset_count = attest::reset_count(att);
    }
}

/// 노드 id → 판정(보안 기준 점검의 입력)
pub(crate) fn verdicts(cluster: &Cluster) -> Result<BTreeMap<Uuid, TrustVerdict>, ClusterError> {
    Ok(cluster
        .list::<NodeTrustSpec>()?
        .1
        .into_iter()
        .map(|t| (t.id, t.status.verdict))
        .collect())
}

/// 지운 노드의 `NodeTrust`도 지운다.
pub(crate) async fn delete_with_node(state: &AppState, node: &Node) -> Result<(), ApiError> {
    if state.cluster.get::<NodeTrustSpec>(node.id)?.is_some() {
        match state.cluster.delete::<NodeTrustSpec>(node.id, None).await {
            Ok(_) | Err(ClusterError::Rejected(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// AK 공개 키의 지문: 비압축 P-256 점(65바이트)의 sha256 hex. 풀지 못하면 None.
fn ak_fingerprint(pem: &str) -> Option<String> {
    let point = attest::ak_point(pem).ok()?;
    Some(attest::hex(digest(&SHA256, &point).as_ref()))
}

/// 승인(뷰)
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TrustApprovalView {
    /// 승인한 AK 공개 키의 지문(비압축 P-256 점의 sha256 hex)
    pub ak_fingerprint: String,
    /// 승인한 때(유닉스 ms)
    pub approved_at: i64,
    /// 승인한 사용자
    pub approved_by: String,
}

/// PCR 비교 표의 한 줄
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PcrRow {
    pub index: u8,
    /// 승인한 값(sha256 hex). 승인이 없거나 그 번호를 승인하지 않았으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub approved: Option<String>,
    /// 노드가 마지막으로 알린 값(sha256 hex). 알리지 않았으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub current: Option<String>,
    /// 승인한 값이 있고 지금 값과 다르다.
    pub changed: bool,
}

/// 노드 하나의 호스트 신뢰 뷰(`GET /nodes/{key}/trust`)
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NodeTrustView {
    /// 노드 이름
    pub node: String,
    /// 노드 id
    pub id: Uuid,
    /// 클러스터 설정의 모드(`off`면 판정은 갱신되지 않는다)
    pub mode: HostTrustMode,
    pub verdict: TrustVerdict,
    /// 판정 까닭(영어)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub reason: Option<String>,
    /// 마지막으로 판정이 바뀐(또는 quote를 검증한) 때(유닉스 ms)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub checked_at: Option<i64>,
    /// 마지막으로 검증한 quote를 노드가 만든 때(유닉스 ms)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub last_quote_at: Option<i64>,
    /// 승인한 값과 다른 PCR(번호 순)
    #[serde(default)]
    #[schema(default)]
    pub changed_pcrs: Vec<u8>,
    /// 신뢰된 노드를 요구하면서 이 노드에서 도는 VM의 수(계획 205). 신뢰를 잃으면 옮겨 간다. 목록(`GET /node-trust`)에는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub required_vms: Option<usize>,
    /// 승인. 없으면 승인 전이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub approved: Option<TrustApprovalView>,
    /// 노드가 마지막으로 알린 AK의 지문
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ak_fingerprint: Option<String>,
    /// 그 AK가 노드의 TPM 안에 있음을 확인했다(계획 168). 승인의 조건이다.
    #[serde(default)]
    #[schema(default)]
    pub key_proven: bool,
    /// 확인한 EK의 지문
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ek_fingerprint: Option<String>,
    /// EK 인증서가 설정의 TPM 제조사 CA로 이어진다.
    #[serde(default)]
    #[schema(default)]
    pub tpm_verified: bool,
    /// 제조사를 확인하지 못한 까닭(영어)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub tpm_unverified_reason: Option<String>,
    /// PCR 비교 표: 정책의 PCR과 승인·알린 값에 나오는 번호(번호 순)
    pub pcrs: Vec<PcrRow>,
    /// 실행 파일 감시(계획 170)의 노드 상태에 리더가 기록에서 찾은 모르는 파일을 더한 것. 노드가 알리지 않았으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub exec_watch: Option<NodeExecWatch>,
    /// 리더가 TPM으로 확인한 실행 기록. 승인한 TPM이 없거나 감시가 꺼져 있으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub exec_log: Option<ExecLogCheck>,
    /// 이 노드에서 승인한 실행 파일
    #[serde(default)]
    #[schema(default)]
    pub approved_files: Vec<ApprovedFile>,
}

/// 노드가 알린 감시 상태에 리더가 확인한 기록에서 찾은 모르는 파일을 더한다. 리더의 것이 앞이고 같은 해시면 이긴다: 노드가 다른 경로를
/// 붙이거나 거짓 줄로 밀어내지 못한다. 노드가 보낸 글의 제어 문자는 여기서 다시 바꾼다.
pub(crate) fn exec_watch(node: &Node, log: Option<&ExecLogCheck>) -> Option<NodeExecWatch> {
    let told = node.status.exec_watch.clone();
    // 노드가 상태를 지워도 리더가 찾은 것은 남는다.
    let mut watch = match log {
        Some(_) => told.unwrap_or_default(),
        None => told?,
    };
    let mut unknown: Vec<UnknownFile> = log.map(|l| l.unknown.clone()).unwrap_or_default();
    for mut f in std::mem::take(&mut watch.unknown) {
        if unknown.len() >= MAX_UNKNOWN_FILES {
            break;
        }
        let valid = rpm_header::sha256_hex(f.sha256.as_bytes()).is_some();
        if valid && unknown.iter().all(|u| !same_hex(&u.sha256, &f.sha256)) {
            f.path = ima::printable(&f.path);
            unknown.push(f);
        }
    }
    // 폴더 표도 목록과 같은 쪽의 것: 리더가 노드만큼 찾았으면 리더의 것이다.
    if let Some(log) =
        log.filter(|l| !l.folders.is_empty() && l.unknown_total >= watch.unknown_total)
    {
        watch.folders = log.folders.clone();
    }
    watch.unknown_total = (watch.unknown_total)
        .max(log.map_or(0, |l| l.unknown_total))
        .max(unknown.len() as u64);
    watch.unknown = unknown;
    watch.folders.truncate(MAX_UNKNOWN_FOLDERS);
    for folder in &mut watch.folders {
        folder.path = ima::printable(&folder.path);
    }
    watch.reason = watch.reason.map(|r| ima::printable(&r));
    watch.keys.truncate(64);
    for key in &mut watch.keys {
        key.name = ima::printable(&key.name);
        key.fingerprint = ima::printable(&key.fingerprint);
    }
    Some(watch)
}

/// 같은 sha256 hex인지(대소문자 무시)
fn same_hex(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// 설정의 CA로 노드 TPM의 제조사를 확인한다. `ek`는 증명된 EK의 지문.
fn check_manufacturer(node: &Node, ek: &str, cas: &[CertificateDer<'_>]) -> Result<(), String> {
    if cas.is_empty() {
        return Err("no TPM manufacturer CA is configured (settings host-trust --tpm-ca)".into());
    }
    let id = node
        .status
        .attestation
        .as_ref()
        .and_then(|a| a.identity.as_ref())
        .ok_or("the node does not report its TPM identity")?;
    let point = attest::ak_point(&id.ek_public).map_err(|_| "the EK is not a P-256 public key")?;
    if tpm_identity::fingerprint(&point) != ek {
        return Err("the TPM key is not proven yet".into());
    }
    let cert = id
        .ek_cert
        .as_ref()
        .ok_or("the TPM has no ECC P-256 EK certificate")?;
    let der = STANDARD
        .decode(cert)
        .map_err(|_| "the EK certificate is not base64")?;
    tpm_cert::verify_ek_cert(&der, &point, cas, now_ms())
}

/// 설정의 TPM 제조사 CA(없으면 빔). 쓸 때 검사했으므로 풀지 못하면 빈 것으로 본다 — 아무 TPM도 확인되지 않는다.
fn manufacturer_cas(policy: &HostTrustSettings) -> Vec<CertificateDer<'static>> {
    policy
        .tpm_ca_pem
        .as_deref()
        .and_then(|pem| tpm_cert::parse_ca_pem(pem).ok())
        .unwrap_or_default()
}

fn view(
    node: &Node,
    trust: Option<&NodeTrust>,
    policy: &HostTrustSettings,
    cas: &[CertificateDer<'_>],
) -> NodeTrustView {
    let (mode, selection) = (policy.mode, &policy.pcrs);
    let status = trust.map(|t| t.status.clone()).unwrap_or_default();
    let approval = trust.and_then(|t| t.spec.approved.as_ref());
    let att = node.status.attestation.as_ref();
    let mut indexes: BTreeSet<u8> = selection.iter().copied().collect();
    indexes.extend(approval.iter().flat_map(|a| a.pcrs.keys().copied()));
    indexes.extend(att.iter().flat_map(|a| a.pcrs.keys().copied()));
    let pcrs = indexes
        .into_iter()
        .map(|index| {
            let approved = approval.and_then(|a| a.pcrs.get(&index)).cloned();
            let current = att.and_then(|a| a.pcrs.get(&index)).cloned();
            let changed = match (&approved, &current) {
                (Some(a), Some(c)) => !same_hex(a, c),
                (Some(_), None) => true,
                _ => false,
            };
            PcrRow {
                index,
                approved,
                current,
                changed,
            }
        })
        .collect();
    let ak = att.and_then(|a| ak_fingerprint(&a.ak_public));
    let proven = status.proven.filter(|p| ak.as_ref() == Some(&p.ak));
    let maker = match &proven {
        Some(p) => check_manufacturer(node, &p.ek, cas),
        None => Err("the TPM key is not proven yet".into()),
    };
    NodeTrustView {
        node: node.name.clone(),
        id: node.id,
        mode,
        verdict: status.verdict,
        reason: status.reason,
        checked_at: status.checked_at,
        last_quote_at: status.last_quote_at,
        changed_pcrs: status.changed_pcrs,
        required_vms: None,
        approved: approval.map(|a| TrustApprovalView {
            ak_fingerprint: ak_fingerprint(&a.ak_public).unwrap_or_default(),
            approved_at: a.approved_at,
            approved_by: a.approved_by.clone(),
        }),
        ak_fingerprint: ak,
        key_proven: proven.is_some(),
        ek_fingerprint: proven.map(|p| p.ek),
        tpm_verified: maker.is_ok(),
        tpm_unverified_reason: maker.err(),
        pcrs,
        exec_watch: exec_watch(node, status.exec_log.as_ref()),
        exec_log: status.exec_log,
        approved_files: trust
            .map(|t| t.spec.approved_files.clone())
            .unwrap_or_default(),
    }
}

fn view_of(state: &AppState, node: &Node) -> Result<NodeTrustView, ApiError> {
    let policy = crate::settings::current(&state.cluster)?.spec.host_trust();
    let trust = state.cluster.get::<NodeTrustSpec>(node.id)?;
    let folders = TrustFolders::new(&state.cluster.list::<FolderSpec>()?.1);
    let vms = state.cluster.list::<VmSpec>()?.1;
    let required = |v: &&Vm| runs_on(v, node.id) && folders.requirement(&v.spec).is_some();
    Ok(NodeTrustView {
        required_vms: Some(vms.iter().filter(required).count()),
        ..view(node, trust.as_ref(), &policy, &manufacturer_cas(&policy))
    })
}

/// 노드의 호스트 신뢰: 판정·까닭·마지막 검사, 승인(AK 지문·때·사람)과 PCR 비교 표(번호마다 승인 값·지금 값·바뀜).
/// 리더가 아직 본 적 없는 노드는 `unknown`이다.
#[utoipa::path(get, path = "/nodes/{key}/trust", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = NodeTrustView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_node_trust(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<NodeTrustView>, ApiError> {
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    Ok(Json(view_of(&state, &node)?))
}

/// `GET /node-trust`의 답
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodeTrustList {
    /// 호스트 신뢰 모드
    pub mode: HostTrustMode,
    /// 볼 수 있는 노드(위트니스 빼고, 이름 순)
    pub items: Vec<NodeTrustView>,
}

/// 볼 수 있는 노드(위트니스 빼고) 모두의 호스트 신뢰 뷰(노드 목록 화면의 신뢰 열, CLI `node list`의 `TRUST` 열)
#[utoipa::path(get, path = "/node-trust", tag = "nodes",
    responses((status = 200, body = NodeTrustList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_node_trust(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<NodeTrustList>, ApiError> {
    let policy = crate::settings::current(&state.cluster)?.spec.host_trust();
    let mut nodes = state.cluster.list::<NodeSpec>()?.1;
    nodes.retain(|n| !n.spec.witness);
    let mut nodes = crate::resources::visible(&state, &principal, nodes)?;
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    let trusts: BTreeMap<Uuid, NodeTrust> = state
        .cluster
        .list::<NodeTrustSpec>()?
        .1
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let cas = manufacturer_cas(&policy);
    let items = nodes
        .iter()
        .map(|n| view(n, trusts.get(&n.id), &policy, &cas))
        .collect();
    Ok(Json(NodeTrustList {
        mode: policy.mode,
        items,
    }))
}

/// 승인 요청
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApproveTrustRequest {
    /// 노드 이름(확인)
    pub confirm: String,
    /// 제조사를 확인하지 못한 TPM임을 알고 받아들인다(계획 168). 없으면 409 `tpm_unverified`.
    #[serde(default)]
    #[schema(default)]
    pub accept_unverified_tpm: bool,
}

/// 위트니스까지 모든 노드가 기능 `tpm-identity`를 알리는지(아니면 409 `feature_unavailable`). 위트니스도 승인·설정을 읽는다.
pub(crate) fn require_tpm_identity(cluster: &Cluster) -> Result<(), ApiError> {
    require_everywhere(cluster, TPM_IDENTITY, "TPM identity checks")
}

/// [`require_tpm_identity`]처럼 기능 `exec-watch`를 본다(계획 170).
pub(crate) fn require_exec_watch(cluster: &Cluster) -> Result<(), ApiError> {
    require_everywhere(cluster, EXEC_WATCH, "the executable watch")
}

fn require_everywhere(cluster: &Cluster, feature: &str, what: &str) -> Result<(), ApiError> {
    let old = crate::cluster::missing_feature(cluster, feature)?;
    if old.is_empty() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "feature_unavailable",
        format!(
            "some nodes do not support {what} yet ({}); upgrade them first",
            old.join(", ")
        ),
    ))
}

/// 승인할 노드의 TPM(계획 168 §4): 키가 증명됐고, 다른 승인한 노드의 TPM이 아니고, 제조사가 확인됐거나 관리자가 받아들인다.
/// (EK 지문, 제조사 확인 여부)
fn approvable_tpm(
    cluster: &Cluster,
    node: &Node,
    trust: &NodeTrust,
    policy: &HostTrustSettings,
    accept_unverified: bool,
) -> Result<(String, bool), ApiError> {
    let not_proven = |why: String| {
        ApiError::conflict(
            "key_not_proven",
            format!(
                "node {:?} has not proven that its key is inside its TPM: {why}",
                node.name
            ),
        )
    };
    let id = match identity_of(&trust.status, node, &policy.pcrs) {
        Some(Ok(id)) => id,
        Some(Err(e)) => return Err(not_proven(e)),
        None => return Err(not_proven("it does not report its TPM identity".into())),
    };
    if !trust
        .status
        .proven
        .as_ref()
        .is_some_and(|p| p.ak == id.ak && p.ek == id.ek)
    {
        return Err(not_proven(
            "the check is not done yet; try again in a minute".into(),
        ));
    }
    let twin = cluster.list::<NodeTrustSpec>()?.1.into_iter().find(|t| {
        let proven = t.status.proven.as_ref().map(|p| &p.ek);
        t.id != node.id
            && (t.spec.approved.as_ref()).is_some_and(|a| a.ek.as_ref().or(proven) == Some(&id.ek))
    });
    if let Some(twin) = twin {
        return Err(ApiError::conflict(
            "tpm_in_use",
            format!(
                "node {:?} answers with the TPM that is approved for node {:?}",
                node.name, twin.name
            ),
        ));
    }
    let Err(why) = check_manufacturer(node, &id.ek, &manufacturer_cas(policy)) else {
        return Ok((id.ek, true));
    };
    let refuse = |code, hint: &str| {
        let mut e = ApiError::conflict(
            code,
            format!(
                "the manufacturer of node {:?}'s TPM is not verified: {why}; {hint}",
                node.name
            ),
        );
        e.details = Some(serde_json::json!({ "reason": why }));
        e
    };
    if policy.require_tpm_cert {
        return Err(refuse(
            "tpm_cert_required",
            "the cluster approves only TPMs with a verified manufacturer",
        ));
    }
    if !accept_unverified {
        return Err(refuse(
            "tpm_unverified",
            "it may be a software TPM; accept it explicitly (accept_unverified_tpm) to approve it",
        ));
    }
    Ok((id.ek, false))
}

/// 노드의 지금 TPM 상태(AK와 PCR 값)를 승인한다. 노드가 리더의 최신 challenge(12분 안의 것)에 답했고 그 quote가 맞아야 한다(서명·
/// nonce·PCR 선택·다이제스트 — 아니면 409 `no_fresh_quote`). 본문 `confirm`은 노드 이름이어야 한다(400 `confirm_mismatch`).
/// TPM 키가 증명돼야 하고(409 `key_not_proven`), 다른 노드가 승인받은 TPM이면 거절한다(409 `tpm_in_use`). 제조사를 확인하지 못한
/// TPM은 `accept_unverified_tpm`이 있어야 하며(409 `tpm_unverified`), 설정 `require_tpm_cert`면 받지 않는다(409 `tpm_cert_required`).
/// 승인을 쓰고 곧바로 다시 판정한다(보통 `trusted`). 루트 `cluster.admin`.
#[utoipa::path(post, path = "/nodes/{key}/trust/approve", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    request_body = ApproveTrustRequest,
    responses((status = 200, body = NodeTrustView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn approve_node_trust(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<ApproveTrustRequest>,
) -> Result<Json<NodeTrustView>, ApiError> {
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    if req.confirm != node.name {
        return Err(ApiError::bad_request(format!(
            "confirm must be the node name {:?} to approve its TPM state",
            node.name
        ))
        .with_code("confirm_mismatch"));
    }
    let policy = crate::settings::current(&state.cluster)?.spec.host_trust();
    let no_quote = |why: String| {
        ApiError::conflict(
            "no_fresh_quote",
            format!(
                "node {:?} has no verified quote to approve: {why}",
                node.name
            ),
        )
    };
    let trust = state
        .cluster
        .get::<NodeTrustSpec>(node.id)?
        .ok_or_else(|| {
            no_quote("the leader has not challenged it yet (is host trust on?)".into())
        })?;
    let challenge = trust
        .status
        .challenge
        .clone()
        .ok_or_else(|| no_quote("the leader has not challenged it yet".into()))?;
    // 리더는 10분마다 새로 묻는다. 더 오래된 것은 모드가 꺼져 있던 때의 것이라 지금 상태의 증거가 아니다.
    let timing = TrustTiming::default();
    if now_ms() - challenge.issued_at > timing.challenge_every_ms + timing.answer_wait_ms {
        return Err(no_quote(
            "its last quote is old; wait for the leader's next challenge and try again in a minute"
                .into(),
        ));
    }
    let att = node
        .status
        .attestation
        .as_ref()
        .filter(|a| a.nonce.eq_ignore_ascii_case(&challenge.nonce))
        .ok_or_else(|| {
            no_quote("it has not answered the latest challenge yet; try again in a minute".into())
        })?;
    let checked = attest::verify(None, &challenge, att, &policy.pcrs);
    if checked.verdict != TrustVerdict::Unapproved {
        return Err(no_quote(
            checked
                .reason
                .unwrap_or_else(|| "the quote does not verify".into()),
        ));
    }
    require_tpm_identity(&state.cluster)?;
    let (ek, verified) = approvable_tpm(
        &state.cluster,
        &node,
        &trust,
        &policy,
        req.accept_unverified_tpm,
    )?;
    let approval = TrustApproval {
        ak_public: att.ak_public.clone(),
        pcrs: att.pcrs.clone(),
        approved_at: now_ms(),
        approved_by: principal.name.clone(),
        ek: Some(ek),
    };
    let spec = NodeTrustSpec {
        approved: Some(approval.clone()),
        approved_files: trust.spec.approved_files.clone(),
    };
    state
        .cluster
        .update_spec(trust.id, Some(trust.revision), trust.labels.clone(), &spec)
        .await?;
    let now = now_ms();
    let mut next = evaluate(
        &trust.status,
        Some(&approval),
        &node,
        &policy.pcrs,
        now,
        &TrustTiming::default(),
    );
    settle(&mut next, &node, now);
    if next != trust.status {
        state
            .cluster
            .update_status::<NodeTrustSpec>(trust.id, &next)
            .await?;
    }
    audit.detail(format!(
        "node trust approve {} ak={} ek={} tpm={} pcrs=[{}]",
        node.name,
        ak_fingerprint(&approval.ak_public).unwrap_or_default(),
        approval.ek.as_deref().unwrap_or_default(),
        if verified {
            "verified"
        } else {
            "unverified(accepted)"
        },
        approval
            .pcrs
            .keys()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(",")
    ));
    Ok(Json(view_of(&state, &node)?))
}

/// 노드의 승인을 거둔다(판정은 `unapproved`가 된다). 승인이 없으면 그대로 204. 루트 `cluster.admin`.
#[utoipa::path(delete, path = "/nodes/{key}/trust/approve", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn revoke_node_trust(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<StatusCode, ApiError> {
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let Some(trust) = state.cluster.get::<NodeTrustSpec>(node.id)? else {
        return Ok(StatusCode::NO_CONTENT);
    };
    if trust.spec.approved.is_none() {
        return Ok(StatusCode::NO_CONTENT);
    }
    state
        .cluster
        .update_spec(
            trust.id,
            Some(trust.revision),
            trust.labels.clone(),
            &NodeTrustSpec {
                approved: None,
                approved_files: trust.spec.approved_files.clone(),
            },
        )
        .await?;
    let policy = crate::settings::current(&state.cluster)?.spec.host_trust();
    let now = now_ms();
    let mut next = evaluate(
        &trust.status,
        None,
        &node,
        &policy.pcrs,
        now,
        &TrustTiming::default(),
    );
    // 노드가 아직 새 quote를 내지 않았으면 앞 판정이 남는다: 승인이 없으니 `trusted`일 수는 없다.
    if next.verdict == TrustVerdict::Trusted {
        next.verdict = TrustVerdict::Unapproved;
        next.reason = Some("the node is not approved".into());
        next.changed_pcrs.clear();
        next.checked_at = Some(now);
    }
    settle(&mut next, &node, now);
    if next != trust.status {
        state
            .cluster
            .update_status::<NodeTrustSpec>(trust.id, &next)
            .await?;
    }
    audit.detail(format!("node trust revoke {}", node.name));
    Ok(StatusCode::NO_CONTENT)
}

/// 승인할 실행 파일
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileToApprove {
    /// sha256(hex 64자)
    pub sha256: String,
    /// 알아보려고 적어 두는 경로(견주지 않는다)
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApproveFilesRequest {
    /// 승인할 파일(1~4096개)
    pub files: Vec<FileToApprove>,
    /// 지금 있는 모든 노드에(위트니스 빼고) 승인한다. 뒤에 합류한 노드에는 다시 승인해야 한다.
    #[serde(default)]
    #[schema(default)]
    pub all_nodes: bool,
}

/// 노드에서 실행해도 되는 파일을 승인한다(계획 170). 경로가 아니라 **해시**를 승인한다: 파일이 바뀌면 다시 승인해야 한다. 이미 승인한
/// 해시는 그대로 둔다. 노드마다 4096개까지(400 `too_many_files`). 루트 `cluster.admin`.
#[utoipa::path(post, path = "/nodes/{key}/trust/files", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    request_body = ApproveFilesRequest,
    responses((status = 200, body = NodeTrustView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn approve_node_files(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<ApproveFilesRequest>,
) -> Result<Json<NodeTrustView>, ApiError> {
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    if req.files.is_empty() || req.files.len() > MAX_APPROVED_FILES {
        return Err(ApiError::bad_request(format!(
            "give 1 to {MAX_APPROVED_FILES} files"
        )));
    }
    let now = now_ms();
    let mut files: Vec<ApprovedFile> = Vec::new();
    for f in &req.files {
        let hash = rpm_header::sha256_hex(f.sha256.as_bytes()).ok_or_else(|| {
            ApiError::bad_request(format!("{:?} is not a sha256 (64 hex digits)", f.sha256))
        })?;
        files.push(ApprovedFile {
            sha256: attest::hex(&hash),
            path: ima::printable(&f.path),
            approved_at: now,
            approved_by: principal.name.clone(),
        });
    }
    require_exec_watch(&state.cluster)?;
    let mut targets = vec![node.clone()];
    if req.all_nodes {
        targets = state.cluster.list::<NodeSpec>()?.1;
        targets.retain(|n| !n.spec.witness);
    }
    // 모든 노드의 한도를 먼저 본다: 일부에만 쓰고 거절하지 않게.
    let mut writes = Vec::new();
    for n in &targets {
        let trust = state.cluster.get::<NodeTrustSpec>(n.id)?;
        let mut spec = trust.as_ref().map(|t| t.spec.clone()).unwrap_or_default();
        let before = spec.approved_files.len();
        for f in &files {
            if !spec.approved_files.iter().any(|a| a.sha256 == f.sha256) {
                spec.approved_files.push(f.clone());
            }
        }
        if spec.approved_files.len() > MAX_APPROVED_FILES {
            return Err(ApiError::bad_request(format!(
                "node {:?} would have more than {MAX_APPROVED_FILES} approved files; sign the files in a package \
                 instead",
                n.name
            ))
            .with_code("too_many_files"));
        }
        if spec.approved_files.len() != before {
            writes.push((n, trust, spec));
        }
    }
    for (n, trust, spec) in writes {
        match trust {
            Some(t) => {
                state
                    .cluster
                    .update_spec(t.id, Some(t.revision), t.labels.clone(), &spec)
                    .await?;
            }
            None => {
                let mut trust: NodeTrust = Resource::new(&n.name, spec);
                trust.id = n.id;
                state.cluster.create(&trust).await?;
            }
        }
    }
    // 감사에는 몇 개만 적고 나머지는 수로 적는다(해시는 `NodeTrust`에 남는다).
    let shown: Vec<String> = files
        .iter()
        .take(10)
        .map(|f| format!("{}={}", f.path, f.sha256))
        .collect();
    audit.detail(format!(
        "node trust files approve {} count={} {}",
        if req.all_nodes {
            "(all nodes)"
        } else {
            &node.name
        },
        files.len(),
        shown.join(" ")
    ));
    Ok(Json(view_of(&state, &node)?))
}

/// 실행 파일 하나의 승인을 거둔다. 승인하지 않은 해시면 그대로 204. 루트 `cluster.admin`.
#[utoipa::path(delete, path = "/nodes/{key}/trust/files/{sha256}", tag = "nodes",
    params(("key" = String, Path, description = "node id or name"),
        ("sha256" = String, Path, description = "sha256 of the file (hex)")),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn revoke_node_file(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path((key, sha256)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let Some(trust) = state.cluster.get::<NodeTrustSpec>(node.id)? else {
        return Ok(StatusCode::NO_CONTENT);
    };
    let mut spec = trust.spec.clone();
    let before = spec.approved_files.len();
    spec.approved_files
        .retain(|f| !same_hex(&f.sha256, &sha256));
    if spec.approved_files.len() == before {
        return Ok(StatusCode::NO_CONTENT);
    }
    state
        .cluster
        .update_spec(trust.id, Some(trust.revision), trust.labels.clone(), &spec)
        .await?;
    audit.detail(format!(
        "node trust files revoke {} {}",
        node.name,
        sha256.to_ascii_lowercase()
    ));
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::host_trust::NodeAttestation;
    use orbivisor_types::node::{NodeSecurity, NodeStatus, TpmInfo};

    fn node(security: Option<NodeSecurity>, att: Option<NodeAttestation>) -> Node {
        let mut n: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "127.0.0.1:1".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        n.status = NodeStatus {
            security,
            attestation: att,
            ..NodeStatus::default()
        };
        n
    }

    fn challenged(at: i64) -> NodeTrustStatus {
        NodeTrustStatus {
            challenge: Some(Challenge {
                nonce: "ab".repeat(32),
                issued_at: at,
            }),
            ..Default::default()
        }
    }

    const T: TrustTiming = TrustTiming {
        challenge_every_ms: 600_000,
        answer_wait_ms: 120_000,
        trusted_grace_ms: 900_000,
        proof_grace_ms: 86_400_000,
    };

    /// TPM이 없거나 AK가 없으면 `unavailable`, 사실을 모르면 답을 기다린다.
    #[test]
    fn tpm_absence_is_unavailable() {
        let tpm = |present: bool, version: Option<&str>, ready: Option<bool>| {
            Some(NodeSecurity {
                tpm: Some(TpmInfo {
                    present,
                    version: version.map(Into::into),
                }),
                attest_ready: ready,
                ..Default::default()
            })
        };
        for (security, why) in [
            (tpm(false, None, None), "no TPM"),
            (tpm(true, Some("1.2"), Some(true)), "not a TPM 2.0"),
            (tpm(true, Some("2.0"), Some(false)), "no attestation key"),
        ] {
            let out = evaluate(&challenged(0), None, &node(security, None), &[0], 1, &T);
            assert_eq!(out.verdict, TrustVerdict::Unavailable);
            assert!(out.reason.unwrap().contains(why));
            assert_eq!(out.checked_at, Some(1));
        }
        let out = evaluate(
            &challenged(0),
            None,
            &node(tpm(true, Some("2.0"), Some(true)), None),
            &[0],
            1,
            &T,
        );
        assert_eq!(out, challenged(0));
    }

    /// 답이 없으면 기다린 뒤 `unknown`, `trusted`는 마지막 판정부터 유예 동안 그대로다.
    #[test]
    fn missing_answers_wait_then_become_unknown() {
        let n = node(None, None);
        let prev = challenged(0);
        assert_eq!(evaluate(&prev, None, &n, &[0], 119_999, &T), prev);
        let out = evaluate(&prev, None, &n, &[0], 120_000, &T);
        assert_eq!(out.verdict, TrustVerdict::Unknown);
        assert_eq!(
            out.reason.as_deref(),
            Some("no quote for the latest challenge")
        );
        let trusted = NodeTrustStatus {
            verdict: TrustVerdict::Trusted,
            checked_at: Some(-600_000),
            ..challenged(0)
        };
        assert_eq!(evaluate(&trusted, None, &n, &[0], 200_000, &T), trusted);
        let out = evaluate(&trusted, None, &n, &[0], 300_000, &T);
        assert_eq!(out.verdict, TrustVerdict::Unknown);
        assert_eq!(out.checked_at, Some(300_000));
    }
}
