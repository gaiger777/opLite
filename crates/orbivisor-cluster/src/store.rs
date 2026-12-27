//! redb 파일 하나에 Raft 로그와 상태 머신을 함께 저장한다.

use std::path::Path;
use std::sync::Arc;

use orbivisor_types::resource::Kind;
use redb::backends::InMemoryBackend;
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::log_store::LogStore;
use crate::state_machine::StateMachine;
use crate::types::RawResource;
use crate::watch::WatchHub;
use crate::writer::StoreWriter;

/// 저장 형식 버전. redb 파일과 스냅샷에 기록한다. 형식이 바뀌면 올리고 마이그레이션을 추가한다.
pub const SCHEMA_VERSION: u32 = 1;

/// Raft 로그: 인덱스 → 엔트리(JSON)
pub(crate) const LOG: TableDefinition<u64, &[u8]> = TableDefinition::new("raft_log");
/// 메타데이터: 키 → 값(JSON). 키 목록은 아래 `KEY_*` 상수.
pub(crate) const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
/// 리소스: (종류, id) → RawResource(JSON)
pub(crate) const OBJECTS: TableDefinition<(&str, u128), &[u8]> = TableDefinition::new("objects");
/// 이름 색인: (종류, 이름) → id
pub(crate) const NAMES: TableDefinition<(&str, &str), u128> = TableDefinition::new("names");
/// 설정 이력(계획 73): (종류, id, revision) → lz4로 줄인 `HistoryRecord` JSON
pub(crate) const HISTORY: TableDefinition<(&str, u128, u64), &[u8]> =
    TableDefinition::new("history");
/// 이력의 시간 차례: revision → (종류, id, 시각 ms, 줄 바이트). 타임라인·전역 보존 한도가 쓴다.
pub(crate) const HISTORY_SEQ: TableDefinition<u64, (&str, u128, u64, u64)> =
    TableDefinition::new("history_seq");
/// Raft 스냅샷 본문을 [`SNAPSHOT_CHUNK`] 바이트씩 나눈 조각: 차례 → 바이트. 머리는 메타 표의 `KEY_SNAPSHOT`.
///
/// 본문을 값 하나로 두면 redb가 그 크기를 넘는 2의 거듭제곱 연속 블록에 둔다. 스냅샷을 다시 쓸 때마다 옛 블록(지금
/// 것과 앞 durable 커밋이 쥔 것)이 남은 채 새 블록이 필요하고, 풀린 큰 블록은 작은 쓰기가 쪼개 다시 못 쓰며, 설정
/// 이력이 자라 스냅샷이 커질 때마다 파일이 두 배로 자랐다(계획 79 soak — 스냅샷 40 MB에 파일 400 MB). 한 페이지에
/// 들어가는 조각이면 보통 페이지라 풀린 자리를 그대로 다시 쓴다.
pub(crate) const SNAPSHOT: TableDefinition<u32, &[u8]> = TableDefinition::new("snapshot");
/// 스냅샷 조각 크기. redb 페이지(4 KiB) 하나에 둘이 들어간다.
pub(crate) const SNAPSHOT_CHUNK: usize = 2000;

pub(crate) const KEY_SCHEMA_VERSION: &str = "schema_version";
pub(crate) const KEY_VOTE: &str = "vote";
pub(crate) const KEY_COMMITTED: &str = "committed";
pub(crate) const KEY_LAST_PURGED: &str = "last_purged";
pub(crate) const KEY_LAST_APPLIED: &str = "last_applied";
pub(crate) const KEY_LAST_MEMBERSHIP: &str = "last_membership";
/// 스냅샷 머리(`SnapshotMeta`). 본문은 [`SNAPSHOT`] 표.
pub(crate) const KEY_SNAPSHOT: &str = "snapshot";
/// 계획 79 고침 전의 스냅샷 머리·본문(본문이 값 하나). 열 때 [`SNAPSHOT`]으로 옮기고 지운다. 키 이름을 바꾼 것은 앞
/// 판이 이 저장소를 열면 머리만 있고 본문이 없는 스냅샷이 아니라 스냅샷이 없는 것으로 보게 하려는 것이다(openraft가
/// 시작할 때 다시 만든다).
pub(crate) const KEY_LEGACY_SNAPSHOT_META: &str = "snapshot_meta";
pub(crate) const KEY_LEGACY_SNAPSHOT_DATA: &str = "snapshot_data";
/// 이 노드가 무엇으로 참여하는지([`NodeMode`]). 없으면 `Member`다(계획 48 전의 저장소).
pub(crate) const KEY_NODE_MODE: &str = "node_mode";
/// 관찰 노드가 되며 지운 Raft 로그의 마지막 인덱스(지금까지 가장 큰 것). 다시 Raft를 띄우기 전에 여기까지 적용한다
/// ([`enter_observer_mode`]).
pub(crate) const KEY_DROPPED_LOG: &str = "dropped_log";
/// 이력 줄 수와 압축 뒤 바이트 합(계획 73)
pub(crate) const KEY_HISTORY_COUNT: &str = "history_count";
pub(crate) const KEY_HISTORY_BYTES: &str = "history_bytes";

/// 저장소를 어떤 백엔드로 여는지(설계 §6)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NodeMode {
    /// Raft 구성원(투표 멤버·learner)으로 Raft를 띄운다.
    #[default]
    Member,
    /// Raft 밖의 관찰 노드로 투표 멤버 하나를 따른다. Raft 로그는 비어 있다.
    Observer,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Db(#[from] redb::Error),
    #[error("encoding: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported schema version {found} (this build supports {SCHEMA_VERSION})")]
    UnsupportedSchema { found: u32 },
    /// 이 빌드의 redb가 열지 못하는 파일 형식 판(계획 143-1 — 날 redb 오류 대신 할 일을 알린다)
    #[error(
        "this cluster store is in redb file format {found}; this orbivisord cannot open it — \
         install the earlier orbivisord again or follow docs/guide/patching.md"
    )]
    FileFormat { found: u8 },
    #[error("cannot start the store thread: {0}")]
    Thread(std::io::Error),
    #[error("the store thread has stopped")]
    WriterStopped,
    #[error("a store write panicked")]
    WriterPanicked,
    /// 계획된 전환(관찰 노드 ↔ 멤버)으로 물러난 Raft의 상태 머신이 쓰려 했다.
    #[error("the state machine was retired by a mode change")]
    Retired,
    /// 정족수 되살리기(계획 111-4)가 거절했다.
    #[error("{0}")]
    Recover(String),
}

macro_rules! from_redb {
    ($($t:ty),*) => {$(
        impl From<$t> for StoreError {
            fn from(e: $t) -> Self {
                StoreError::Db(e.into())
            }
        }
    )*};
}
from_redb!(
    redb::DatabaseError,
    redb::TransactionError,
    redb::TableError,
    redb::StorageError,
    redb::CommitError
);

/// 노드 하나의 저장소. `log_store()`와 `state_machine()`을 openraft에 넘긴다.
/// 쓰기 트랜잭션은 저장소 스레드(`orbivisor-store`)에서 돈다.
pub struct Store {
    db: Arc<Database>,
    watch: Arc<WatchHub>,
    writer: StoreWriter,
    /// 계량 곁 장부(계획 87). 없으면 상태 머신이 사건을 내지 않는다(저장소만 여는 시험).
    ledger: Option<Arc<crate::metering::Ledger>>,
}

impl Store {
    /// 파일이 없으면 만들고, 있으면 스키마 버전을 확인한다.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::init(Database::create(path).map_err(open_error)?)
    }

    /// [`Store::open`]과 같되 redb 페이지 캐시를 `cache_bytes`로 둔다(redb 기본 1 GiB — 읽고 쓴 페이지가 파일 크기만큼
    /// 메모리에 남는다, 계획 79 리뷰 1).
    pub fn open_with_cache(path: &Path, cache_bytes: usize) -> Result<Self, StoreError> {
        Self::init(
            Database::builder()
                .set_cache_size(cache_bytes)
                .create(path)
                .map_err(open_error)?,
        )
    }

    /// 메모리에만 두는 저장소(fsync 없음, 닫으면 사라짐). 시험용이다: 규모 시험이 한 디스크에 노드 수백 개의
    /// fsync가 몰리지 않게 모든 노드(투표 멤버도)에 쓴다(실제 노드는 디스크가 따로다).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Database::builder().create_with_backend(InMemoryBackend::new())?)
    }

    /// 주어진 redb 백엔드로 연다(시험이 파일 크기를 fsync 없이 잰다).
    #[cfg(test)]
    pub(crate) fn open_with_backend(
        backend: impl redb::StorageBackend,
    ) -> Result<Self, StoreError> {
        Self::init(Database::builder().create_with_backend(backend)?)
    }

    fn init(db: Database) -> Result<Self, StoreError> {
        let txn = db.begin_write()?;
        {
            txn.open_table(LOG)?;
            txn.open_table(OBJECTS)?;
            txn.open_table(NAMES)?;
            // 계획 73의 이력 표는 없으면 만든다(스키마 판은 그대로 — 없던 표는 빈 이력이다).
            txn.open_table(HISTORY)?;
            txn.open_table(HISTORY_SEQ)?;
            let mut meta = txn.open_table(META)?;
            let found: Option<u32> = get_json(&meta, KEY_SCHEMA_VERSION)?;
            match found {
                None => put_json(&mut meta, KEY_SCHEMA_VERSION, &SCHEMA_VERSION)?,
                Some(SCHEMA_VERSION) => {}
                Some(found) => return Err(StoreError::UnsupportedSchema { found }),
            }
            crate::state_machine::migrate_legacy_snapshot(
                &mut meta,
                &mut txn.open_table(SNAPSHOT)?,
            )?;
        }
        txn.commit()?;
        let db = Arc::new(db);
        let applied = last_applied_index(&db)?;
        let writer = StoreWriter::spawn(&db)?;
        Ok(Self {
            db,
            watch: Arc::new(WatchHub::new(applied)),
            writer,
            ledger: None,
        })
    }

    /// 계량 곁 장부를 단다(클러스터가 `cluster.redb` 옆 `metering.redb`로 연다).
    pub fn with_ledger(mut self, ledger: Arc<crate::metering::Ledger>) -> Self {
        self.ledger = Some(ledger);
        self
    }

    pub(crate) fn ledger(&self) -> Option<&Arc<crate::metering::Ledger>> {
        self.ledger.as_ref()
    }

    pub fn log_store(&self) -> LogStore {
        LogStore::new(self.db.clone(), self.writer.clone())
    }

    pub fn state_machine(&self) -> StateMachine {
        StateMachine::new(
            self.db.clone(),
            self.watch.clone(),
            self.writer.clone(),
            self.ledger.clone(),
        )
    }

    pub(crate) fn writer(&self) -> &StoreWriter {
        &self.writer
    }

    pub(crate) fn db(&self) -> &Arc<Database> {
        &self.db
    }

    pub(crate) fn watch_hub(&self) -> &Arc<WatchHub> {
        &self.watch
    }
}

/// 파일을 열 때의 redb 오류. 파일 형식 판을 모르면(옛 형식은 `UpgradeRequired`, 더 새 형식은 `Corrupted`의 문구)
/// [`StoreError::FileFormat`]이다.
fn open_error(e: redb::DatabaseError) -> StoreError {
    match file_format(&e) {
        Some(found) => StoreError::FileFormat { found },
        None => e.into(),
    }
}

fn file_format(e: &redb::DatabaseError) -> Option<u8> {
    match e {
        redb::DatabaseError::UpgradeRequired(found) => Some(*found),
        redb::DatabaseError::Storage(redb::StorageError::Corrupted(msg)) => msg
            .strip_prefix("Expected file format version <= ")?
            .rsplit_once("found ")?
            .1
            .parse()
            .ok(),
        _ => None,
    }
}

/// 닫힌 저장소 파일 하나를 표별 항목 수·저장 바이트와 redb 할당 페이지로 적는다(진단 — soak이 파일이 무엇으로 자라는지
/// 본다). 도는 노드의 파일에는 쓰지 않는다(redb가 한 프로세스만 연다).
pub fn describe_file(path: &Path) -> Result<String, StoreError> {
    use redb::{ReadableTableMetadata, TableHandle};
    use std::fmt::Write;
    let file = std::fs::metadata(path)
        .map_err(|e| StoreError::Db(e.into()))?
        .len();
    let db = Database::open(path)?;
    let mut out = String::new();
    let txn = db.begin_write()?;
    let stats = txn.stats()?;
    let page = stats.page_size() as u64;
    let _ = write!(
        out,
        "file {} KiB, allocated {} KiB, free {} KiB",
        file / 1024,
        stats.allocated_pages() * page / 1024,
        (file / page).saturating_sub(stats.allocated_pages()) * page / 1024,
    );
    txn.abort()?;
    let txn = db.begin_read()?;
    for handle in txn.list_tables()? {
        let table = txn.open_untyped_table(handle.clone())?;
        let s = table.stats()?;
        let _ = write!(
            out,
            "; {} {} rows {} KiB in {} pages",
            handle.name(),
            table.len()?,
            s.stored_bytes() / 1024,
            s.leaf_pages() + s.branch_pages(),
        );
    }
    Ok(out)
}

pub(crate) fn get_json<T: DeserializeOwned>(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    key: &str,
) -> Result<Option<T>, StoreError> {
    match table.get(key)? {
        Some(v) => Ok(Some(serde_json::from_slice(v.value())?)),
        None => Ok(None),
    }
}

pub(crate) fn put_json<T: Serialize>(
    table: &mut redb::Table<&'static str, &'static [u8]>,
    key: &str,
    value: &T,
) -> Result<(), StoreError> {
    table.insert(key, serde_json::to_vec(value)?.as_slice())?;
    Ok(())
}

pub(crate) fn last_applied_index(db: &Database) -> Result<u64, StoreError> {
    let txn = db.begin_read()?;
    let meta = txn.open_table(META)?;
    let applied: Option<openraft::LogId<crate::types::NodeId>> = get_json(&meta, KEY_LAST_APPLIED)?;
    Ok(applied.map_or(0, |l| l.index))
}

/// 저장된 모드. 없으면 `Member`다.
pub(crate) fn read_node_mode(db: &Database) -> Result<NodeMode, StoreError> {
    let txn = db.begin_read()?;
    let meta = txn.open_table(META)?;
    Ok(get_json(&meta, KEY_NODE_MODE)?.unwrap_or_default())
}

/// 관찰 노드가 된다: 한 트랜잭션에서 모드를 `Observer`로 적고 Raft 로그와 저장된 커밋 위치를 지운다. 투표(vote)는
/// 남긴다(다시 투표 멤버가 되어도 같은 임기에 두 번 투표하지 않게). 상태 머신(리소스·`last_applied`·멤버십·스냅샷)은
/// 그대로라 복제본이 그 적용 위치부터 이어 받는다. 커밋 위치를 지우는 것은 다시 Raft를 띄울 때 openraft가 지운
/// 로그를 다시 적용하려 하지 않게 하려는 것이다(없으면 적용 위치를 커밋으로 본다).
///
/// 지운 로그의 마지막 인덱스는 `KEY_DROPPED_LOG`에 남긴다. 리더는 이 노드가 받았다고 답한 로그까지를 진행
/// (`matching`)으로 쥐고, 이 노드가 멤버십에서 빠지기 전에 관찰 노드가 되면 그 진행을 그대로 쥔다. 다시 Raft를 띄운
/// 이 노드의 로그(적용 위치까지)가 그보다 짧으면 openraft 0.9.25 리더가 그것을 로그가 뒤로 간 것으로 본다(디버그
/// 빌드는 `follower log reversion` panic, 그 밖에는 이 노드가 따라잡지 못할 수 있다).
pub(crate) fn enter_observer_mode(db: &Database) -> Result<(), StoreError> {
    let txn = db.begin_write()?;
    {
        let mut meta = txn.open_table(META)?;
        put_json(&mut meta, KEY_NODE_MODE, &NodeMode::Observer)?;
        meta.remove(KEY_COMMITTED)?;
        let mut log = txn.open_table(LOG)?;
        let last = log.last()?.map_or(0, |(index, _)| index.value());
        let dropped = get_json::<u64>(&meta, KEY_DROPPED_LOG)?
            .unwrap_or(0)
            .max(last);
        put_json(&mut meta, KEY_DROPPED_LOG, &dropped)?;
        log.retain(|_, _| false)?;
    }
    txn.commit()?;
    Ok(())
}

/// 관찰 노드가 되며 지운 Raft 로그의 마지막 인덱스. 지운 적이 없으면 0이다.
pub(crate) fn read_dropped_log(db: &Database) -> Result<u64, StoreError> {
    let txn = db.begin_read()?;
    let meta = txn.open_table(META)?;
    Ok(get_json(&meta, KEY_DROPPED_LOG)?.unwrap_or(0))
}

/// 모드를 적는다.
pub(crate) fn write_node_mode(db: &Database, mode: NodeMode) -> Result<(), StoreError> {
    let txn = db.begin_write()?;
    put_json(&mut txn.open_table(META)?, KEY_NODE_MODE, &mode)?;
    txn.commit()?;
    Ok(())
}

pub(crate) fn get_object(
    db: &Database,
    kind: Kind,
    id: Uuid,
) -> Result<Option<RawResource>, StoreError> {
    let txn = db.begin_read()?;
    let objects = txn.open_table(OBJECTS)?;
    match objects.get((kind.as_str(), id.as_u128()))? {
        Some(v) => Ok(Some(serde_json::from_slice(v.value())?)),
        None => Ok(None),
    }
}

pub(crate) fn get_object_by_name(
    db: &Database,
    kind: Kind,
    name: &str,
) -> Result<Option<RawResource>, StoreError> {
    let txn = db.begin_read()?;
    let names = txn.open_table(NAMES)?;
    let Some(id) = names.get((kind.as_str(), name))? else {
        return Ok(None);
    };
    let objects = txn.open_table(OBJECTS)?;
    match objects.get((kind.as_str(), id.value()))? {
        Some(v) => Ok(Some(serde_json::from_slice(v.value())?)),
        None => Ok(None),
    }
}

/// 한 종류의 리소스 전체와, 그 목록이 반영하는 revision(마지막 적용 인덱스).
pub(crate) fn list_objects(
    db: &Database,
    kind: Kind,
) -> Result<(u64, Vec<RawResource>), StoreError> {
    let txn = db.begin_read()?;
    let meta = txn.open_table(META)?;
    let applied: Option<openraft::LogId<crate::types::NodeId>> = get_json(&meta, KEY_LAST_APPLIED)?;
    let objects = txn.open_table(OBJECTS)?;
    let mut out = Vec::new();
    for item in objects.range((kind.as_str(), 0u128)..=(kind.as_str(), u128::MAX))? {
        let (_, v) = item?;
        out.push(serde_json::from_slice(v.value())?);
    }
    Ok((applied.map_or(0, |l| l.index), out))
}

/// 모든 노드(위트니스 포함)가 기능 `feature`를 알린다. 노드가 하나도 없으면(클러스터를 막 만듦) 거짓이다.
pub(crate) fn all_nodes_have(db: &Database, feature: &str) -> Result<bool, StoreError> {
    #[derive(Deserialize)]
    struct Status {
        #[serde(default)]
        features: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Node {
        #[serde(default)]
        status: Option<Status>,
    }
    let txn = db.begin_read()?;
    let objects = txn.open_table(OBJECTS)?;
    let kind = Kind::Node.as_str();
    let mut any = false;
    for item in objects.range((kind, 0u128)..=(kind, u128::MAX))? {
        let (_, v) = item?;
        let node: Node = serde_json::from_slice(v.value())?;
        if !node
            .status
            .is_some_and(|s| s.features.iter().any(|f| f == feature))
        {
            return Ok(false);
        }
        any = true;
    }
    Ok(any)
}

/// 모든 노드가 기능을 알리는지를 잠깐([`FeatureGate::TTL`]) 기억한다. 쓰기마다 노드 목록 전체를 풀면 노드가 많을 때
/// (규모 시험 300) 쓰기 하나에 수 ms가 든다. 기억하는 동안 옛 노드가 새로 합류하는 경합은 확인과 제안이 따로인 지금
/// 규칙(`config-history`)과 같은 종류다.
pub(crate) struct FeatureGate {
    feature: &'static str,
    cached: std::sync::Mutex<Option<(std::time::Instant, bool)>>,
}

impl FeatureGate {
    pub(crate) const TTL: std::time::Duration = std::time::Duration::from_secs(1);

    pub(crate) fn new(feature: &'static str) -> Self {
        Self {
            feature,
            cached: Default::default(),
        }
    }

    pub(crate) fn check(&self, db: &Database) -> Result<bool, StoreError> {
        if let Some((at, v)) = *self.cached.lock().unwrap()
            && at.elapsed() < Self::TTL
        {
            return Ok(v);
        }
        let v = all_nodes_have(db, self.feature)?;
        *self.cached.lock().unwrap() = Some((std::time::Instant::now(), v));
        Ok(v)
    }
}

/// 리소스 하나의 이력(revision 차례). 지운 리소스도 id로 찾는다.
pub(crate) fn history_of(
    db: &Database,
    kind: Kind,
    id: Uuid,
) -> Result<Vec<orbivisor_types::history::HistoryRecord>, StoreError> {
    let txn = db.begin_read()?;
    let table = txn.open_table(HISTORY)?;
    let key = (kind.as_str(), id.as_u128());
    let mut out = Vec::new();
    for item in table.range((key.0, key.1, 0)..=(key.0, key.1, u64::MAX))? {
        let (_, v) = item?;
        out.push(crate::history::decode(v.value())?);
    }
    Ok(out)
}

/// 클러스터 전체 이력을 새것부터: `before`(revision, 그 줄은 빼고) 앞의 줄을 `limit`개까지
pub(crate) fn history_timeline(
    db: &Database,
    before: Option<u64>,
    limit: usize,
) -> Result<Vec<orbivisor_types::history::HistoryRecord>, StoreError> {
    let txn = db.begin_read()?;
    let seq = txn.open_table(HISTORY_SEQ)?;
    let history = txn.open_table(HISTORY)?;
    let end = before.unwrap_or(u64::MAX);
    let mut out = Vec::new();
    for item in seq.range(..end)?.rev() {
        if out.len() >= limit {
            break;
        }
        let (rev, v) = item?;
        let (kind, id, _, _) = v.value();
        // 앞 판으로 내려가면(계획 179) 새 판만 아는 종류의 줄이 남아 있다: 목록에서만 뺀다.
        if Kind::parse(kind).is_some()
            && let Some(bytes) = history.get((kind, id, rev.value()))?
        {
            out.push(crate::history::decode(bytes.value())?);
        }
    }
    Ok(out)
}

/// 이력 줄 수와 압축 뒤 바이트 합
pub(crate) fn history_totals(db: &Database) -> Result<crate::history::HistoryTotals, StoreError> {
    let txn = db.begin_read()?;
    let meta = txn.open_table(META)?;
    Ok(crate::history::HistoryTotals {
        count: get_json(&meta, KEY_HISTORY_COUNT)?.unwrap_or(0),
        bytes: get_json(&meta, KEY_HISTORY_BYTES)?.unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_store_records_schema_version_and_reopens() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("db");
        drop(Store::open(&path).unwrap());
        drop(Store::open(&path).unwrap());
    }

    #[test]
    fn newer_schema_is_refused() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("db");
        drop(Store::open(&path).unwrap());
        {
            let db = Database::create(&path).unwrap();
            let txn = db.begin_write().unwrap();
            put_json(
                &mut txn.open_table(META).unwrap(),
                KEY_SCHEMA_VERSION,
                &99u32,
            )
            .unwrap();
            txn.commit().unwrap();
        }
        assert!(matches!(
            Store::open(&path),
            Err(StoreError::UnsupportedSchema { found: 99 })
        ));
    }

    /// redb 머리의 트랜잭션 칸 둘(64, 64+128바이트)의 파일 형식 판을 바꾸면 할 일을 알리는 문구로 거절한다(계획 143-1).
    #[test]
    fn unknown_file_format_is_explained() {
        for found in [2u8, 9] {
            let dir = tempfile::TempDir::new().unwrap();
            let path = dir.path().join("db");
            drop(Store::open(&path).unwrap());
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[64] = found;
            bytes[64 + 128] = found;
            std::fs::write(&path, bytes).unwrap();
            let err = Store::open(&path).err().expect("refused");
            assert!(
                matches!(err, StoreError::FileFormat { found: f } if f == found),
                "{err}"
            );
            assert!(
                err.to_string().contains(&format!(
                    "redb file format {found}; this orbivisord cannot open it"
                )),
                "{err}"
            );
            assert!(err.to_string().contains("docs/guide/patching.md"));
        }
    }
}
