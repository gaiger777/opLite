//! 실행 기록 확인(계획 170-2, 리더): 노드가 스스로 한 실행 파일 판정(`NodeStatus.exec_watch`)을 믿지 않고, 커널의 측정 기록을 노드에서
//! 받아 **TPM의 PCR 10 quote로** 확인한 뒤 직접 판정한다. 결과는 `NodeTrust.status.exec_log`에 쓴다.
//!
//! - TPM을 승인한 노드만 본다. 호스트 신뢰의 판정은 보지 않는다: 노드가 판정을 바꿔 확인을 멈추게 하지 못한다.
//! - 노드가 보낸 것은 모두 확인한다: quote(새 nonce·승인한 AK·PCR 10), 기록(더한 값이 quote와 같은 앞부분까지만), 헤더(설정한 키의
//!   서명 — 키는 노드가 보내지만 지문이 설정의 것이어야 한다).
//! - 확인한 자리를 기억해 새 줄만 받는다. 맞지 않으면 처음부터 한 번 더 받는다(노드를 다시 켜면 기록이 짧아진다).
//! - 노드의 감시는 1분마다 헤더를 모으므로, 처음 본 줄은 [`ExecLogTiming::settle_ms`] 뒤에 다시 받아 보고도 모르는 것이면 알린다.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::exec_log::{ExecLogReply, ExecLogRequest};
use orbivisor_types::attest;
use orbivisor_types::host_trust::{
    ExecLogCheck, ExecLogState, ExecWatchState, HostTrustMode, MAX_UNKNOWN_FILES, NodeTrust,
    NodeTrustSpec, TrustVerdict, UnknownFile, spread,
};
use orbivisor_types::ima::{self, IMA_PCR};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::rpm_header::{self, PgpKey, sha256_hex};
use ring::digest::{SHA256, digest};
use uuid::Uuid;

use crate::host_trust::{new_challenge, now_ms};
use crate::state::AppState;

/// RPC 하나의 시간 한도(quote는 tpm2-tools 명령 여럿이다)
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// 노드 하나를 확인하는 시간 한도. 노드가 조각을 천천히 보내 다른 노드의 확인을 막지 못하게 한다.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
/// 노드 하나의 기록 전체와 한 번에 받는 헤더의 상한. 넘으면 답하지 않은 것으로 본다.
const MAX_LOG: usize = 64 << 20;
const MAX_HEADERS: usize = 256 << 20;
/// 기억하는 헤더의 상한. 넘으면 버리고 다시 받는다.
const MAX_KNOWN_HEADERS: usize = 16 * 1024;

type Hash = [u8; 32];

/// 시간 문턱(ms). 시험이 줄여 쓴다.
#[derive(Debug, Clone, Copy)]
pub struct ExecLogTiming {
    /// 노드마다 다시 확인하는 간격(10분)
    pub every_ms: i64,
    /// 맞지 않거나 답하지 않았을 때의 간격(1분)
    pub retry_ms: i64,
    /// 처음 본 모르는 파일을 다시 확인하고 알릴 때까지(3분)
    pub settle_ms: i64,
    /// 답하지 않는 노드를 알릴 때까지(15분 — 데몬 다시 시작·느린 TPM)
    pub answer_ms: i64,
}

impl Default for ExecLogTiming {
    fn default() -> Self {
        Self {
            every_ms: 10 * 60_000,
            retry_ms: 60_000,
            settle_ms: 3 * 60_000,
            answer_ms: 15 * 60_000,
        }
    }
}

/// 확인한 기록
#[derive(Default)]
struct Log {
    /// 확인한 바이트 수와 거기까지의 PCR 10
    offset: usize,
    pcr: Hash,
    entries: u64,
    /// 실행된 파일 → 경로
    files: HashMap<Hash, String>,
}

#[derive(Default)]
struct Watched {
    log: Log,
    /// 파일마다 처음 본 때. 기록을 처음부터 다시 받아도 잇는다 — 노드가 일부러 다시 받게 해 알림을 미루지 못한다.
    first_seen: HashMap<Hash, i64>,
    /// 마지막으로 맞은 때(이 리더에서). 0이면 아직 없거나 헤더를 버려 다시 받아야 한다.
    checked_at: i64,
    /// 마지막 확인이 실패했다. 다시 맞을 때까지 `log`로 판정하지 않는다.
    failed: bool,
    /// 답을 기다리기 시작한 때
    waiting_since: Option<i64>,
    next_at: i64,
}

enum Failure {
    /// 답하지 않거나 줄 수 없다고 한다.
    Unanswered(String),
    /// 답이 TPM과 맞지 않는다.
    Mismatch(String),
    /// 커널이 이 TPM에 측정값을 더하지 않는다.
    Unmeasured,
}

/// 모든 노드에서 돌고 리더인 노드에서만 일한다. 끌 때는 그냥 멈춘다.
pub(crate) async fn run(state: Arc<AppState>, tick: Duration) {
    let mut interval = tokio::time::interval(tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ticker = ExecLogTicker::new(state);
    loop {
        interval.tick().await;
        ticker.tick_once().await;
    }
}

/// 리더가 회차 사이에 들고 있는 것
pub struct ExecLogTicker {
    state: Arc<AppState>,
    pub timing: ExecLogTiming,
    nodes: HashMap<Uuid, Watched>,
    /// 설정의 키 지문. 바뀌면 `keys`·`headers`·`known`을 버린다.
    trusted: Vec<String>,
    keys: Vec<PgpKey>,
    /// 서명을 확인한 헤더(sha256 hex)와 그 파일들. 서명된 헤더는 어느 노드가 보냈든 같다.
    headers: HashSet<String>,
    known: HashSet<Hash>,
}

impl ExecLogTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            state,
            timing: ExecLogTiming::default(),
            nodes: HashMap::new(),
            trusted: Vec::new(),
            keys: Vec::new(),
            headers: HashSet::new(),
            known: HashSet::new(),
        }
    }

    pub async fn tick_once(&mut self) {
        self.tick_at(now_ms()).await;
    }

    /// 리더면 때가 된 노드의 기록을 확인하고 바뀐 결과를 쓴다.
    pub async fn tick_at(&mut self, now: i64) {
        let cluster = self.state.cluster.clone();
        if cluster.members().leader != Some(cluster.id()) {
            self.nodes.clear();
            return;
        }
        let Ok(settings) = crate::settings::current(&cluster) else {
            return;
        };
        let policy = settings.spec.host_trust();
        let (Ok((_, nodes)), Ok((_, trusts))) =
            (cluster.list::<NodeSpec>(), cluster.list::<NodeTrustSpec>())
        else {
            return;
        };
        let on = policy.mode != HostTrustMode::Off && !policy.exec_watch_keys.is_empty();
        if self.trusted != policy.exec_watch_keys {
            self.trusted = policy.exec_watch_keys;
            self.keys.clear();
            self.forget_headers();
        }
        self.nodes
            .retain(|id, _| trusts.iter().any(|t| t.id == *id));
        for trust in trusts {
            let next = match nodes.iter().find(|n| n.id == trust.id) {
                Some(node) if on && trust.spec.approved.is_some() => {
                    self.watch(node, &trust, now).await
                }
                _ => {
                    self.nodes.remove(&trust.id);
                    None
                }
            };
            if next == trust.status.exec_log {
                continue;
            }
            self.write(trust, next).await;
        }
    }

    /// 결과를 쓴다. 기록을 받는 사이에 승인이나 판정이 쓰였으면 새것에 얹어 다시 쓴다 — 어긋남이 묻히지 않게.
    async fn write(&self, mut trust: NodeTrust, next: Option<ExecLogCheck>) {
        let cluster = &self.state.cluster;
        for _ in 0..5 {
            let mut status = trust.status.clone();
            status.exec_log = next.clone();
            let wrote = cluster
                .update_status_checked::<NodeTrustSpec>(trust.id, trust.revision, &status)
                .await;
            let Err(e) = wrote else { return };
            tracing::debug!(node = %trust.name, error = %e, "cannot write the execution log check");
            match cluster.get::<NodeTrustSpec>(trust.id) {
                Ok(Some(t)) => trust = t,
                _ => return,
            }
        }
    }

    /// 노드 하나: 때가 됐으면 확인하고, 지금 승인과 키로 판정한다.
    async fn watch(&mut self, node: &Node, trust: &NodeTrust, now: i64) -> Option<ExecLogCheck> {
        let prev = trust.status.exec_log.clone();
        let active =
            node.status.exec_watch.as_ref().map(|w| w.state) == Some(ExecWatchState::Active);
        // 한 번 확인한 노드는 감시하지 않는다고 말해도 계속 본다.
        let proven = prev.as_ref().is_some_and(|p| p.checked_at.is_some());
        if !(active || proven) {
            return prev;
        }
        let mut watched = self.nodes.remove(&node.id).unwrap_or_default();
        let mut failure = None;
        if node.status.online && now >= watched.next_at {
            let check = self.check(node, trust, &mut watched, now);
            failure = match tokio::time::timeout(CHECK_TIMEOUT, check).await {
                Ok(result) => result.err(),
                Err(_) => Some(Failure::Unanswered(
                    "the node sends its execution log too slowly".into(),
                )),
            };
            watched.failed = failure.is_some();
            watched.next_at = now
                + match &failure {
                    Some(_) => self.timing.retry_ms,
                    None => self.timing.every_ms,
                };
        }
        let next = self.judge(trust, &mut watched, prev, failure, now);
        self.nodes.insert(node.id, watched);
        next
    }

    /// 앞 결과와 이번 확인으로 지금 결과를 낸다.
    fn judge(
        &self,
        trust: &NodeTrust,
        watched: &mut Watched,
        prev: Option<ExecLogCheck>,
        failure: Option<Failure>,
        now: i64,
    ) -> Option<ExecLogCheck> {
        let mut next = prev.clone().unwrap_or_default();
        let (state, reason) = match failure {
            Some(Failure::Unanswered(why)) => {
                let since = *watched.waiting_since.get_or_insert(now);
                if now - since.max(next.checked_at.unwrap_or(0)) < self.timing.answer_ms {
                    return prev;
                }
                (ExecLogState::Unanswered, Some(why))
            }
            Some(Failure::Mismatch(why)) => (ExecLogState::Mismatch, Some(why)),
            // 재던 커널이 더 재지 않으면 기록을 지운 것과 같다.
            Some(Failure::Unmeasured) if next.checked_at.is_some() => (
                ExecLogState::Mismatch,
                Some("the kernel no longer measures into the TPM".into()),
            ),
            Some(Failure::Unmeasured) => (
                ExecLogState::Unmeasured,
                Some("the kernel does not measure into this TPM (PCR 10 is empty)".into()),
            ),
            // 이 리더가 아직 확인하지 않았거나, 지난 실패 뒤 다시 확인하기 전이다.
            None if watched.checked_at == 0 || watched.failed => return prev,
            None => (ExecLogState::Verified, None),
        };
        (next.state, next.reason) = (state, reason);
        if state != ExecLogState::Verified {
            return Some(next);
        }
        next.checked_at = Some(watched.checked_at);
        next.entries = watched.log.entries;
        let approved: HashSet<Hash> = trust
            .spec
            .approved_files
            .iter()
            .filter_map(|f| sha256_hex(f.sha256.as_bytes()))
            .collect();
        let told: HashMap<Hash, i64> = next
            .unknown
            .iter()
            .filter_map(|f| Some((sha256_hex(f.sha256.as_bytes())?, f.first_seen)))
            .collect();
        let mut unknown = Vec::new();
        for (hash, path) in &watched.log.files {
            if self.known.contains(hash) || approved.contains(hash) {
                continue;
            }
            let first_seen = watched.first_seen.get(hash).copied().unwrap_or(now);
            match told.get(hash) {
                Some(first_seen) => unknown.push((hash, path, *first_seen)),
                None if watched.checked_at - first_seen >= self.timing.settle_ms => {
                    unknown.push((hash, path, first_seen));
                }
                // 노드가 헤더를 모을 틈을 준 뒤 다시 받아 본다.
                None => {
                    let again = watched.checked_at + self.timing.settle_ms;
                    watched.next_at = watched.next_at.min(again);
                }
            }
        }
        unknown.sort_by(|(_, a, at), (_, b, bt)| (at, a).cmp(&(bt, b)));
        next.unknown_total = unknown.len() as u64;
        let (folders, listed) = spread(unknown, |(_, path, _)| path.as_str(), MAX_UNKNOWN_FILES);
        next.folders = folders;
        next.unknown = listed
            .into_iter()
            .map(|(hash, path, first_seen)| UnknownFile {
                path: ima::printable(path),
                sha256: attest::hex(hash),
                first_seen,
            })
            .collect();
        Some(next)
    }

    fn forget_headers(&mut self) {
        self.headers.clear();
        self.known.clear();
        // 헤더를 다시 받을 때까지 판정하지 않는다: 모든 파일이 모르는 것으로 보인다.
        for w in self.nodes.values_mut() {
            (w.next_at, w.checked_at) = (0, 0);
        }
    }

    /// 새 quote와 기록을 받아 확인한다. 앞에서 이어지지 않으면 처음부터 한 번 더 본다.
    async fn check(
        &mut self,
        node: &Node,
        trust: &NodeTrust,
        watched: &mut Watched,
        now: i64,
    ) -> Result<(), Failure> {
        if self.headers.len() > MAX_KNOWN_HEADERS {
            self.forget_headers();
        }
        let mut result = self.read(node, trust, &mut watched.log, now).await;
        if watched.log.offset > 0 && matches!(result, Err(Failure::Mismatch(_))) {
            watched.log = Log::default();
            result = self.read(node, trust, &mut watched.log, now).await;
        }
        match &result {
            Ok(()) => {
                watched.checked_at = now;
                watched.waiting_since = None;
                let old = std::mem::take(&mut watched.first_seen);
                watched.first_seen = (watched.log.files.keys())
                    .map(|h| (*h, old.get(h).copied().unwrap_or(now)))
                    .collect();
            }
            Err(Failure::Unanswered(e)) => {
                tracing::debug!(node = %node.name, error = %e, "cannot read the execution log");
            }
            Err(_) => {}
        }
        result
    }

    async fn read(
        &mut self,
        node: &Node,
        trust: &NodeTrust,
        log: &mut Log,
        now: i64,
    ) -> Result<(), Failure> {
        let challenge = new_challenge(now)
            .ok_or_else(|| Failure::Unanswered("cannot make a random challenge".into()))?;
        let first = ExecLogRequest {
            nonce: Some(challenge.nonce.clone()),
            from: log.offset as u64,
            have: self.headers.iter().cloned().collect(),
            after: None,
        };
        let mut reply = self.ask(node, first).await?;
        let quote = reply
            .quote
            .take()
            .ok_or_else(|| Failure::Unanswered("the node sent no TPM quote".into()))?;
        let checked = attest::verify(None, &challenge, &quote, &[IMA_PCR]);
        if checked.verdict != TrustVerdict::Unapproved {
            return Err(Failure::Mismatch(checked.reason.unwrap_or_default()));
        }
        let approved = trust.spec.approved.as_ref().map(|a| &a.ak_public);
        let same = |pem: &str| attest::ak_point(pem).ok();
        if approved.and_then(|a| same(a)) != same(&quote.ak_public) {
            return Err(Failure::Mismatch(
                "the quote is not from the approved TPM".into(),
            ));
        }
        let target = quote.pcrs[&IMA_PCR].clone();
        let target = sha256_hex(target.as_bytes())
            .ok_or_else(|| Failure::Mismatch("PCR 10 is not a sha256 value".into()))?;
        for key in reply.keys.iter().filter_map(|k| PgpKey::parse(k).ok()) {
            let new = self.keys.iter().all(|k| k.fingerprint != key.fingerprint);
            if new && self.trusted.contains(&key.fingerprint) {
                self.keys.push(key);
            }
        }

        let mut bytes = Vec::new();
        let (mut received, mut after) = (0, None);
        loop {
            bytes.extend(decode(&reply.log)?);
            for header in &reply.headers {
                let header = decode(header)?;
                received += header.len();
                self.learn(&header);
            }
            if log.offset + bytes.len() > MAX_LOG || received > MAX_HEADERS {
                return Err(Failure::Unanswered("the execution log is too long".into()));
            }
            // 나아가지 않는 답으로는 이어 받지 않는다.
            let more_log = reply.more_log && !reply.log.is_empty();
            let next = reply
                .next_header
                .take()
                .filter(|n| Some(n) > after.as_ref());
            if !more_log && next.is_none() {
                break;
            }
            // 헤더를 다 받았으면 이름의 끝을 넘겨 더 보내지 않게 한다.
            after = next.or_else(|| Some("g".into()));
            let next = ExecLogRequest {
                nonce: None,
                from: (log.offset + bytes.len()) as u64,
                have: Vec::new(),
                after: after.clone(),
            };
            reply = self.ask(node, next).await?;
        }
        if target == [0; 32] {
            return Err(Failure::Unmeasured);
        }
        let entries = ima::parse(&bytes).map_err(Failure::Mismatch)?;
        // quote 뒤에 는 줄은 아직 증명되지 않았다: quote와 같아지는 앞부분까지만 받는다.
        let (mut pcr, mut proven) = (log.pcr, None);
        if pcr == target {
            proven = Some(0);
        } else {
            for (i, e) in entries.iter().enumerate() {
                pcr = ima::extend(pcr, e);
                if pcr == target {
                    proven = Some(i + 1);
                    break;
                }
            }
        }
        let proven = proven.ok_or_else(|| {
            Failure::Mismatch("the kernel's execution log does not match the TPM (PCR 10)".into())
        })?;
        for e in &entries[..proven] {
            if !e.is_boot(log.entries) {
                log.files.entry(e.hash).or_insert_with(|| e.label());
            }
            log.offset += e.size;
            log.entries += 1;
        }
        log.pcr = target;
        Ok(())
    }

    /// 믿는 키로 서명된 헤더만 기억한다.
    fn learn(&mut self, header: &[u8]) {
        if let Ok(package) = rpm_header::verify(header, &self.keys) {
            self.known.extend(package.digests);
            self.headers
                .insert(attest::hex(digest(&SHA256, header).as_ref()));
        }
    }

    async fn ask(&self, node: &Node, req: ExecLogRequest) -> Result<ExecLogReply, Failure> {
        let answer = async {
            if node.id == self.state.node {
                let source = self.state.exec_log.clone();
                return match source {
                    Some(s) => s.read(req).await.map(Some),
                    None => Ok(None),
                };
            }
            let peers = self.state.peers.as_ref().ok_or("no peers")?;
            let members = self.state.cluster.members();
            let addr = members.addr(NodeId(node.id)).ok_or("not a member")?;
            peers
                .read_exec_log(NodeId(node.id), addr, READ_TIMEOUT, req)
                .await
                .map_err(|s| s.message().to_string())
        };
        match tokio::time::timeout(READ_TIMEOUT, answer).await {
            Ok(Ok(Some(reply))) => Ok(reply),
            Ok(Ok(None)) => Err(Failure::Unanswered(
                "the node cannot show its execution log".into(),
            )),
            Ok(Err(e)) => Err(Failure::Unanswered(ima::printable(&e))),
            Err(_) => Err(Failure::Unanswered(
                "the node did not answer in time".into(),
            )),
        }
    }
}

fn decode(text: &str) -> Result<Vec<u8>, Failure> {
    STANDARD
        .decode(text)
        .map_err(|_| Failure::Mismatch("the answer is not base64".into()))
}
