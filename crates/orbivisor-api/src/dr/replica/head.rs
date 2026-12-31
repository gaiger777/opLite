//! 머리에 쓰기(계획 196 §2.3의 3): 세션이 알린 구역만 읽어 이 클러스터의 볼륨(머리)에 쓴다. 0인 곳은 0 쓰기로 보내 얇은 풀에서
//! 자리를 차지하지 않는다.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use orbivisor_driver::{NbdTarget, Room, Storage};
use orbivisor_store::nbd::{BASE_ALLOCATION, NbdClient, NbdError, STATE_ZERO};
use orbivisor_types::backup_api::{EXTENT_PAGE, ExtentKind, HASH_CHUNK};
use orbivisor_types::disk_key::DiskSecret;
use orbivisor_types::storage::{StoragePool, Volume};
use sha2::{Digest, Sha256};

use super::agent::Round;
use super::source::{HASH_READ, RoundError, SourceSession};
use crate::vmware::cbt;

/// 한 번에 읽는 크기와 동시에 읽는 수
const CHUNK: u64 = 4 << 20;
const READERS: usize = 4;
/// 이보다 가까운 구역은 이어 읽는다(사이의 내용도 같은 시점의 것이라 써도 맞다).
const GAP: u64 = 64 << 10;
/// 0인지 보는 단위
const ZERO_BLOCK: usize = 64 << 10;
/// 미리 물어보는 구역 쪽의 수
const PAGES_AHEAD: usize = 8;
/// 볼륨이 이보다 오래 답하지 않으면 멈춘다.
const STALL: Duration = Duration::from_secs(120);
/// NBD 오류 값(`ENOSPC`)
const NO_SPACE: u32 = 28;

/// 구역 (시작, 길이)들
type Ranges = Vec<(u64, u64)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// 기준 뒤 바뀐 곳만
    Changed,
    /// 방금 만들어 0인 머리에 쓰인 곳만
    Seed,
    /// 머리와 해시를 견주어 다른 조각만
    Compare,
}

/// 쓴 양
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Synced {
    /// 내용이 바뀐 바이트
    pub changed: u64,
    /// 운영 쪽에서 받은 바이트
    pub received: u64,
}

pub(super) struct Head<'a> {
    pub storage: &'a dyn Storage,
    pub qemu_nbd: &'a Path,
    pub socket: PathBuf,
    pub pool: &'a StoragePool,
    pub volume: Volume,
    pub key: Option<DiskSecret>,
}

enum Fail {
    /// 볼륨이 저장소에서 가진 자리가 모자란다.
    NoSpace,
    Round(RoundError),
}

impl From<RoundError> for Fail {
    fn from(e: RoundError) -> Self {
        Fail::Round(e)
    }
}

impl From<NbdError> for Fail {
    fn from(e: NbdError) -> Self {
        match e {
            NbdError::Server { code: NO_SPACE, .. } => Fail::NoSpace,
            e => Fail::Round(RoundError::Retry(format!("cannot write the replica: {e}"))),
        }
    }
}

impl Head<'_> {
    fn failed(&self, what: &str, e: impl std::fmt::Display) -> RoundError {
        RoundError::Retry(format!("cannot {what} volume {:?}: {e}", self.volume.name))
    }

    async fn open(&self) -> Result<(NbdTarget, NbdClient), RoundError> {
        let (id, format) = (self.volume.id, self.volume.spec.format);
        let mut src = self
            .storage
            .volume_source(self.pool, id, format, None)
            .await
            .map_err(|e| self.failed("open", e))?;
        src.key = self.key.clone();
        let opened = async {
            let target = self
                .storage
                .open_target(self.qemu_nbd, &src, &self.socket)
                .await
                .map_err(|e| self.failed("open", e))?;
            match NbdClient::connect(&target.socket, &target.export, &[BASE_ALLOCATION]).await {
                Ok(client) => Ok((target, client)),
                Err(e) => {
                    target.close().await;
                    Err(self.failed("open", e))
                }
            }
        }
        .await;
        if opened.is_err() {
            self.release().await;
        }
        opened
    }

    async fn release(&self) {
        let (id, format) = (self.volume.id, self.volume.spec.format);
        if let Err(e) = self
            .storage
            .release_source(self.pool, id, format, None)
            .await
        {
            tracing::warn!(volume = %self.volume.name, error = %e, "cannot release a replica volume");
        }
    }

    /// 내려 쓰고 닫는다. 자리가 모자랐으면 열려 있는 동안 늘려 보고, 늘렸으면 `None`이다(다시 열어 이어 쓴다).
    async fn close<T>(
        &self,
        target: NbdTarget,
        mut client: NbdClient,
        written: Result<T, Fail>,
    ) -> Result<Option<T>, RoundError> {
        let written = match written {
            Ok(done) => stall(client.flush()).await.map(|()| done),
            Err(e) => Err(e),
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), client.disconnect()).await;
        let (id, format) = (self.volume.id, self.volume.spec.format);
        let room = match &written {
            Err(Fail::NoSpace) => Some(self.storage.make_room(self.pool, id, format).await),
            _ => None,
        };
        target.close().await;
        self.release().await;
        match (written, room) {
            (Ok(done), _) => Ok(Some(done)),
            (Err(Fail::Round(e)), _) => Err(e),
            (Err(Fail::NoSpace), Some(Ok(Room::Grown { .. }))) => Ok(None),
            (Err(Fail::NoSpace), Some(Err(e))) => Err(self.failed("grow", e)),
            (Err(Fail::NoSpace), _) => Err(RoundError::Retry(format!(
                "storage pool {:?} has no room left for volume {:?}",
                self.pool.name, self.volume.name
            ))),
        }
    }

    /// 세션의 디스크 `disk`를 머리에 맞춘다.
    pub async fn sync(
        &self,
        round: &Round<'_>,
        session: &SourceSession,
        disk: usize,
        mode: Mode,
    ) -> Result<Synced, RoundError> {
        let (mut at, mut done) = (0, Synced::default());
        loop {
            let (target, mut client) = self.open().await?;
            let copied = if client.size() < session.size(disk) {
                Err(self
                    .failed("write", "it is smaller than the source disk")
                    .into())
            } else {
                // 운영 쪽이 답하지 않아도 장애 조치가 곧 머리를 받게 놓는다.
                tokio::select! {
                    copied = copy(round, session, disk, mode, &mut client, &mut at, &mut done) => copied,
                    e = round.interrupted() => Err(e.into()),
                    e = round.filled(self.pool) => Err(e.into()),
                }
            };
            if self.close(target, client, copied).await?.is_some() {
                return Ok(done);
            }
        }
    }

    /// 볼륨의 처음부터 `data`를 쓴다.
    pub async fn write(&self, data: &[u8]) -> Result<(), RoundError> {
        loop {
            let (target, mut client) = self.open().await?;
            let written = write(&mut client, 0, data).await;
            if self.close(target, client, written).await?.is_some() {
                return Ok(());
            }
        }
    }
}

async fn stall<T>(done: impl Future<Output = Result<T, NbdError>>) -> Result<T, Fail> {
    match tokio::time::timeout(STALL, done).await {
        Ok(done) => Ok(done?),
        Err(_) => Err(Fail::Round(RoundError::Retry(format!(
            "the replica volume did not answer for {}s",
            STALL.as_secs()
        )))),
    }
}

/// `at`부터 쪽마다 옮긴다. 쪽을 끝낼 때마다 `at`과 `done`을 고치므로, 다시 불러도 끝낸 쪽을 되풀이하지 않는다.
async fn copy(
    round: &Round<'_>,
    session: &SourceSession,
    disk: usize,
    mode: Mode,
    client: &mut NbdClient,
    at: &mut u64,
    done: &mut Synced,
) -> Result<(), Fail> {
    let size = session.size(disk);
    let pages = (*at..size).step_by(EXTENT_PAGE as usize);
    let mut pages = futures_util::stream::iter(pages)
        .map(|at| async move {
            let changed = match mode {
                Mode::Changed => session.extents(disk, ExtentKind::Changed, at).await?,
                _ => Ranges::new(),
            };
            // 바뀐 곳이 없는 쪽에서는 물을 것이 없다.
            let allocated = match mode == Mode::Changed && changed.is_empty() {
                true => Ranges::new(),
                false => session.extents(disk, ExtentKind::Allocated, at).await?,
            };
            Ok::<_, RoundError>((at, changed, allocated))
        })
        .buffered(PAGES_AHEAD);
    while let Some(page) = pages.next().await {
        let (start, changed, allocated) = page?;
        round.check().await?;
        let end = (start + EXTENT_PAGE).min(size);
        let changed = match mode {
            Mode::Changed => changed,
            Mode::Seed => allocated.clone(),
            Mode::Compare => {
                differing(round, session, disk, client, start, end, &allocated).await?
            }
        };
        let (data, zero) = split(&changed, &allocated);
        for (offset, len) in zero {
            round.check().await?;
            stall(client.write_zeroes(offset, len)).await?;
        }
        let data = cbt::coalesce(&data, GAP);
        let mut reads = futures_util::stream::iter(cbt::chunks(&data, CHUNK))
            .map(|(offset, len)| async move {
                round.pace(len as usize).await;
                let bytes = session.read(disk, offset, len as usize).await?;
                Ok::<_, RoundError>((offset, bytes))
            })
            .buffered(READERS);
        while let Some(read) = reads.next().await {
            let (offset, bytes) = read?;
            round.check().await?;
            write(client, offset, &bytes).await?;
        }
        done.changed += cbt::total(&changed);
        done.received += cbt::total(&data);
        *at = end;
    }
    Ok(())
}

async fn write(client: &mut NbdClient, offset: u64, data: &[u8]) -> Result<(), Fail> {
    for (at, len, zero) in runs(data) {
        let to = offset + at as u64;
        match zero {
            true => stall(client.write_zeroes(to, len as u64)).await?,
            false => stall(client.write(to, &data[at..at + len])).await?,
        }
    }
    Ok(())
}

/// `[start, end)`에서 운영 쪽과 머리의 내용이 다른 조각들. 두 쪽 모두 쓰이지 않은 곳은 견주지 않는다.
async fn differing(
    round: &Round<'_>,
    session: &SourceSession,
    disk: usize,
    client: &mut NbdClient,
    start: u64,
    end: u64,
    allocated: &[(u64, u64)],
) -> Result<Ranges, Fail> {
    let mut used = allocated.to_vec();
    if client.has_context(BASE_ALLOCATION) {
        let mut at = start;
        for e in stall(client.extents(BASE_ALLOCATION, start, end - start)).await? {
            if e.flags & STATE_ZERO == 0 {
                used.push((at, e.length));
            }
            at += e.length;
        }
    } else {
        used.push((start, end - start));
    }
    let used = cbt::merge(used, end);
    let mut out = Ranges::new();
    for at in (start..end).step_by(HASH_READ as usize) {
        let to = (at + HASH_READ).min(end);
        if !used.iter().any(|(o, l)| *o < to && o + l > at) {
            continue;
        }
        round.check().await?;
        let (theirs, ours) = tokio::join!(session.hashes(disk, at), hashes(client, at, to));
        for (i, (theirs, ours)) in theirs?.iter().zip(ours?).enumerate() {
            if *theirs != ours {
                let from = at + i as u64 * u64::from(HASH_CHUNK);
                out.push((from, u64::from(HASH_CHUNK).min(to - from)));
            }
        }
    }
    Ok(cbt::merge(out, end))
}

async fn hashes(client: &mut NbdClient, from: u64, to: u64) -> Result<Vec<[u8; 32]>, Fail> {
    let mut out = Vec::new();
    for (at, len) in cbt::chunks(&[(from, to - from)], HASH_CHUNK.into()) {
        out.push(Sha256::digest(stall(client.read(at, len)).await?).into());
    }
    Ok(out)
}

/// `changed`를 쓰인 곳과 0인 곳으로 나눈다. 둘 다 차례대로 겹치지 않는다.
fn split(changed: &[(u64, u64)], allocated: &[(u64, u64)]) -> (Ranges, Ranges) {
    let (mut data, mut zero) = (Ranges::new(), Ranges::new());
    let mut next = 0;
    for &(start, len) in changed {
        let (mut at, end) = (start, start + len);
        while allocated.get(next).is_some_and(|(o, l)| o + l <= at) {
            next += 1;
        }
        for &(o, l) in allocated[next..].iter().take_while(|(o, _)| *o < end) {
            if o > at {
                zero.push((at, o - at));
                at = o;
            }
            let to = (o + l).min(end);
            data.push((at, to - at));
            at = to;
        }
        if at < end {
            zero.push((at, end - at));
        }
    }
    (data, zero)
}

/// `data`를 [`ZERO_BLOCK`]마다 보아 이어지는 0과 0이 아닌 곳으로 나눈다: (시작, 길이, 0인지)
fn runs(data: &[u8]) -> Vec<(usize, usize, bool)> {
    let mut out: Vec<(usize, usize, bool)> = Vec::new();
    for (i, block) in data.chunks(ZERO_BLOCK).enumerate() {
        let zero = cbt::is_zero(block);
        match out.last_mut() {
            Some(last) if last.2 == zero => last.1 += block.len(),
            _ => out.push((i * ZERO_BLOCK, block.len(), zero)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_split_into_data_and_zeroes() {
        let allocated = [(0, 10), (20, 30), (60, 10)];
        assert_eq!(
            split(&[(0, 100)], &allocated),
            (
                vec![(0, 10), (20, 30), (60, 10)],
                vec![(10, 10), (50, 10), (70, 30)]
            )
        );
        // 쓰인 구역 하나를 바뀐 구역 둘이 나누어 갖는다.
        assert_eq!(
            split(&[(5, 1), (25, 5), (40, 15), (200, 5)], &allocated),
            (vec![(5, 1), (25, 5), (40, 10)], vec![(50, 5), (200, 5)])
        );
        assert_eq!(split(&[(3, 4)], &[]), (vec![], vec![(3, 4)]));
        assert_eq!(split(&[], &allocated), (vec![], vec![]));
    }

    #[test]
    fn zero_blocks_are_not_written_as_data() {
        let mut data = vec![0u8; 4 * ZERO_BLOCK + 100];
        data[ZERO_BLOCK + 5] = 1;
        data[2 * ZERO_BLOCK] = 1;
        assert_eq!(
            runs(&data),
            [
                (0, ZERO_BLOCK, true),
                (ZERO_BLOCK, 2 * ZERO_BLOCK, false),
                (3 * ZERO_BLOCK, ZERO_BLOCK + 100, true)
            ]
        );
        assert!(runs(&[]).is_empty());
    }
}
