//! 무중단 이중화(FT, 계획 177)의 판정. 두 노드의 관리자가 심장 박동을 주고받고, 상대를 잃으면 혼자 이어 가겠다는 기록을 Raft에 쓴다. 기록은
//! 리비전 확인이라 한쪽만 이긴다. 쓰지 못한 쪽은 이어 가지 않는다.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_peer::{FtBeat, FtSource};
use orbivisor_types::ft::{FtEvent, FtRefusal, FtState, FtStatus, step};
use orbivisor_types::vm::VmSpec;
use tokio::time::Instant;
use uuid::Uuid;

/// 박동을 보내는 간격
pub const BEAT_EVERY: Duration = Duration::from_millis(200);
/// 이만큼 듣지 못하면 상대를 잃은 것으로 본다.
pub const LOST_AFTER: Duration = Duration::from_secs(1);
/// 보조는 이만큼 늦게 기록을 쓴다. 둘 다 살아 있으면 주가 이긴다.
pub const SECONDARY_WAITS: Duration = Duration::from_millis(500);

/// 이 노드의 저장소가 다른 노드의 쓰기를 따라잡기를 기다리는 시간
const CATCH_UP: Duration = Duration::from_secs(5);

/// 상대와 이어져 있는지
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contact {
    Alive,
    /// 잃었다. tap을 막고 기다린다.
    Lost,
    /// 잃었고 이 노드가 기록을 쓸 때가 됐다.
    Claim,
}

#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    #[error(transparent)]
    Refused(#[from] FtRefusal),
    #[error("the VM is gone or is not fault tolerant")]
    NoRecord,
    /// 썼는지 모를 수 있다. 다시 부르면 이미 쓴 것은 그대로 돌려준다.
    #[error(transparent)]
    Cluster(#[from] ClusterError),
}

/// 이 노드가 함께 돌리는 VM 하나
#[derive(Debug)]
struct Pair {
    epoch: u64,
    peer: Uuid,
    primary: bool,
    heard: Instant,
    /// 상대에게서 들은 가장 큰 순번
    seq: u64,
}

pub struct FtManager {
    cluster: Arc<Cluster>,
    seq: AtomicU64,
    pairs: Mutex<HashMap<Uuid, Pair>>,
}

impl FtManager {
    pub fn new(cluster: Arc<Cluster>) -> Self {
        // 데몬이 다시 떠도 순번이 앞서게 시각에서 시작한다. 0에서 시작하면 상대가 늦게 온 박동으로 알고 버린다.
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            cluster,
            seq: AtomicU64::new(now.map_or(0, |d| d.as_millis() as u64)),
            pairs: Mutex::default(),
        }
    }

    /// `status`대로 `vm`의 상대를 지켜본다. 회차가 바뀌면 방금 들은 것으로 새로 센다. 이 노드가 짝이 아니면 그만 본다.
    pub fn watch(&self, vm: Uuid, status: &FtStatus) {
        let me = self.cluster.id().0;
        let primary = status.primary == me;
        let peer = match status.secondary {
            Some(peer) if primary => peer,
            Some(secondary) if secondary == me => status.primary,
            _ => return self.unwatch(vm),
        };
        let mut pairs = self.pairs.lock().unwrap();
        if let Some(p) = pairs.get(&vm)
            && (p.epoch, p.peer, p.primary) == (status.epoch, peer, primary)
        {
            return;
        }
        pairs.insert(
            vm,
            Pair {
                epoch: status.epoch,
                peer,
                primary,
                heard: Instant::now(),
                seq: 0,
            },
        );
    }

    pub fn unwatch(&self, vm: Uuid) {
        self.pairs.lock().unwrap().remove(&vm);
    }

    /// 지켜보지 않는 VM은 `None`
    pub fn contact(&self, vm: Uuid) -> Option<Contact> {
        let pairs = self.pairs.lock().unwrap();
        let pair = pairs.get(&vm)?;
        let quiet = pair.heard.elapsed();
        let claim_after = if pair.primary {
            LOST_AFTER
        } else {
            LOST_AFTER + SECONDARY_WAITS
        };
        Some(if quiet < LOST_AFTER {
            Contact::Alive
        } else if quiet < claim_after {
            Contact::Lost
        } else {
            Contact::Claim
        })
    }

    /// `peer`에게 보낼 박동
    pub fn beats_for(&self, peer: Uuid) -> Vec<FtBeat> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let pairs = self.pairs.lock().unwrap();
        let with_peer = pairs.iter().filter(|(_, p)| p.peer == peer);
        with_peer
            .map(|(vm, p)| FtBeat {
                vm: *vm,
                epoch: p.epoch,
                seq,
            })
            .collect()
    }

    /// 짝인 노드가 같은 회차에서 보낸 새 박동만 듣는다.
    pub fn hear(&self, from: Uuid, beats: &[FtBeat]) {
        let mut pairs = self.pairs.lock().unwrap();
        for beat in beats {
            if let Some(p) = pairs.get_mut(&beat.vm)
                && p.peer == from
                && p.epoch == beat.epoch
                && beat.seq > p.seq
            {
                p.seq = beat.seq;
                p.heard = Instant::now();
            }
        }
    }

    /// `epoch`의 기록에 `ev`를 쓴다. 그 사이 다른 쓰기가 있었으면 다시 읽고 판정하므로 두 노드가 함께 불러도 하나만 이긴다. 자기 기록이 이미
    /// 쓰여 있으면(답을 못 받은 앞선 쓰기) 성공이다.
    pub async fn record(&self, vm: Uuid, epoch: u64, ev: FtEvent) -> Result<FtStatus, RecordError> {
        let me = self.cluster.id().0;
        let mut tried = None;
        loop {
            let Some(current) = self.cluster.get::<VmSpec>(vm)? else {
                return Err(RecordError::NoRecord);
            };
            let mut status = current.status;
            let Some(ft) = status.ft.take() else {
                return Err(RecordError::NoRecord);
            };
            // 회차 `epoch`에서 이 상태로 가는 길은 이 노드의 `Claim`뿐이다.
            let won = matches!(ev, FtEvent::Claim { .. })
                && ft.epoch == epoch + 1
                && ft.state == FtState::Solo { node: me };
            if won || tried.as_ref() == Some(&ft) {
                return Ok(ft);
            }
            let next = step(&ft, me, epoch, &ev)?;
            status.ft = Some(next.clone());
            let write = self
                .cluster
                .update_status_checked::<VmSpec>(vm, current.revision, &status);
            match write.await {
                Ok(_) => return Ok(next),
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { actual, .. })) => {
                    tried = Some(next);
                    self.cluster.wait_revision(actual, CATCH_UP).await?;
                }
                Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {
                    return Err(RecordError::NoRecord);
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

#[async_trait]
impl FtSource for FtManager {
    async fn beat(&self, from: Uuid, beats: Vec<FtBeat>) -> Vec<FtBeat> {
        self.hear(from, &beats);
        self.beats_for(from)
    }
}
