//! 계량 곁 장부(계획 87-2, 설계 §4·§5·§6): `{data_dir}/metering.redb`. Raft 상태가 아니다 — 스냅샷에 실리지 않고
//! `cluster.redb`와 따로 연다. 투표 멤버·learner마다 한 벌이고 모두 같은 로그를 같은 차례로 적용하므로 같은 내용이다.
//!
//! - **할당 사건**: 상태 머신이 엔트리를 적용할 때 VM·볼륨의 앞 값과 새 값의 청구 모양([`orbivisor_types::metering`])을
//!   견주어 바뀌었을 때만 사건 하나를 낸다([`Batch`]). 열쇠는 (주체 종류, 주체, Raft index)라 다시 적용해도 같은 줄을
//!   덮어쓴다(정확히 한 번). 사건 시각은 리더가 찍은 `meta.at_ms`를 주체마다 앞 사건보다 작지 않게 올린 것이다.
//! - **책갈피**: 곁 장부가 어디까지 적용했는지는 `cluster.redb`의 메타 키 하나([`KEY_BOOKMARK`] — 장부 인스턴스·index·리더
//!   시계)에 적용과 같은 거래로 둔다. 사건이 없는 묶음은 곁 장부를 열지 않는다(묶음마다 fsync 하나 더 하지 않음). 스냅샷을
//!   설치하면 책갈피가 뒤처져 다음 적용이 빈 구간을 알아채고(`gaps`), 이웃 구성원에서 그 구간이 만든 줄을 받아 메운다.
//! - **보존**: 구성원마다 하루 한 번(노드 로컬 일) 시간 칸을 날 합으로 접고, 오래된 사건·날 합을 지운다 — 주체마다 기간
//!   앞의 마지막 사건은 남긴다(지금 모양의 근거).
//! - **크기**(설계 §4.3): 줄이 작아(사건 ~200 B, 시간 칸 날 줄 ~1 KiB 미만) redb가 풀린 페이지를 다시 쓴다. 큰 값 하나를
//!   다시 쓰는 일(계획 79의 스냅샷 본문)이 없다.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use orbivisor_types::history::ChangeMeta;
use orbivisor_types::metering::{
    EventKind, GpuUsage, MeterEvent, MeteringSettings, Power, Quality, Shape, SubjectKind,
    UsageSlot, UsageTotals, VmSpecView, VmStatusView, VmView, VolumeSpecView, VolumeView, diff,
    fold_day, shape_of, volume_shape,
};
use orbivisor_types::resource::Kind;
use orbivisor_types::settings::SETTINGS_NAME;
use redb::backends::InMemoryBackend;
use redb::{
    Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, Table, TableDefinition,
    WriteTransaction,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::{StoreError, get_json, put_json};
use crate::types::{Command, RawResource, Rejection};
use crate::watch::WatchEvent;

/// 곁 장부 파일 이름(`data_dir` 아래)
pub const METERING_FILE: &str = "metering.redb";
/// 곁 장부 형식 판. 모르는 판이면 파일을 옆으로 치우고 새로 만든다(이웃에서 다시 받는다 — 설계 §8.3).
pub const LEDGER_VERSION: u32 = 1;

/// 사건: (주체 종류, 주체, Raft index) → (시각 ms, lz4로 줄인 `MeterEvent` JSON)
const EVENTS: TableDefinition<(u8, u128, u64), (u64, &[u8])> = TableDefinition::new("events");
/// 사건의 index 차례(메우기·보존): (Raft index, 주체 종류, 주체) → 시각 ms
const EVENT_SEQ: TableDefinition<(u64, u8, u128), u64> = TableDefinition::new("event_seq");
/// 주체 색인: (주체 종류, 주체) → `SubjectInfo` JSON
const SUBJECTS: TableDefinition<(u8, u128), &[u8]> = TableDefinition::new("subjects");
/// 시간 칸: (UTC 날, VM) → 그 날의 칸들(varint + lz4). 날이 앞이라 쓰기가 뒤에 붙어(B-트리 잎이 꽉 참) 보존도 날 범위
/// 하나로 지운다. VM 하나의 한 해는 날마다 한 번 찾는다(365번).
const USAGE_DAY: TableDefinition<(u32, u128), &[u8]> = TableDefinition::new("usage_day");
/// 시간 칸의 index 차례(메우기 — 계획 87-3): (그 칸들을 쓴 Raft index, UTC 날) → (). 메우기가 구간의 엔트리가 쓴 날만
/// 훑는다(날 줄 전체를 훑지 않는다). 보존이 날 줄을 접을 때 함께 지운다.
const USAGE_SEQ: TableDefinition<(u64, u32), ()> = TableDefinition::new("usage_seq");
/// 날 합(보존 기간이 지난 시간 칸을 접은 것): (UTC 날, VM) → `UsageTotals` varint 묶음
const USAGE_DAILY: TableDefinition<(u32, u128), &[u8]> = TableDefinition::new("usage_daily");
/// 메타: 판·인스턴스·빈 구간·켜진 구간·마지막 보존 정리
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");

const KEY_VERSION: &str = "version";
const KEY_INSTANCE: &str = "instance";
const KEY_GAPS: &str = "gaps";
const KEY_LOST: &str = "lost";
const KEY_ACTIVE: &str = "active";
const KEY_PRUNED_DAY: &str = "pruned_day";

/// `cluster.redb` 메타 표의 책갈피 키
pub(crate) const KEY_BOOKMARK: &str = "metering_bookmark";

/// 노드 시계가 리더 시계와 이보다 더 다르면 그 `Meter`의 칸에 `clock_skew`를 단다(설계 §5.1)
pub const CLOCK_SKEW_MS: u64 = 60_000;

/// 보존 정리 한 번(거래 하나)이 지우거나 접는 줄 수 상한 — 저장소 스레드를 오래 잡지 않는다
pub const PRUNE_BUDGET: usize = 2_000;

/// 곁 장부가 적용한 위치(`cluster.redb` 메타 — 적용과 같은 거래로 커밋된다)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Bookmark {
    /// 이 책갈피를 쓴 곁 장부(파일을 치우고 새로 만들었으면 다르다)
    #[serde(default)]
    instance: Uuid,
    /// 마지막으로 본 Raft index
    #[serde(default)]
    index: u64,
    /// 지금까지 본 리더 시각의 최대(출처 없는 엔트리의 시각)
    #[serde(default)]
    clock_ms: u64,
}

/// 주체 하나의 요약(목록·찾기용 — 사건에서 다시 셀 수 있다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectInfo {
    pub first_at: u64,
    pub last_at: u64,
    pub last_index: u64,
    pub last_kind: EventKind,
    pub name: String,
}

/// 계량이 켜져 있던 Raft·시각 구간(끄면 닫는다 — 질의가 그 밖을 빈 구간으로 본다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveRange {
    pub from_index: u64,
    pub from_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_index: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
}

/// 저장된 시간 칸: 칸 + 그 칸을 쓴 엔트리의 Raft index(메우기가 구간으로 찾는다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSlot {
    pub slot: UsageSlot,
    pub raft_index: u64,
}

/// 메우기 쪽 하나(노드 사이 RPC `ReadMeteringRange`의 답)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MeteringPage {
    /// 그 구간에서 열리거나 닫힌 켜진 구간(첫 쪽에만)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active: Vec<ActiveRange>,
    pub events: Vec<MeterEvent>,
    /// (VM, 날, 그 날의 칸 전부) — 받는 쪽은 칸 열쇠로 합친다
    pub usage: Vec<(Uuid, u32, Vec<StoredSlot>)>,
    /// 다음 쪽(없으면 끝)
    pub next: Option<MeteringCursor>,
    /// 답한 구성원 자기 장부에도 없는 부분 구간(첫 쪽에만 — 부분 메우기를 청했을 때)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<(u64, u64)>,
}

/// 메우기 쪽의 이어 읽기 자리
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum MeteringCursor {
    /// 사건: 이 (index, 종류, 주체) 다음부터
    Events { index: u64, kind: u8, subject: Uuid },
    /// 시간 칸: 이 (VM, 날) 다음부터
    Usage { vm: Uuid, day: u32 },
}

/// 질의 읽기 하나(계획 87-4, [`Ledger::read`] — 노드 사이 RPC `ReadLedger`도 같은 모양)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "read", rename_all = "snake_case")]
pub enum LedgerRead {
    /// 주체 요약 전체와 빈 구간·켜진 구간
    Subjects,
    /// 주체들의 사건(Raft index 차례)
    Events { kind: SubjectKind, ids: Vec<Uuid> },
    /// UTC 날 `[from_day, to_day]`의 시간 칸(`vms`가 비면 모든 VM), `after` 다음부터
    Usage {
        from_day: u32,
        to_day: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        vms: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<(u32, Uuid)>,
    },
    /// UTC 날 `[from_day, to_day]`의 날 합(보존이 접은 날)
    Daily {
        from_day: u32,
        to_day: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        vms: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<(u32, Uuid)>,
    },
}

/// 질의 읽기의 답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "read", rename_all = "snake_case")]
pub enum LedgerReply {
    Subjects {
        /// 답한 구성원이 적용한 Raft index(내보내기 머리 `Orbivisor-Metering-Index`)
        index: u64,
        state: LedgerState,
        subjects: Vec<(SubjectKind, Uuid, SubjectInfo)>,
    },
    Events {
        events: Vec<(Uuid, Vec<MeterEvent>)>,
    },
    Usage {
        rows: Vec<(u32, Uuid, Vec<UsageSlot>)>,
        next: Option<(u32, Uuid)>,
    },
    Daily {
        rows: Vec<(u32, Uuid, UsageTotals)>,
        next: Option<(u32, Uuid)>,
    },
}

/// 곁 장부의 빈 구간·켜진 구간(진단·질의)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerState {
    pub instance: Uuid,
    pub gaps: Vec<(u64, u64)>,
    pub active: Vec<ActiveRange>,
    /// 어느 구성원에게도 없어 메울 수 없던 구간(그 구간의 사건·시간 칸이 장부에 없다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<(u64, u64)>,
}

/// 장부 요약과 그때의 적용 위치(계획 87 발견 2 — 구성원끼리 견준다: 같은 `index`면 `digest`가 같아야 한다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerDigest {
    /// 요약을 잡은 순간 이 구성원이 적용한 Raft index
    pub index: u64,
    /// [`Ledger::digest`]
    pub digest: u64,
    /// 아직 메우지 못한 빈 구간(있으면 요약이 다를 수 있다)
    pub gaps: Vec<(u64, u64)>,
    /// 어느 구성원에게도 없어 메울 수 없던 구간
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<(u64, u64)>,
}

/// 보존 정리 한 번의 결과
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneReport {
    pub folded_days: usize,
    pub deleted_daily: usize,
    pub deleted_events: usize,
    pub deleted_subjects: usize,
    /// 한도에 닿아 남은 일이 있다(다시 부른다)
    pub more: bool,
}

/// 곁 장부
pub struct Ledger {
    db: Database,
    instance: Uuid,
}

impl Ledger {
    /// 파일을 연다(없으면 만든다). 모르는 판이면 옆으로 치우고(`metering.redb.v{판}-{ms}`) 새로 만든다 — 장부는 이웃에서
    /// 다시 받을 수 있고 클러스터를 멈출 까닭이 아니다.
    /// redb 페이지 캐시는 `cache_bytes`다(redb 기본 1 GiB는 파일이 자라는 만큼 RSS를 쥔다 — 2026-12-12 soak 힙 프로파일).
    pub fn open(path: &Path, cache_bytes: usize) -> Result<Self, StoreError> {
        let create = || Database::builder().set_cache_size(cache_bytes).create(path);
        match Self::init(create()?) {
            Err(StoreError::UnsupportedSchema { found }) => {
                let aside = PathBuf::from(format!("{}.v{found}-{}", path.display(), now_ms()));
                tracing::warn!(found, aside = %aside.display(), "the metering ledger has an unknown format; moving it aside and starting a new one (it is filled again from another member)");
                std::fs::rename(path, &aside).map_err(|e| StoreError::Db(e.into()))?;
                Self::init(create()?)
            }
            other => other,
        }
    }

    /// 메모리에만 두는 장부(시험·메모리 저장소)
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Database::builder().create_with_backend(InMemoryBackend::new())?)
    }

    fn init(db: Database) -> Result<Self, StoreError> {
        let txn = db.begin_write()?;
        let instance;
        {
            txn.open_table(EVENTS)?;
            txn.open_table(EVENT_SEQ)?;
            txn.open_table(SUBJECTS)?;
            txn.open_table(USAGE_DAY)?;
            txn.open_table(USAGE_SEQ)?;
            txn.open_table(USAGE_DAILY)?;
            let mut meta = txn.open_table(META)?;
            match get_json::<u32>(&meta, KEY_VERSION)? {
                None => put_json(&mut meta, KEY_VERSION, &LEDGER_VERSION)?,
                Some(LEDGER_VERSION) => {}
                Some(found) => return Err(StoreError::UnsupportedSchema { found }),
            }
            instance = match get_json::<Uuid>(&meta, KEY_INSTANCE)? {
                Some(id) => id,
                None => {
                    let id = Uuid::new_v4();
                    put_json(&mut meta, KEY_INSTANCE, &id)?;
                    id
                }
            };
        }
        txn.commit()?;
        Ok(Self { db, instance })
    }

    pub fn instance(&self) -> Uuid {
        self.instance
    }

    /// 빈 구간·켜진 구간
    pub fn state(&self) -> Result<LedgerState, StoreError> {
        let txn = self.db.begin_read()?;
        let meta = txn.open_table(META)?;
        Ok(LedgerState {
            instance: self.instance,
            gaps: get_json(&meta, KEY_GAPS)?.unwrap_or_default(),
            active: get_json(&meta, KEY_ACTIVE)?.unwrap_or_default(),
            lost: get_json(&meta, KEY_LOST)?.unwrap_or_default(),
        })
    }

    /// 주체 하나의 사건(Raft index 차례)
    pub fn events_of(&self, kind: SubjectKind, id: Uuid) -> Result<Vec<MeterEvent>, StoreError> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(EVENTS)?;
        let k = (kind.code(), id.as_u128());
        let mut out = Vec::new();
        for item in table.range((k.0, k.1, 0)..=(k.0, k.1, u64::MAX))? {
            let (_, v) = item?;
            out.push(decode_event(v.value().1)?);
        }
        Ok(out)
    }

    /// 주체 요약 전체
    pub fn subjects(&self) -> Result<Vec<(SubjectKind, Uuid, SubjectInfo)>, StoreError> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(SUBJECTS)?;
        let mut out = Vec::new();
        for item in table.iter()? {
            let (k, v) = item?;
            let (kind, id) = k.value();
            if let Some(kind) = SubjectKind::from_code(kind) {
                out.push((
                    kind,
                    Uuid::from_u128(id),
                    serde_json::from_slice(v.value())?,
                ));
            }
        }
        Ok(out)
    }

    /// VM 하나의 날 칸들(시간 칸)
    pub fn usage_of(&self, vm: Uuid, day: u32) -> Result<Vec<StoredSlot>, StoreError> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(USAGE_DAY)?;
        match table.get((day, vm.as_u128()))? {
            Some(v) => decode_slots(v.value()),
            None => Ok(Vec::new()),
        }
    }

    /// VM 하나의 날 합
    pub fn daily_of(&self, vm: Uuid, day: u32) -> Result<Option<UsageTotals>, StoreError> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(USAGE_DAILY)?;
        Ok(match table.get((day, vm.as_u128()))? {
            Some(v) => Some(decode_totals(v.value())?),
            None => None,
        })
    }

    /// 장부 내용의 요약(FNV-1a 64): 사건·시간 칸·날 합·주체. 구성원 셋이 같은 장부인지 견준다.
    pub fn digest(&self) -> Result<u64, StoreError> {
        Self::digest_in(&self.db.begin_read()?)
    }

    /// 읽기 거래 하나(그 순간의 장부)
    pub(crate) fn begin_read(&self) -> Result<redb::ReadTransaction, StoreError> {
        Ok(self.db.begin_read()?)
    }

    /// `txn`이 보는 장부의 요약과 빈 구간
    pub(crate) fn digest_at(
        txn: &redb::ReadTransaction,
        index: u64,
    ) -> Result<LedgerDigest, StoreError> {
        let meta = txn.open_table(META)?;
        Ok(LedgerDigest {
            index,
            digest: Self::digest_in(txn)?,
            gaps: get_json(&meta, KEY_GAPS)?.unwrap_or_default(),
            lost: get_json(&meta, KEY_LOST)?.unwrap_or_default(),
        })
    }

    fn digest_in(txn: &redb::ReadTransaction) -> Result<u64, StoreError> {
        let mut h = Fnv::default();
        for item in txn.open_table(EVENTS)?.iter()? {
            let (k, v) = item?;
            let (a, b, c) = k.value();
            h.feed(&[a]);
            h.feed(&b.to_be_bytes());
            h.feed(&c.to_be_bytes());
            h.feed(&v.value().0.to_be_bytes());
            h.feed(v.value().1);
        }
        for table in [USAGE_DAY, USAGE_DAILY] {
            for item in txn.open_table(table)?.iter()? {
                let (k, v) = item?;
                let (a, b) = k.value();
                h.feed(&a.to_be_bytes());
                h.feed(&b.to_be_bytes());
                h.feed(v.value());
            }
        }
        for item in txn.open_table(SUBJECTS)?.iter()? {
            let (k, v) = item?;
            let (a, b) = k.value();
            h.feed(&[a]);
            h.feed(&b.to_be_bytes());
            h.feed(v.value());
        }
        Ok(h.0)
    }

    /// 시간 칸을 넣는다(칸 열쇠 (VM, 시간, 노드, 인스턴스)로 덮어쓰고 낮은 `rev`는 무시 — `Meter` 명령이 쓴다).
    pub(crate) fn put_usage(
        txn: &WriteTransaction,
        raft_index: u64,
        slots: &[UsageSlot],
    ) -> Result<(), StoreError> {
        let mut days: BTreeMap<(Uuid, u32), Vec<StoredSlot>> = BTreeMap::new();
        for s in slots {
            days.entry((s.vm, orbivisor_types::metering::day_of_hour(s.hour)))
                .or_default()
                .push(StoredSlot {
                    slot: s.clone(),
                    raft_index,
                });
        }
        let mut table = txn.open_table(USAGE_DAY)?;
        let mut seq = txn.open_table(USAGE_SEQ)?;
        for ((vm, day), incoming) in days {
            merge_day(&mut table, vm, day, incoming)?;
            seq.insert((raft_index, day), ())?;
        }
        Ok(())
    }

    /// 메우기: Raft index [from, to] 구간이 만든 사건과 시간 칸을 쪽으로(답 하나 `budget` 바이트 안팎)
    pub fn export_range(
        &self,
        from: u64,
        to: u64,
        cursor: Option<MeteringCursor>,
        budget: usize,
    ) -> Result<MeteringPage, StoreError> {
        let txn = self.db.begin_read()?;
        let mut page = MeteringPage::default();
        if cursor.is_none() {
            let active: Vec<ActiveRange> =
                get_json(&txn.open_table(META)?, KEY_ACTIVE)?.unwrap_or_default();
            page.active = active
                .into_iter()
                .filter(|r| {
                    (from..=to).contains(&r.from_index)
                        || r.until_index.is_some_and(|u| (from..=to).contains(&u))
                })
                .collect();
        }
        let mut used = 0usize;
        let events = txn.open_table(EVENTS)?;
        let seq = txn.open_table(EVENT_SEQ)?;
        let usage_from = match cursor {
            Some(MeteringCursor::Usage { vm, day }) => Some((day, vm.as_u128())),
            _ => None,
        };
        if usage_from.is_none() {
            let start = match cursor {
                Some(MeteringCursor::Events {
                    index,
                    kind,
                    subject,
                }) => (index, kind, subject.as_u128()),
                _ => (from, 0, 0),
            };
            let skip_first = cursor.is_some();
            for (n, item) in seq.range(start..=(to, u8::MAX, u128::MAX))?.enumerate() {
                let (k, _) = item?;
                let (index, kind, subject) = k.value();
                if n == 0 && skip_first {
                    continue;
                }
                if let Some(v) = events.get((kind, subject, index))? {
                    let bytes = v.value().1;
                    used += bytes.len() * 3;
                    page.events.push(decode_event(bytes)?);
                }
                if used >= budget {
                    page.next = Some(MeteringCursor::Events {
                        index,
                        kind,
                        subject: Uuid::from_u128(subject),
                    });
                    return Ok(page);
                }
            }
        }
        // 시간 칸: 그 구간의 엔트리가 쓴 날(`usage_seq`)의 줄 가운데 그 구간의 칸이 든 것(받는 쪽은 칸 열쇠로 합친다 — 더
        // 받아도 같다)
        let usage = txn.open_table(USAGE_DAY)?;
        let mut days = BTreeSet::new();
        for item in txn
            .open_table(USAGE_SEQ)?
            .range((from, 0u32)..=(to, u32::MAX))?
        {
            days.insert(item?.0.value().1);
        }
        for day in days {
            use std::ops::Bound;
            let start = match usage_from {
                Some((d, _)) if d > day => continue,
                Some((d, vm)) if d == day => Bound::Excluded((day, vm)),
                _ => Bound::Included((day, 0u128)),
            };
            for item in usage.range((start, Bound::Included((day, u128::MAX))))? {
                let (k, v) = item?;
                let (day, vm) = k.value();
                let slots = decode_slots(v.value())?;
                if slots.iter().any(|s| (from..=to).contains(&s.raft_index)) {
                    used += v.value().len() * 8;
                    page.usage.push((Uuid::from_u128(vm), day, slots));
                }
                if used >= budget {
                    page.next = Some(MeteringCursor::Usage {
                        vm: Uuid::from_u128(vm),
                        day,
                    });
                    return Ok(page);
                }
            }
        }
        Ok(page)
    }

    /// 메우기로 받은 쪽을 넣는다(열쇠로 덮어씀 — 몇 번 받아도 같다). 받은 사건의 주체 요약을 다시 센다.
    pub fn import(&self, page: &MeteringPage) -> Result<(), StoreError> {
        let txn = self.db.begin_write()?;
        {
            let mut events = txn.open_table(EVENTS)?;
            let mut seq = txn.open_table(EVENT_SEQ)?;
            let mut subjects = txn.open_table(SUBJECTS)?;
            let mut touched = BTreeSet::new();
            for e in &page.events {
                let kind = e.shape.subject_kind().code();
                let key = (kind, e.subject.as_u128(), e.raft_index);
                events.insert(key, (e.at_ms, encode_event(e)?.as_slice()))?;
                seq.insert((e.raft_index, kind, e.subject.as_u128()), e.at_ms)?;
                touched.insert((kind, e.subject.as_u128()));
            }
            for (kind, subject) in touched {
                refresh_subject(&events, &mut subjects, kind, subject)?;
            }
            let mut usage = txn.open_table(USAGE_DAY)?;
            let mut usage_seq = txn.open_table(USAGE_SEQ)?;
            for (vm, day, slots) in &page.usage {
                for s in slots {
                    usage_seq.insert((s.raft_index, *day), ())?;
                }
                merge_day(&mut usage, *vm, *day, slots.clone())?;
            }
            if !page.active.is_empty() {
                let mut meta = txn.open_table(META)?;
                let mut active: Vec<ActiveRange> = get_json(&meta, KEY_ACTIVE)?.unwrap_or_default();
                for r in &page.active {
                    active.retain(|o| o.from_index != r.from_index);
                    active.push(*r);
                }
                active.sort_by_key(|r| r.from_index);
                put_json(&mut meta, KEY_ACTIVE, &active)?;
            }
        }
        txn.commit()?;
        Ok(())
    }

    /// 다 메운 빈 구간을 지운다.
    pub fn close_gap(&self, from: u64, to: u64) -> Result<(), StoreError> {
        self.settle_gap((from, to), &[], &[])
    }

    /// 빈 구간 `gap`을 메우기 결과로 바꾼다(거래 하나): `gap`을 지우고, 아직 메우지 못한 `remaining`은 빈 구간으로, 어느
    /// 구성원에게도 없던 `lost`는 잃은 구간으로 둔다(둘 다 겹치는 구간과 합친다).
    pub fn settle_gap(
        &self,
        gap: (u64, u64),
        remaining: &[(u64, u64)],
        lost: &[(u64, u64)],
    ) -> Result<(), StoreError> {
        let txn = self.db.begin_write()?;
        {
            let mut meta = txn.open_table(META)?;
            let mut gaps: Vec<(u64, u64)> = get_json(&meta, KEY_GAPS)?.unwrap_or_default();
            gaps.retain(|g| *g != gap);
            gaps.extend_from_slice(remaining);
            put_json(&mut meta, KEY_GAPS, &merge_ranges(gaps))?;
            if !lost.is_empty() {
                let mut all: Vec<(u64, u64)> = get_json(&meta, KEY_LOST)?.unwrap_or_default();
                all.extend_from_slice(lost);
                put_json(&mut meta, KEY_LOST, &merge_ranges(all))?;
            }
        }
        txn.commit()?;
        Ok(())
    }

    /// 보존 정리(설계 §4.3): `now_ms` 기준 시간 칸 보존이 지난 날을 날 합으로 접고, 사건·날 합 보존이 지난 것을 지운다 —
    /// 주체마다 기간 앞의 마지막 사건은 남기고(지금 모양의 근거), 마지막 사건이 지우기이고 그것도 지났으면 주체를 지운다.
    /// 한 번에 [`PRUNE_BUDGET`]줄까지(남으면 `more`).
    pub fn prune(
        &self,
        now_ms: u64,
        settings: MeteringSettings,
    ) -> Result<PruneReport, StoreError> {
        let settings = settings.effective();
        let mut report = PruneReport::default();
        let fold_before = orbivisor_types::metering::utc_day(
            now_ms.saturating_sub(settings.hourly_retention_ms()),
        );
        let cutoff_ms = now_ms.saturating_sub(settings.retention_ms());
        let daily_before = orbivisor_types::metering::utc_day(cutoff_ms);
        let mut budget = PRUNE_BUDGET;
        let txn = self.db.begin_write()?;
        {
            let mut usage = txn.open_table(USAGE_DAY)?;
            let mut daily = txn.open_table(USAGE_DAILY)?;
            // 1. 시간 칸 → 날 합(보존 앞의 날 줄, 오래된 날부터)
            let old: Vec<(u32, u128)> = usage
                .range((0u32, 0u128)..(fold_before, 0u128))?
                .take(budget + 1)
                .map(|r| r.map(|(k, _)| k.value()))
                .collect::<Result<_, _>>()?;
            for key in old {
                if budget == 0 {
                    report.more = true;
                    break;
                }
                budget -= 1;
                let slots = match usage.remove(key)? {
                    Some(v) => decode_slots(v.value())?,
                    None => continue,
                };
                let mut total = fold_day(slots.iter().map(|s| &s.slot));
                if let Some(prev) = daily.get(key)? {
                    total.add(&decode_totals(prev.value())?);
                }
                daily.insert(key, encode_totals(&total).as_slice())?;
                report.folded_days += 1;
            }
            // 접은 날의 index 차례 줄(날 줄보다 훨씬 적다 — 노드마다 시간당 하나)
            let mut usage_seq = txn.open_table(USAGE_SEQ)?;
            let mut old = Vec::new();
            for item in usage_seq.iter()? {
                let key = item?.0.value();
                if key.1 < fold_before {
                    old.push(key);
                }
            }
            for key in old {
                usage_seq.remove(key)?;
            }
            // 2. 날 합 보존
            let old: Vec<(u32, u128)> = daily
                .range((0u32, 0u128)..(daily_before, 0u128))?
                .take(budget + 1)
                .map(|r| r.map(|(k, _)| k.value()))
                .collect::<Result<_, _>>()?;
            for key in old {
                if budget == 0 {
                    report.more = true;
                    break;
                }
                budget -= 1;
                daily.remove(key)?;
                report.deleted_daily += 1;
            }
            // 3. 사건 보존(index 차례로 앞에서 — 시각이 기한 안인 첫 줄에서 멈춘다). 남기는 근거(주체마다 기한 앞의 마지막 사건)는
            // 주체마다 많아야 하나라 주체 수만큼 더 훑으면 그 뒤의 지울 줄에 늘 닿는다(리뷰 1 — 앞에 쌓인 근거가 보존을 막던 것).
            let mut events = txn.open_table(EVENTS)?;
            let mut seq = txn.open_table(EVENT_SEQ)?;
            let mut subj = txn.open_table(SUBJECTS)?;
            let scan = budget.max(1) + subj.len()? as usize;
            let old: Vec<(u64, u8, u128)> = seq
                .iter()?
                .take_while(|r| r.as_ref().is_ok_and(|(_, at)| at.value() < cutoff_ms))
                .take(scan)
                .map(|r| r.map(|(k, _)| k.value()))
                .collect::<Result<_, _>>()?;
            for (index, kind, subject) in old {
                if budget == 0 {
                    report.more = true;
                    break;
                }
                let next_at = events
                    .range((kind, subject, index + 1)..=(kind, subject, u64::MAX))?
                    .next()
                    .transpose()?
                    .map(|(_, v)| v.value().0);
                let last_kind = match events.get((kind, subject, index))? {
                    Some(v) => decode_event(v.value().1)?.kind,
                    None => continue,
                };
                let remove = match next_at {
                    // 뒤 사건도 기한 앞이면 이것은 근거가 아니다.
                    Some(at) => at < cutoff_ms,
                    // 마지막 사건: 지운 주체만 지운다(살아 있는 주체의 지금 모양은 남긴다).
                    None => last_kind == EventKind::Deleted,
                };
                if !remove {
                    continue;
                }
                budget -= 1;
                events.remove((kind, subject, index))?;
                seq.remove((index, kind, subject))?;
                report.deleted_events += 1;
                if next_at.is_none() {
                    subj.remove((kind, subject))?;
                    report.deleted_subjects += 1;
                    // 지운 VM의 날 합은 지우기 앞의 날뿐이라 위 2.가 이미 지웠다(기한 앞).
                } else {
                    refresh_subject(&events, &mut subj, kind, subject)?;
                }
            }
            if !report.more {
                let mut meta = txn.open_table(META)?;
                put_json(
                    &mut meta,
                    KEY_PRUNED_DAY,
                    &orbivisor_types::metering::utc_day(now_ms),
                )?;
            }
        }
        txn.commit()?;
        Ok(report)
    }

    /// 마지막으로 보존 정리를 끝낸 UTC 날
    pub fn pruned_day(&self) -> Result<Option<u32>, StoreError> {
        let txn = self.db.begin_read()?;
        get_json(&txn.open_table(META)?, KEY_PRUNED_DAY)
    }

    /// 질의 읽기(계획 87-4 — 설계 §7). 시간 칸·날 합은 답이 `budget` 바이트(JSON 견적)를 넘으면 줄 경계에서 끊고 `next`로
    /// 이어 읽게 한다(노드 사이 RPC의 한 쪽). 사건은 고른 주체 전부(부르는 쪽이 주체를 나눠 묻는다).
    pub fn read(&self, req: &LedgerRead, budget: usize) -> Result<LedgerReply, StoreError> {
        let txn = self.db.begin_read()?;
        match req {
            LedgerRead::Subjects => {
                let meta = txn.open_table(META)?;
                let state = LedgerState {
                    instance: self.instance,
                    gaps: get_json(&meta, KEY_GAPS)?.unwrap_or_default(),
                    active: get_json(&meta, KEY_ACTIVE)?.unwrap_or_default(),
                    lost: get_json(&meta, KEY_LOST)?.unwrap_or_default(),
                };
                let table = txn.open_table(SUBJECTS)?;
                let mut subjects = Vec::new();
                for item in table.iter()? {
                    let (k, v) = item?;
                    let (kind, id) = k.value();
                    if let Some(kind) = SubjectKind::from_code(kind) {
                        subjects.push((
                            kind,
                            Uuid::from_u128(id),
                            serde_json::from_slice(v.value())?,
                        ));
                    }
                }
                Ok(LedgerReply::Subjects {
                    index: 0,
                    state,
                    subjects,
                })
            }
            LedgerRead::Events { kind, ids } => {
                let table = txn.open_table(EVENTS)?;
                let code = kind.code();
                let mut events = Vec::with_capacity(ids.len());
                for id in ids {
                    let k = id.as_u128();
                    let mut list = Vec::new();
                    for item in table.range((code, k, 0)..=(code, k, u64::MAX))? {
                        list.push(decode_event(item?.1.value().1)?);
                    }
                    events.push((*id, list));
                }
                Ok(LedgerReply::Events { events })
            }
            LedgerRead::Usage {
                from_day,
                to_day,
                vms,
                after,
            } => {
                let table = txn.open_table(USAGE_DAY)?;
                let mut rows = Vec::new();
                let next = scan_days(
                    &table,
                    (*from_day, *to_day),
                    vms,
                    *after,
                    budget,
                    |day, vm, bytes| {
                        let slots: Vec<UsageSlot> =
                            decode_slots(bytes)?.into_iter().map(|s| s.slot).collect();
                        let size = slots.len() * SLOT_JSON_BYTES;
                        rows.push((day, vm, slots));
                        Ok(size)
                    },
                )?;
                Ok(LedgerReply::Usage { rows, next })
            }
            LedgerRead::Daily {
                from_day,
                to_day,
                vms,
                after,
            } => {
                let table = txn.open_table(USAGE_DAILY)?;
                let mut rows = Vec::new();
                let next = scan_days(
                    &table,
                    (*from_day, *to_day),
                    vms,
                    *after,
                    budget,
                    |day, vm, bytes| {
                        rows.push((day, vm, decode_totals(bytes)?));
                        Ok(SLOT_JSON_BYTES)
                    },
                )?;
                Ok(LedgerReply::Daily { rows, next })
            }
        }
    }

    /// 파일 크기를 재는 시험용 쓰기(사건 하나)
    #[cfg(test)]
    fn write_events(&self, events: &[MeterEvent]) -> Result<(), StoreError> {
        self.import(&MeteringPage {
            events: events.to_vec(),
            ..MeteringPage::default()
        })
    }
}

/// 시간 칸 하나의 JSON 견적(바이트 예산 셈)
const SLOT_JSON_BYTES: usize = 480;

/// 날 범위 `[from, to]`의 줄을 (날, VM) 차례로 `after` 다음부터 훑는다. `vms`가 있으면 그 VM만(날마다 찾음). `take`가 줄의
/// 견적 바이트를 돌려주고, 합이 `budget`을 넘으면 그 줄 뒤에서 멈춰 다음 자리를 돌려준다.
fn scan_days(
    table: &impl ReadableTable<(u32, u128), &'static [u8]>,
    (from, to): (u32, u32),
    vms: &[Uuid],
    after: Option<(u32, Uuid)>,
    budget: usize,
    mut take: impl FnMut(u32, Uuid, &[u8]) -> Result<usize, StoreError>,
) -> Result<Option<(u32, Uuid)>, StoreError> {
    use std::ops::Bound;
    if from > to {
        return Ok(None);
    }
    let mut used = 0usize;
    let start = match after {
        Some((d, vm)) => Bound::Excluded((d, vm.as_u128())),
        None => Bound::Included((from, 0u128)),
    };
    if vms.is_empty() {
        for item in table.range((start, Bound::Included((to, u128::MAX))))? {
            let (k, v) = item?;
            let (day, vm) = k.value();
            used += take(day, Uuid::from_u128(vm), v.value())?;
            if used >= budget {
                return Ok(Some((day, Uuid::from_u128(vm))));
            }
        }
        return Ok(None);
    }
    let mut sorted: Vec<u128> = vms.iter().map(|v| v.as_u128()).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let first = after.map_or(from, |(d, _)| d);
    for day in first..=to {
        for vm in &sorted {
            if let Some((d, a)) = after
                && (day, *vm) <= (d, a.as_u128())
            {
                continue;
            }
            if let Some(v) = table.get((day, *vm))? {
                used += take(day, Uuid::from_u128(*vm), v.value())?;
                if used >= budget {
                    return Ok(Some((day, Uuid::from_u128(*vm))));
                }
            }
        }
    }
    Ok(None)
}

/// 날 줄 하나에 칸들을 합친다: 같은 칸 열쇠(시간, 노드, 인스턴스)면 `rev`가 같거나 높은 것이 이긴다.
fn merge_day(
    table: &mut Table<(u32, u128), &'static [u8]>,
    vm: Uuid,
    day: u32,
    incoming: Vec<StoredSlot>,
) -> Result<(), StoreError> {
    let key = (day, vm.as_u128());
    let mut slots = match table.get(key)? {
        Some(v) => decode_slots(v.value())?,
        None => Vec::new(),
    };
    for s in incoming {
        let k = (s.slot.hour, s.slot.node, s.slot.instance);
        match slots
            .iter_mut()
            .find(|o| (o.slot.hour, o.slot.node, o.slot.instance) == k)
        {
            Some(o) if s.slot.rev >= o.slot.rev => *o = s,
            Some(_) => {}
            None => slots.push(s),
        }
    }
    slots.sort_by_key(|s| (s.slot.hour, s.slot.node, s.slot.instance));
    table.insert(key, encode_slots(&slots).as_slice())?;
    Ok(())
}

/// 주체 요약을 그 주체의 사건에서 다시 쓴다(사건이 없으면 지운다).
fn refresh_subject(
    events: &impl ReadableTable<(u8, u128, u64), (u64, &'static [u8])>,
    subjects: &mut Table<(u8, u128), &'static [u8]>,
    kind: u8,
    subject: u128,
) -> Result<(), StoreError> {
    let all = (kind, subject, 0)..=(kind, subject, u64::MAX);
    let first = events
        .range(all.clone())?
        .next()
        .transpose()?
        .map(|(_, v)| v.value().0);
    let last = match events.range(all)?.next_back().transpose()? {
        Some((k, v)) => Some((k.value().2, decode_event(v.value().1)?)),
        None => None,
    };
    match (first, last) {
        (Some(first_at), Some((index, e))) => {
            let info = SubjectInfo {
                first_at,
                last_at: e.at_ms,
                last_index: index,
                last_kind: e.kind,
                name: shape_name(&e.shape).to_string(),
            };
            subjects.insert((kind, subject), serde_json::to_vec(&info)?.as_slice())?;
        }
        _ => {
            subjects.remove((kind, subject))?;
        }
    }
    Ok(())
}

fn shape_name(s: &Shape) -> &str {
    match s {
        Shape::Vm(v) => &v.name,
        Shape::Volume(v) => &v.name,
    }
}

fn encode_event(e: &MeterEvent) -> Result<Vec<u8>, StoreError> {
    Ok(lz4_flex::compress_prepend_size(&serde_json::to_vec(e)?))
}

fn decode_event(bytes: &[u8]) -> Result<MeterEvent, StoreError> {
    let raw = lz4_flex::decompress_size_prepended(bytes)
        .map_err(|e| StoreError::Json(serde::de::Error::custom(format!("metering event: {e}"))))?;
    Ok(serde_json::from_slice(&raw)?)
}

// ---- 시간 칸 부호(varint — 칸 하나 ~40~80 B, 날 줄은 lz4로 줄인다) ----

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *buf.get(*pos)?;
        *pos += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// 날 줄: [판 1][칸 수] 그리고 칸마다 [시간·노드(16)·인스턴스·rev·raft_index·값 열하나·품질]. 전력 칸(계획 93-3)이 하나라도
/// 있으면 판 2이고 칸마다 품질 뒤에 `energy_mwh`·`co2_mg`가 붙는다(없으면 판 1 바이트 그대로). GPU 시간(계획 94)이 하나라도
/// 있으면 판 3이고 전력 칸 뒤에 GPU 줄([`put_gpu`])이 붙는다(기능 `gpu`가 모든 노드에 있을 때만 쓰이므로 앞 판은 보지 않는다).
fn encode_slots(slots: &[StoredSlot]) -> Vec<u8> {
    let gpu = slots.iter().any(|s| !s.slot.gpu.is_empty());
    let energy = gpu
        || slots
            .iter()
            .any(|s| has_energy(s.slot.energy_mwh, s.slot.co2_mg));
    let mut out = Vec::with_capacity(slots.len() * 64);
    out.push(if gpu {
        3
    } else if energy {
        2
    } else {
        1
    });
    put_varint(&mut out, slots.len() as u64);
    for s in slots {
        let u = &s.slot;
        put_varint(&mut out, u.hour);
        out.extend_from_slice(u.node.as_bytes());
        put_varint(&mut out, u.instance);
        put_varint(&mut out, u64::from(u.rev));
        put_varint(&mut out, s.raft_index);
        for v in [
            u.cpu_ns,
            u.disk_read_bytes,
            u.disk_write_bytes,
            u.disk_read_ops,
            u.disk_write_ops,
            u.net_rx_bytes,
            u.net_tx_bytes,
            u.net_rx_packets,
            u.net_tx_packets,
            u.measured_ms,
            u64::from(u.quality.0),
        ] {
            put_varint(&mut out, v);
        }
        if energy {
            put_varint(&mut out, u.energy_mwh);
            put_varint(&mut out, u.co2_mg);
        }
        if gpu {
            put_gpu(&mut out, &u.gpu);
        }
        // 칸의 VM은 줄 열쇠에 있다 — 받는 쪽이 채운다(아래 decode).
        out.extend_from_slice(u.vm.as_bytes());
    }
    lz4_flex::compress_prepend_size(&out)
}

fn decode_slots(bytes: &[u8]) -> Result<Vec<StoredSlot>, StoreError> {
    let bad = || StoreError::Json(serde::de::Error::custom("metering usage row is damaged"));
    let raw = lz4_flex::decompress_size_prepended(bytes).map_err(|_| bad())?;
    let (energy, gpu) = match raw.first() {
        Some(1) => (false, false),
        Some(2) => (true, false),
        Some(3) => (true, true),
        _ => return Err(bad()),
    };
    let mut pos = 1;
    let n = get_varint(&raw, &mut pos).ok_or_else(bad)? as usize;
    let mut out = Vec::with_capacity(n.min(4096));
    let uuid = |raw: &[u8], pos: &mut usize| -> Option<Uuid> {
        let b: [u8; 16] = raw.get(*pos..*pos + 16)?.try_into().ok()?;
        *pos += 16;
        Some(Uuid::from_bytes(b))
    };
    for _ in 0..n {
        let hour = get_varint(&raw, &mut pos).ok_or_else(bad)?;
        let node = uuid(&raw, &mut pos).ok_or_else(bad)?;
        let instance = get_varint(&raw, &mut pos).ok_or_else(bad)?;
        let rev = get_varint(&raw, &mut pos).ok_or_else(bad)? as u32;
        let raft_index = get_varint(&raw, &mut pos).ok_or_else(bad)?;
        let mut v = [0u64; 13];
        for x in &mut v[..if energy { 13 } else { 11 }] {
            *x = get_varint(&raw, &mut pos).ok_or_else(bad)?;
        }
        let gpu = if gpu {
            get_gpu(&raw, &mut pos).ok_or_else(bad)?
        } else {
            Vec::new()
        };
        let vm = uuid(&raw, &mut pos).ok_or_else(bad)?;
        out.push(StoredSlot {
            slot: UsageSlot {
                vm,
                hour,
                node,
                instance,
                rev,
                cpu_ns: v[0],
                disk_read_bytes: v[1],
                disk_write_bytes: v[2],
                disk_read_ops: v[3],
                disk_write_ops: v[4],
                net_rx_bytes: v[5],
                net_tx_bytes: v[6],
                net_rx_packets: v[7],
                net_tx_packets: v[8],
                measured_ms: v[9],
                quality: Quality(v[10] as u16),
                energy_mwh: v[11],
                co2_mg: v[12],
                gpu,
            },
            raft_index,
        });
    }
    Ok(out)
}

/// 날 합: [판 1] 그리고 값 열하나·품질(varint — 보통 40 B 안팎). 전력 칸이 있으면 판 2이고 `energy_mwh`·`co2_mg`가 붙는다.
/// GPU 시간(계획 94)이 있으면 판 3이고 전력 칸 뒤에 GPU 줄([`put_gpu`])이 붙는다.
fn encode_totals(t: &UsageTotals) -> Vec<u8> {
    let gpu = !t.gpu.is_empty();
    let energy = gpu || has_energy(t.energy_mwh, t.co2_mg);
    let mut out = vec![if gpu {
        3
    } else if energy {
        2
    } else {
        1
    }];
    for v in [
        t.cpu_ns,
        t.disk_read_bytes,
        t.disk_write_bytes,
        t.disk_read_ops,
        t.disk_write_ops,
        t.net_rx_bytes,
        t.net_tx_bytes,
        t.net_rx_packets,
        t.net_tx_packets,
        t.measured_ms,
        u64::from(t.quality.0),
    ] {
        put_varint(&mut out, v);
    }
    if energy {
        put_varint(&mut out, t.energy_mwh);
        put_varint(&mut out, t.co2_mg);
    }
    if gpu {
        put_gpu(&mut out, &t.gpu);
    }
    out
}

/// GPU 줄: [수] 그리고 줄마다 [풀 이름 길이·바이트][프로필 없음 0 | 길이+1·바이트][초]
fn put_gpu(out: &mut Vec<u8>, gpu: &[GpuUsage]) {
    put_varint(out, gpu.len() as u64);
    for g in gpu {
        put_varint(out, g.pool.len() as u64);
        out.extend_from_slice(g.pool.as_bytes());
        match &g.profile {
            None => put_varint(out, 0),
            Some(p) => {
                put_varint(out, p.len() as u64 + 1);
                out.extend_from_slice(p.as_bytes());
            }
        }
        put_varint(out, g.seconds);
    }
}

fn get_gpu(buf: &[u8], pos: &mut usize) -> Option<Vec<GpuUsage>> {
    let text = |buf: &[u8], pos: &mut usize, len: usize| -> Option<String> {
        let s = std::str::from_utf8(buf.get(*pos..*pos + len)?)
            .ok()?
            .to_string();
        *pos += len;
        Some(s)
    };
    let n = get_varint(buf, pos)? as usize;
    let mut out = Vec::with_capacity(n.min(64));
    for _ in 0..n {
        let len = get_varint(buf, pos)? as usize;
        let pool = text(buf, pos, len)?;
        let profile = match get_varint(buf, pos)? as usize {
            0 => None,
            len => Some(text(buf, pos, len - 1)?),
        };
        let seconds = get_varint(buf, pos)?;
        out.push(GpuUsage {
            pool,
            profile,
            seconds,
        });
    }
    Some(out)
}

fn has_energy(energy_mwh: u64, co2_mg: u64) -> bool {
    energy_mwh != 0 || co2_mg != 0
}

fn decode_totals(bytes: &[u8]) -> Result<UsageTotals, StoreError> {
    let bad = || StoreError::Json(serde::de::Error::custom("metering daily row is damaged"));
    let (n, gpu) = match bytes.first() {
        Some(1) => (11, false),
        Some(2) => (13, false),
        Some(3) => (13, true),
        _ => return Err(bad()),
    };
    let mut pos = 1;
    let mut v = [0u64; 13];
    for x in &mut v[..n] {
        *x = get_varint(bytes, &mut pos).ok_or_else(bad)?;
    }
    let gpu = if gpu {
        get_gpu(bytes, &mut pos).ok_or_else(bad)?
    } else {
        Vec::new()
    };
    Ok(UsageTotals {
        cpu_ns: v[0],
        disk_read_bytes: v[1],
        disk_write_bytes: v[2],
        disk_read_ops: v[3],
        disk_write_ops: v[4],
        net_rx_bytes: v[5],
        net_tx_bytes: v[6],
        net_rx_packets: v[7],
        net_tx_packets: v[8],
        measured_ms: v[9],
        quality: Quality(v[10] as u16),
        energy_mwh: v[11],
        co2_mg: v[12],
        gpu,
    })
}

#[derive(Default)]
struct Fnv(u64);

impl Fnv {
    fn feed(&mut self, bytes: &[u8]) {
        if self.0 == 0 {
            self.0 = 0xcbf2_9ce4_8422_2325;
        }
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// 계량이 리더 시각을 받게 쌀 쓰기: 출처를 달지 않은 VM·볼륨 status 쓰기
pub(crate) fn metered_status(command: &Command) -> bool {
    matches!(
        command,
        Command::UpdateStatus {
            kind: Kind::Vm | Kind::Volume,
            ..
        } | Command::UpdateStatusIf {
            kind: Kind::Vm | Kind::Volume,
            ..
        }
    )
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

// ---- 상태 머신 적용 때 사건 파생 ----

/// 적용 앞의 모양(명령 하나)
pub(crate) enum Pre {
    Vm {
        id: Uuid,
        old: Option<orbivisor_types::metering::BillingShape>,
    },
    Volume {
        id: Uuid,
        old: Option<VolumeView>,
    },
    /// 설정이 바뀔 수 있다(적용 앞의 켜짐 — 뒤에 다시 읽어 견준다)
    Settings {
        was: bool,
    },
}

type Objects<'t> = Table<'t, (&'static str, u128), &'static [u8]>;
type Names<'t> = Table<'t, (&'static str, &'static str), u128>;

/// 저장된 VM 리소스 전체의 보기
#[derive(Deserialize)]
struct VmRow {
    #[serde(default)]
    name: String,
    spec: VmSpecView,
    #[serde(default)]
    status: VmStatusView,
}

#[derive(Deserialize)]
struct VolumeRow {
    #[serde(default)]
    name: String,
    spec: VolumeSpecView,
}

/// 한 적용 묶음 동안의 계량 상태. 사건이 생길 때만 곁 장부 거래를 연다.
pub(crate) struct Batch<'l> {
    ledger: &'l Ledger,
    bookmark: Bookmark,
    /// 계량 켜짐(설정) — 묶음에 한 번 읽고 설정이 바뀌면 다시 읽는다
    enabled: Option<bool>,
    first: bool,
    txn: Option<WriteTransaction>,
}

impl<'l> Batch<'l> {
    pub(crate) fn begin(
        ledger: &'l Ledger,
        meta: &Table<&'static str, &'static [u8]>,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            ledger,
            bookmark: get_json(meta, KEY_BOOKMARK)?.unwrap_or_default(),
            enabled: None,
            first: true,
            txn: None,
        })
    }

    fn txn(&mut self) -> Result<&WriteTransaction, StoreError> {
        if self.txn.is_none() {
            self.txn = Some(self.ledger.db.begin_write()?);
        }
        Ok(self.txn.as_ref().expect("opened above"))
    }

    fn enabled(&mut self, objects: &Objects, names: &Names) -> Result<bool, StoreError> {
        if let Some(e) = self.enabled {
            return Ok(e);
        }
        let e = read_settings(objects, names)?.is_some_and(|s| s.enabled);
        self.enabled = Some(e);
        Ok(e)
    }

    /// 엔트리 하나를 본다: 묶음의 첫 엔트리가 책갈피 바로 다음이 아니면(스냅샷을 설치했다·장부를 새로 만들었다) 빈
    /// 구간을 적는다 — 계량을 켠 적이 있을 때만(켜기 전 구간은 메울 것이 없다).
    pub(crate) fn entry(
        &mut self,
        index: u64,
        change: Option<&ChangeMeta>,
        objects: &Objects,
        names: &Names,
    ) -> Result<(), StoreError> {
        if let Some(m) = change {
            self.bookmark.clock_ms = self.bookmark.clock_ms.max(m.at_ms);
        }
        if std::mem::take(&mut self.first) {
            let from = if self.bookmark.instance != self.ledger.instance {
                1
            } else {
                self.bookmark.index + 1
            };
            if index > from && read_settings(objects, names)?.is_some() {
                let txn = self.txn()?;
                let mut meta = txn.open_table(META)?;
                let mut gaps: Vec<(u64, u64)> = get_json(&meta, KEY_GAPS)?.unwrap_or_default();
                gaps.push((from, index - 1));
                // 다시 합류할 때마다 같은 앞 구간이 또 빈다 — 겹치는 빈 구간과 합친다.
                put_json(&mut meta, KEY_GAPS, &merge_ranges(gaps))?;
                tracing::info!(
                    from,
                    to = index - 1,
                    "the metering ledger missed a range of the log; it will be filled from another member"
                );
            }
            self.bookmark.instance = self.ledger.instance;
        }
        self.bookmark.index = self.bookmark.index.max(index);
        Ok(())
    }

    /// 명령을 적용하기 전: 계량 종류(Vm·Volume)의 앞 값을 쥔다. 볼륨 status 쓰기는 청구 모양과 무관하다.
    pub(crate) fn before(
        &mut self,
        objects: &Objects,
        names: &Names,
        command: &Command,
    ) -> Result<Option<Pre>, StoreError> {
        let Some(kind) = command.kind() else {
            return Ok(None);
        };
        if kind == Kind::Settings {
            return Ok(Some(Pre::Settings {
                was: self.enabled(objects, names)?,
            }));
        }
        if !matches!(kind, Kind::Vm | Kind::Volume) || !self.enabled(objects, names)? {
            return Ok(None);
        }
        let id = match command.inner() {
            Command::Create { resource, .. } => {
                return Ok(Some(match kind {
                    Kind::Vm => Pre::Vm {
                        id: resource.id,
                        old: None,
                    },
                    _ => Pre::Volume {
                        id: resource.id,
                        old: None,
                    },
                }));
            }
            Command::UpdateStatus { .. } | Command::UpdateStatusIf { .. }
                if kind == Kind::Volume =>
            {
                return Ok(None);
            }
            Command::UpdateSpec { id, .. }
            | Command::UpdateStatus { id, .. }
            | Command::UpdateStatusIf { id, .. }
            | Command::Delete { id, .. } => *id,
            Command::Meter { .. } => return Ok(None),
            Command::Attributed { .. } => unreachable!("inner() unwraps attributed commands"),
        };
        let Some(bytes) = objects.get((kind.as_str(), id.as_u128()))? else {
            return Ok(None);
        };
        Ok(Some(match kind {
            Kind::Vm => Pre::Vm {
                id,
                old: match serde_json::from_slice::<VmRow>(bytes.value()) {
                    Ok(row) => Some(vm_shape(&row_view(row), names)?),
                    Err(e) => {
                        tracing::warn!(vm = %id, error = %e, "metering cannot read a VM");
                        return Ok(None);
                    }
                },
            },
            _ => Pre::Volume {
                id,
                old: match serde_json::from_slice::<VolumeRow>(bytes.value()) {
                    Ok(row) => Some(VolumeView {
                        name: row.name,
                        spec: row.spec,
                    }),
                    Err(e) => {
                        tracing::warn!(volume = %id, error = %e, "metering cannot read a volume");
                        return Ok(None);
                    }
                },
            },
        }))
    }

    /// 명령을 적용한 뒤: 새 모양과 견주어 바뀌었으면 사건을 낸다. 설정이 바뀌었으면 켜짐을 다시 읽고, 켜졌으면 모든 VM·
    /// 볼륨의 `baseline`을 낸다(설계 C15).
    pub(crate) fn after(
        &mut self,
        objects: &Objects,
        names: &Names,
        pre: Option<Pre>,
        result: &Result<WatchEvent, Rejection>,
        index: u64,
        change: Option<&ChangeMeta>,
    ) -> Result<(), StoreError> {
        let (Some(pre), Ok(event)) = (pre, result) else {
            return Ok(());
        };
        let new = match event {
            WatchEvent::Put { resource, .. } => Some(resource),
            _ => None,
        };
        match pre {
            Pre::Settings { was } => {
                self.enabled = None;
                let settings = read_settings(objects, names)?;
                let now = settings.is_some_and(|s| s.enabled);
                if now != was {
                    self.toggle(objects, names, index, now, change)?;
                }
            }
            Pre::Vm { id, old } => {
                let new = match new.map(vm_view).transpose() {
                    Ok(v) => v.map(|v| vm_shape(&v, names)).transpose()?,
                    Err(e) => {
                        tracing::warn!(vm = %id, error = %e, "metering cannot read a VM");
                        return Ok(());
                    }
                };
                if let Some(kind) = diff(old.as_ref(), new.as_ref()) {
                    let mut shape = new.or(old).expect("diff saw a shape");
                    if kind == EventKind::Deleted {
                        shape.power = Power::Deleted;
                    }
                    let path = folder_path(objects, shape.folder)?;
                    self.emit(id, index, kind, Shape::Vm(shape), Some(path), change)?;
                }
            }
            Pre::Volume { id, old } => {
                let new = match new
                    .map(|r| {
                        VolumeSpecView::deserialize(&r.spec).map(|spec| VolumeView {
                            name: r.name.clone(),
                            spec,
                        })
                    })
                    .transpose()
                {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!(volume = %id, error = %e, "metering cannot read a volume");
                        return Ok(());
                    }
                };
                // 볼륨 모양은 spec·이름에서만 온다 — 같으면 풀을 찾지 않는다.
                if old == new {
                    return Ok(());
                }
                let old = old.map(|v| vol_shape(&v, objects, names)).transpose()?;
                let new = new.map(|v| vol_shape(&v, objects, names)).transpose()?;
                if let Some(kind) = diff(old.as_ref(), new.as_ref()) {
                    let shape = new.or(old).expect("diff saw a shape");
                    self.emit(id, index, kind, Shape::Volume(shape), None, change)?;
                }
            }
        }
        Ok(())
    }

    /// 계량 켜기·끄기: 켜진 구간을 적고, 켜면 지금 있는 VM·볼륨 모두의 `baseline`을 낸다.
    fn toggle(
        &mut self,
        objects: &Objects,
        names: &Names,
        index: u64,
        on: bool,
        change: Option<&ChangeMeta>,
    ) -> Result<(), StoreError> {
        let at = change
            .map(|m| m.at_ms)
            .filter(|at| *at > 0)
            .unwrap_or(self.bookmark.clock_ms);
        {
            let txn = self.txn()?;
            let mut meta = txn.open_table(META)?;
            let mut active: Vec<ActiveRange> = get_json(&meta, KEY_ACTIVE)?.unwrap_or_default();
            // 다시 적용이면 같은 index의 것을 바꾼다.
            active.retain(|r| r.from_index != index);
            for r in &mut active {
                if r.until_index == Some(index) {
                    r.until_index = None;
                    r.until_ms = None;
                }
            }
            if on {
                active.push(ActiveRange {
                    from_index: index,
                    from_ms: at,
                    until_index: None,
                    until_ms: None,
                });
            } else if let Some(open) = active.iter_mut().rev().find(|r| r.until_index.is_none()) {
                open.until_index = Some(index);
                open.until_ms = Some(at);
            }
            put_json(&mut meta, KEY_ACTIVE, &active)?;
        }
        self.enabled = Some(on);
        if !on {
            return Ok(());
        }
        let mut shapes = Vec::new();
        for item in objects.range((Kind::Vm.as_str(), 0u128)..=(Kind::Vm.as_str(), u128::MAX))? {
            let (k, v) = item?;
            let id = Uuid::from_u128(k.value().1);
            match serde_json::from_slice::<VmRow>(v.value()) {
                Ok(row) => {
                    let shape = vm_shape(&row_view(row), names)?;
                    let path = folder_path(objects, shape.folder)?;
                    shapes.push((id, Shape::Vm(shape), Some(path)));
                }
                Err(e) => tracing::warn!(vm = %id, error = %e, "metering cannot read a VM"),
            }
        }
        for item in
            objects.range((Kind::Volume.as_str(), 0u128)..=(Kind::Volume.as_str(), u128::MAX))?
        {
            let (k, v) = item?;
            let id = Uuid::from_u128(k.value().1);
            match serde_json::from_slice::<VolumeRow>(v.value()) {
                Ok(row) => {
                    let view = VolumeView {
                        name: row.name,
                        spec: row.spec,
                    };
                    shapes.push((id, Shape::Volume(vol_shape(&view, objects, names)?), None));
                }
                Err(e) => tracing::warn!(volume = %id, error = %e, "metering cannot read a volume"),
            }
        }
        for (id, shape, path) in shapes {
            self.emit(id, index, EventKind::Baseline, shape, path, change)?;
        }
        Ok(())
    }

    /// 사건 하나를 쓴다. 시각 = 리더 시각(없으면 앞서 본 리더 시각, `approx_time`)을 이 주체의 앞 사건(더 작은 index)
    /// 시각보다 작지 않게 — 다시 적용해도 같은 값이다.
    fn emit(
        &mut self,
        subject: Uuid,
        index: u64,
        kind: EventKind,
        shape: Shape,
        folder_path: Option<String>,
        change: Option<&ChangeMeta>,
    ) -> Result<(), StoreError> {
        let (base, approx) = match change {
            Some(m) if m.at_ms > 0 => (m.at_ms, false),
            _ => (self.bookmark.clock_ms, true),
        };
        let code = shape.subject_kind().code();
        let key = (code, subject.as_u128());
        let txn = self.txn()?;
        let mut events = txn.open_table(EVENTS)?;
        let prev_at = events
            .range((key.0, key.1, 0)..(key.0, key.1, index))?
            .next_back()
            .transpose()?
            .map(|(_, v)| v.value().0);
        let at = prev_at.map_or(base, |p| p.max(base));
        let event = MeterEvent {
            subject,
            at_ms: at,
            raft_index: index,
            kind,
            shape,
            folder_path,
            changed_by: change.map(Into::into),
            approx_time: approx,
        };
        events.insert(
            (key.0, key.1, index),
            (at, encode_event(&event)?.as_slice()),
        )?;
        txn.open_table(EVENT_SEQ)?
            .insert((index, key.0, key.1), at)?;
        refresh_subject(&events, &mut txn.open_table(SUBJECTS)?, key.0, key.1)?;
        Ok(())
    }

    /// 사용 칸 명령(`Command::Meter`, 계획 87-3): 곁 장부 거래로 칸을 넣는다(칸 열쇠로 덮어씀·높은 `rev`가 이김). 리더가
    /// 찍은 시각과 노드가 보낸 시각이 [`CLOCK_SKEW_MS`]보다 더 다르면 칸마다 `clock_skew`를 단다(노드 시계로 정시를 잘랐다).
    pub(crate) fn meter(
        &mut self,
        at_ms: u64,
        sent_at_ms: u64,
        mut slots: Vec<UsageSlot>,
        index: u64,
    ) -> Result<(), StoreError> {
        self.bookmark.clock_ms = self.bookmark.clock_ms.max(at_ms);
        if slots.is_empty() {
            return Ok(());
        }
        if at_ms != 0 && at_ms.abs_diff(sent_at_ms) > CLOCK_SKEW_MS {
            for s in &mut slots {
                s.quality = s.quality.with(Quality::CLOCK_SKEW);
            }
        }
        Ledger::put_usage(self.txn()?, index, &slots)
    }

    /// 묶음 끝: 책갈피를 `cluster.redb` 메타에 쓰고(부른 쪽이 그 거래를 커밋한다), 곁 장부 거래가 있으면 먼저 커밋한다
    /// (곁 장부 먼저 → `cluster.redb`: 사이에 죽으면 다시 적용하며 같은 열쇠로 덮어쓴다).
    pub(crate) fn finish(
        self,
        meta: &mut Table<&'static str, &'static [u8]>,
    ) -> Result<(), StoreError> {
        put_json(meta, KEY_BOOKMARK, &self.bookmark)?;
        if let Some(txn) = self.txn {
            txn.commit()?;
        }
        Ok(())
    }
}

fn row_view(row: VmRow) -> VmView {
    VmView {
        name: row.name,
        spec: row.spec,
        status: row.status,
    }
}

fn vm_view(r: &RawResource) -> Result<VmView, serde_json::Error> {
    Ok(VmView {
        name: r.name.clone(),
        spec: VmSpecView::deserialize(&r.spec)?,
        status: if r.status.is_null() {
            VmStatusView::default()
        } else {
            VmStatusView::deserialize(&r.status)?
        },
    })
}

fn vm_shape(
    view: &VmView,
    names: &Names,
) -> Result<orbivisor_types::metering::BillingShape, StoreError> {
    let mut err = None;
    let shape = shape_of(view, |name| {
        match names.get((Kind::Volume.as_str(), name)) {
            Ok(v) => v.map(|v| Uuid::from_u128(v.value())),
            Err(e) => {
                err = Some(e);
                None
            }
        }
    });
    match err {
        Some(e) => Err(e.into()),
        None => Ok(shape),
    }
}

fn vol_shape(
    view: &VolumeView,
    objects: &Objects,
    names: &Names,
) -> Result<orbivisor_types::metering::VolumeShape, StoreError> {
    #[derive(Deserialize)]
    struct Backend {
        kind: String,
    }
    #[derive(Deserialize)]
    struct PoolSpec {
        backend: Backend,
        #[serde(default)]
        folder: Option<Uuid>,
    }
    #[derive(Deserialize)]
    struct PoolRow {
        spec: PoolSpec,
    }
    let pool = match names.get((Kind::StoragePool.as_str(), view.spec.pool.as_str()))? {
        Some(id) => {
            let id = id.value();
            match objects.get((Kind::StoragePool.as_str(), id))? {
                Some(v) => serde_json::from_slice::<PoolRow>(v.value())
                    .ok()
                    .map(|p| (Uuid::from_u128(id), p.spec.backend.kind, p.spec.folder)),
                None => None,
            }
        }
        None => None,
    };
    Ok(volume_shape(view, pool))
}

/// 폴더 경로(`/prod/web`, 루트는 `/`). 깊이 한도(16)를 넘거나 없는 폴더면 거기서 멈춘다.
fn folder_path(objects: &Objects, folder: Option<Uuid>) -> Result<String, StoreError> {
    #[derive(Deserialize)]
    struct FolderSpec {
        name: String,
        #[serde(default)]
        parent: Option<Uuid>,
    }
    #[derive(Deserialize)]
    struct FolderRow {
        spec: FolderSpec,
    }
    let mut parts = Vec::new();
    let mut next = folder;
    while let Some(id) = next {
        if parts.len() > 16 {
            break;
        }
        let Some(v) = objects.get((Kind::Folder.as_str(), id.as_u128()))? else {
            break;
        };
        let Ok(row) = serde_json::from_slice::<FolderRow>(v.value()) else {
            break;
        };
        parts.push(row.spec.name);
        next = row.spec.parent;
    }
    parts.reverse();
    Ok(format!("/{}", parts.join("/")))
}

/// 설정의 계량 칸(없으면 아직 켜지 않음). 모르는 칸이 있어도 읽는다.
fn read_settings(
    objects: &impl ReadableTable<(&'static str, u128), &'static [u8]>,
    names: &impl ReadableTable<(&'static str, &'static str), u128>,
) -> Result<Option<MeteringSettings>, StoreError> {
    #[derive(Deserialize)]
    struct Spec {
        #[serde(default)]
        metering: Option<serde_json::Value>,
    }
    #[derive(Deserialize)]
    struct Row {
        spec: Spec,
    }
    let Some(id) = names.get((Kind::Settings.as_str(), SETTINGS_NAME))? else {
        return Ok(None);
    };
    let id = id.value();
    let Some(v) = objects.get((Kind::Settings.as_str(), id))? else {
        return Ok(None);
    };
    let Ok(row) = serde_json::from_slice::<Row>(v.value()) else {
        return Ok(None);
    };
    Ok(row.spec.metering.map(|m| {
        let get = |k: &str| m.get(k).and_then(serde_json::Value::as_u64);
        let d = MeteringSettings::default();
        MeteringSettings {
            enabled: m
                .get("enabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true),
            hourly_retention_days: get("hourly_retention_days")
                .map_or(d.hourly_retention_days, |n| n as u32),
            retention_years: get("retention_years").map_or(d.retention_years, |n| n as u32),
        }
        .effective()
    }))
}

/// 저장소에서 계량 설정을 읽는다(보존 정리가 쓴다).
pub(crate) fn settings_in(db: &Database) -> Result<Option<MeteringSettings>, StoreError> {
    let txn = db.begin_read()?;
    read_settings(
        &txn.open_table(crate::store::OBJECTS)?,
        &txn.open_table(crate::store::NAMES)?,
    )
}

/// 장부의 redb 페이지 캐시: 클러스터 저장소 캐시의 1/4(8 MiB 이상), 저장소 캐시를 정하지 않았으면 64 MiB. 장부는 몇 분마다
/// 덧붙이고 보고서가 가끔 훑는 파일이라 작아도 된다.
pub(crate) fn ledger_cache_bytes(store_cache_bytes: Option<usize>) -> usize {
    store_cache_bytes.map_or(64 << 20, |b| (b / 4).max(8 << 20))
}

/// 장부를 데이터 디렉터리에서 연다(메모리 저장소면 메모리 장부).
pub(crate) fn open_ledger(
    dir: Option<&Path>,
    cache_bytes: usize,
) -> Result<Arc<Ledger>, StoreError> {
    Ok(Arc::new(match dir {
        Some(dir) => Ledger::open(&dir.join(METERING_FILE), cache_bytes)?,
        None => Ledger::open_in_memory()?,
    }))
}

/// 곁 장부가 적용한 마지막 Raft index: 책갈피가 지금 장부의 것일 때만(장부를 새로 만들었으면 0). 스냅샷을 설치하고 아직
/// 엔트리를 적용하지 않은 구성원은 빈 구간을 아직 적지 않았으니 이것이 Raft 적용 위치보다 뒤처진다.
pub(crate) fn applied_through(db: &Database, ledger: &Ledger) -> Result<u64, StoreError> {
    let txn = db.begin_read()?;
    let b: Bookmark =
        get_json(&txn.open_table(crate::store::META)?, KEY_BOOKMARK)?.unwrap_or_default();
    Ok(if b.instance == ledger.instance {
        b.index
    } else {
        0
    })
}

/// 닫힌 구간들을 차례로 놓고 겹치거나 맞닿은 것을 합친다.
pub fn merge_ranges(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match out.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// `ranges` 가운데 [from, to] 안에 드는 부분(겹치는 것은 합쳐서)
/// 거꾸로 된 구간(`a > b`, 고장 난 구성원이 보낸 것)은 버린다.
pub fn clip_ranges(ranges: &[(u64, u64)], from: u64, to: u64) -> Vec<(u64, u64)> {
    merge_ranges(
        ranges
            .iter()
            .filter(|(a, b)| a <= b && *a <= to && from <= *b)
            .map(|(a, b)| ((*a).max(from), (*b).min(to)))
            .collect(),
    )
}

#[cfg(test)]
mod tests;
