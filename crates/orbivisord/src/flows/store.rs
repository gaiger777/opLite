//! 노드 로컬 흐름 보관(계획 89-5, 설계 §6.4): `{data_dir}/flows.redb`. Raft 상태도 곁 장부(계획 87)도 아니다 — 이 노드의 수집기가
//! 기록한 칸만 들고, 노드를 잃으면 함께 잃는다(관측 자료). 자체 판 [`STORE_VERSION`]이고 모르는 판이면 옆으로 치우고 새로 만든다.
//!
//! - `flow_hour`: (UTC 시간, VM) → 그 VM·시간의 칸들(varint + lz4). 시간이 앞이라 보존·상한이 오래된 시간부터 범위로 지운다.
//!   VM·시간마다 열쇠 [`MAX_KEYS_PER_VM`]을 넘으면 분 칸과 같이 상대를 /24(/64)로, [`MAX_FOLDED_PER_VM`]을 넘으면 상대 없이 접는다.
//! - `rule_hour`: (UTC 시간, 그룹 꼬리표 이름 48비트) → 규칙 순번마다 허용·막음·막을 뻔함 수와 마지막 시각(맞은 수 질의를 빠르게).
//! - `meta`: 판·파일 상한으로 지운 경계(`truncated_before` — 그 앞을 물으면 답에 알림)·마지막 보존 정리 시간.
//!
//! 쓰기는 수집기의 닫힌 분 칸을 시간 줄에 **더한다**([`FlowStore::add`] — 읽고 합쳐 다시 씀). 분 칸은 60분만 남으므로 시간 칸을 분 칸에서
//! 통째로 다시 만들 수 없다. 크기는 redb가 쓰는 페이지(`allocated_pages`)로 재고, 상한을 넘으면 오래된 시간부터 지운다(풀린 페이지를
//! 다시 쓰므로 파일이 상한 언저리에 머문다).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

use anyhow::Context;
use orbivisor_types::flow::{
    FlowDir, FlowKey, FlowQuery, FlowRecord, FlowRows, HitsAnswer, HitsQuery, MS_PER_HOUR,
    PeerKind, PeerRef, RuleRef, Verdict, VerdictCounts, hour_of,
};
use orbivisor_types::security_group::Cidr;
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use uuid::Uuid;

use super::aggregate::{MAX_FOLDED_PER_VM, MAX_KEYS_PER_VM};

/// 보관 파일 이름(`data_dir` 아래)
pub const FLOWS_FILE: &str = "flows.redb";
/// 보관 형식 판
pub const STORE_VERSION: u32 = 1;
/// 보존 기본(일)·범위(설계 §6.4 — 설정 `[flows] retention_days`)
pub const DEFAULT_RETENTION_DAYS: u32 = 30;
pub const MAX_RETENTION_DAYS: u32 = 90;
/// 파일 상한 기본(MiB — 설정 `[flows] max_mib`)
pub const DEFAULT_MAX_MIB: u64 = 512;
/// VM을 고른 질의가 VM마다 찾는 VM 수 한도(넘으면 시간 범위를 훑으며 거른다)
const PICK_VMS: usize = 64;
/// 상한을 넘었을 때 한 번에 지우는 시간 수 상한(한 차례의 일을 묶는다 — 다음 차례에 이어 지운다)
const CAP_BUDGET: usize = 48;

/// (시간, VM) → 칸들
const FLOW_HOUR: TableDefinition<(u32, u128), &[u8]> = TableDefinition::new("flow_hour");
/// (시간, 그룹 꼬리표 이름) → 규칙 맞은 수
const RULE_HOUR: TableDefinition<(u32, u64), &[u8]> = TableDefinition::new("rule_hour");
/// 메타: 판·잘린 경계·마지막 보존 정리
const META: TableDefinition<&str, u64> = TableDefinition::new("meta");

const KEY_VERSION: &str = "version";
/// 파일 상한으로 이 시간 앞을 지웠다
const KEY_TRUNCATED_BEFORE: &str = "truncated_before";
/// 마지막 보존 정리를 한 시간
const KEY_PRUNED_HOUR: &str = "pruned_hour";

/// 보존·크기 설정
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreLimits {
    pub retention_days: u32,
    pub max_bytes: u64,
}

impl Default for StoreLimits {
    fn default() -> Self {
        Self {
            retention_days: DEFAULT_RETENTION_DAYS,
            max_bytes: DEFAULT_MAX_MIB << 20,
        }
    }
}

/// 보존 정리 한 번의 결과
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// 보존 기간이 지나 지운 시간 줄
    pub expired: usize,
    /// 지운 VM의 시간 줄
    pub deleted_vms: usize,
}

/// 노드 로컬 흐름 보관
pub struct FlowStore {
    db: Database,
    limits: StoreLimits,
}

fn now_ms() -> i64 {
    super::unix_ms()
}

impl FlowStore {
    /// 파일을 연다(없으면 만든다). 모르는 판이면 옆으로 치우고(`flows.redb.v{판}-{ms}`) 새로 만든다 — 관측 자료라 잃어도
    /// 클러스터를 멈출 까닭이 아니다.
    pub fn open(path: &Path, limits: StoreLimits) -> anyhow::Result<Self> {
        let db =
            Database::create(path).with_context(|| format!("cannot open {}", path.display()))?;
        match Self::init(db, limits)? {
            Ok(store) => Ok(store),
            Err(found) => {
                let aside = PathBuf::from(format!("{}.v{found}-{}", path.display(), now_ms()));
                tracing::warn!(found, aside = %aside.display(), "the flow store has an unknown format; moving it aside and starting a new one");
                std::fs::rename(path, &aside)
                    .with_context(|| format!("cannot move {} aside", path.display()))?;
                let db = Database::create(path)?;
                Self::init(db, limits)?
                    .map_err(|found| anyhow::anyhow!("new flow store has format {found}"))
            }
        }
    }

    /// 메모리에만 두는 보관(시험)
    #[cfg(test)]
    pub fn open_in_memory(limits: StoreLimits) -> anyhow::Result<Self> {
        let db = Database::builder().create_with_backend(redb::backends::InMemoryBackend::new())?;
        Self::init(db, limits)?.map_err(|found| anyhow::anyhow!("flow store format {found}"))
    }

    /// 표를 만들고 판을 본다. 모르는 판이면 `Ok(Err(판))`.
    fn init(db: Database, limits: StoreLimits) -> anyhow::Result<Result<Self, u64>> {
        let txn = db.begin_write()?;
        {
            txn.open_table(FLOW_HOUR)?;
            txn.open_table(RULE_HOUR)?;
            let mut meta = txn.open_table(META)?;
            let found = meta.get(KEY_VERSION)?.map(|v| v.value());
            match found {
                None => {
                    meta.insert(KEY_VERSION, u64::from(STORE_VERSION))?;
                }
                Some(v) if v == u64::from(STORE_VERSION) => {}
                Some(v) => {
                    drop(meta);
                    txn.abort()?;
                    return Ok(Err(v));
                }
            }
        }
        txn.commit()?;
        Ok(Ok(Self { db, limits }))
    }

    /// 닫힌 분 칸들을 시간 줄에 더한다(같은 열쇠는 수를 더하고 처음·마지막을 넓힌다). 규칙 맞은 수도 함께.
    pub fn add(&self, cells: &[FlowRecord]) -> anyhow::Result<()> {
        if cells.is_empty() {
            return Ok(());
        }
        let mut by_row: BTreeMap<(u32, u128), Vec<&FlowRecord>> = BTreeMap::new();
        let mut by_rule: BTreeMap<(u32, u64), BTreeMap<u16, VerdictCounts>> = BTreeMap::new();
        for c in cells {
            let hour = hour_of(c.first_ms);
            by_row
                .entry((hour, c.key.vm.as_u128()))
                .or_default()
                .push(c);
            if let RuleRef::Group { group, index } = &c.key.rule
                && let Some(g) = prefix_code(group)
            {
                by_rule
                    .entry((hour, g))
                    .or_default()
                    .entry(*index)
                    .or_default()
                    .add(c.key.verdict, c.count, c.last_ms);
            }
        }
        let txn = self.db.begin_write()?;
        {
            let mut table = txn.open_table(FLOW_HOUR)?;
            for ((hour, vm), new) in by_row {
                let mut row: HashMap<FlowKey, FlowRecord> = match table.get((hour, vm))? {
                    Some(v) => decode_cells(v.value(), Uuid::from_u128(vm), hour)?
                        .into_iter()
                        .map(|c| (c.key.clone(), c))
                        .collect(),
                    None => HashMap::new(),
                };
                for c in new {
                    merge_cell(&mut row, c);
                }
                let mut cells: Vec<FlowRecord> = row.into_values().collect();
                cells.sort_by(|a, b| a.key.cmp(&b.key));
                table.insert((hour, vm), encode_cells(&cells, hour).as_slice())?;
            }
            let mut rules = txn.open_table(RULE_HOUR)?;
            for (key, new) in by_rule {
                let mut counts = match rules.get(key)? {
                    Some(v) => decode_rules(v.value())?,
                    None => BTreeMap::new(),
                };
                for (index, c) in new {
                    counts.entry(index).or_default().merge(&c);
                }
                rules.insert(key, encode_rules(&counts).as_slice())?;
            }
        }
        txn.commit()?;
        Ok(())
    }

    /// 파일 상한으로 지운 경계(이 시각 앞의 시간 칸은 없다). 질의가 그 앞을 물었을 때만
    fn truncated_before(&self, from_hour: u32) -> anyhow::Result<Option<i64>> {
        let txn = self.db.begin_read()?;
        let meta = txn.open_table(META)?;
        Ok(meta
            .get(KEY_TRUNCATED_BEFORE)?
            .map(|v| v.value() as u32)
            .filter(|h| from_hour < *h)
            .map(|h| i64::from(h) * MS_PER_HOUR))
    }

    /// 시간 범위·VM의 칸을 하나씩 `each`에 넘긴다(VM이 비면 모두).
    fn cells(
        &self,
        hours: (u32, u32),
        vms: &[Uuid],
        mut each: impl FnMut(FlowRecord),
    ) -> anyhow::Result<()> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(FLOW_HOUR)?;
        if !vms.is_empty() && vms.len() <= PICK_VMS {
            for hour in hours.0..=hours.1 {
                for vm in vms {
                    if let Some(v) = table.get((hour, vm.as_u128()))? {
                        decode_cells(v.value(), *vm, hour)?
                            .into_iter()
                            .for_each(&mut each);
                    }
                }
            }
            return Ok(());
        }
        let pick: HashSet<u128> = vms.iter().map(|v| v.as_u128()).collect();
        for item in table.range((hours.0, 0u128)..=(hours.1, u128::MAX))? {
            let (k, v) = item?;
            let (hour, vm) = k.value();
            if !pick.is_empty() && !pick.contains(&vm) {
                continue;
            }
            decode_cells(v.value(), Uuid::from_u128(vm), hour)?
                .into_iter()
                .for_each(&mut each);
        }
        Ok(())
    }

    /// 흐름 질의의 시간 칸을 `rows`에 더한다. 파일 상한으로 물은 범위의 앞을 지웠으면 그 경계.
    pub fn read(&self, q: &FlowQuery, rows: &mut FlowRows) -> anyhow::Result<Option<i64>> {
        let hours = (hour_of(q.from_ms), hour_of(q.to_ms));
        if hours.0 > hours.1 {
            return Ok(None);
        }
        self.cells(hours, &q.vms, |c| {
            if q.filter.admits(&c.key) {
                rows.add(q.group_by.row(&c));
            }
        })?;
        self.truncated_before(hours.0)
    }

    /// 규칙 맞은 수: 그룹 규칙은 `rule_hour`에서, 기본 들어오기 막기는 그룹을 건 NIC의 시간 칸에서.
    pub fn hits(&self, q: &HitsQuery) -> anyhow::Result<HitsAnswer> {
        let hours = (hour_of(q.from_ms), hour_of(q.to_ms));
        let mut out = HitsAnswer::default();
        if hours.0 > hours.1 {
            return Ok(out);
        }
        if let Some(g) = prefix_code(&q.group) {
            let txn = self.db.begin_read()?;
            let table = txn.open_table(RULE_HOUR)?;
            for hour in hours.0..=hours.1 {
                if let Some(v) = table.get((hour, g))? {
                    for (index, c) in decode_rules(v.value())? {
                        out.rules.entry(index).or_default().merge(&c);
                    }
                }
            }
        }
        if !q.nics.is_empty() {
            let mut vms: Vec<Uuid> = q.nics.iter().map(|n| n.vm).collect();
            vms.sort();
            vms.dedup();
            self.cells(hours, &vms, |c| {
                if c.key.rule == RuleRef::DefaultIn
                    && q.nics
                        .iter()
                        .any(|n| n.vm == c.key.vm && n.nic == c.key.nic)
                {
                    out.default_in.add(c.key.verdict, c.count, c.last_ms);
                }
            })?;
        }
        out.truncated_before_ms = self.truncated_before(hours.0)?;
        Ok(out)
    }

    /// 보존 정리(하루 한 번 — 마지막 정리 뒤 24시간이 지났거나 `force`): 보존 기간 앞의 시간 줄과, `live`가 있으면 그에 없는(지운)
    /// VM의 시간 줄을 지운다.
    pub fn prune(
        &self,
        now_ms: i64,
        live: Option<&HashSet<Uuid>>,
        force: bool,
    ) -> anyhow::Result<Option<PruneReport>> {
        let now_hour = hour_of(now_ms);
        let txn = self.db.begin_write()?;
        let mut report = PruneReport::default();
        {
            let mut meta = txn.open_table(META)?;
            let last = meta.get(KEY_PRUNED_HOUR)?.map(|v| v.value() as u32);
            if !force && last.is_some_and(|h| now_hour < h + 24) {
                return Ok(None);
            }
            meta.insert(KEY_PRUNED_HOUR, u64::from(now_hour))?;
            let cutoff = now_hour.saturating_sub(self.limits.retention_days * 24);
            let mut table = txn.open_table(FLOW_HOUR)?;
            table.retain_in((0u32, 0u128)..(cutoff, 0u128), |_, _| {
                report.expired += 1;
                false
            })?;
            if let Some(live) = live {
                table.retain(|(_, vm), _| {
                    let keep = live.contains(&Uuid::from_u128(vm));
                    report.deleted_vms += usize::from(!keep);
                    keep
                })?;
            }
            let mut rules = txn.open_table(RULE_HOUR)?;
            rules.retain_in((0u32, 0u64)..(cutoff, 0u64), |_, _| false)?;
        }
        txn.commit()?;
        Ok(Some(report))
    }

    /// redb가 쓰는 바이트(할당한 페이지)
    pub fn used_bytes(&self) -> anyhow::Result<u64> {
        let txn = self.db.begin_write()?;
        let stats = txn.stats()?;
        txn.abort()?;
        Ok(stats.allocated_pages() * stats.page_size() as u64)
    }

    /// 파일 상한: 쓰는 바이트가 상한을 넘으면 상한의 90 % 아래가 될 때까지 가장 오래된 시간부터 지우고(한 차례 [`CAP_BUDGET`]시간까지)
    /// 경계를 `truncated_before`에 둔다. 지운 시간 수.
    pub fn enforce_cap(&self) -> anyhow::Result<usize> {
        let max = self.limits.max_bytes;
        if self.used_bytes()? <= max {
            return Ok(0);
        }
        let mut deleted = 0;
        while deleted < CAP_BUDGET && self.used_bytes()? > max / 10 * 9 {
            let txn = self.db.begin_write()?;
            {
                let mut table = txn.open_table(FLOW_HOUR)?;
                let Some(oldest) = table.first()?.map(|(k, _)| k.value().0) else {
                    break;
                };
                table.retain_in((oldest, 0u128)..=(oldest, u128::MAX), |_, _| false)?;
                let mut rules = txn.open_table(RULE_HOUR)?;
                rules.retain_in((0u32, 0u64)..=(oldest, u64::MAX), |_, _| false)?;
                let mut meta = txn.open_table(META)?;
                meta.insert(KEY_TRUNCATED_BEFORE, u64::from(oldest) + 1)?;
            }
            txn.commit()?;
            deleted += 1;
        }
        if deleted > 0 {
            tracing::warn!(
                hours = deleted,
                max_mib = max >> 20,
                "the flow store reached its size limit; deleted the oldest hours"
            );
        }
        Ok(deleted)
    }
}

/// 그룹 꼬리표 이름(소문자 16진수 12자) → 48비트 수
fn prefix_code(group: &str) -> Option<u64> {
    (group.len() == 12)
        .then(|| u64::from_str_radix(group, 16).ok())
        .flatten()
}

fn code_prefix(code: u64) -> String {
    format!("{code:012x}")
}

/// 시간 줄에 칸 하나를 더한다(열쇠 상한을 넘으면 상대를 접는다 — 분 칸과 같은 규칙).
fn merge_cell(row: &mut HashMap<FlowKey, FlowRecord>, c: &FlowRecord) {
    let mut key = c.key.clone();
    let mut folded = c.folded;
    if !row.contains_key(&key) && row.len() >= MAX_KEYS_PER_VM {
        folded = true;
        key.peer = key.peer.and_then(|p| {
            let wide = if p.addr.is_ipv4() { 24 } else { 64 };
            Cidr::network(p.addr, p.prefix.min(wide))
        });
        if !row.contains_key(&key) && row.len() >= MAX_FOLDED_PER_VM {
            key.peer = None;
        }
    }
    match row.get_mut(&key) {
        Some(cell) => {
            cell.count += c.count;
            cell.first_ms = cell.first_ms.min(c.first_ms);
            if c.last_ms >= cell.last_ms && c.peer_ref.is_some() && !cell.folded {
                cell.peer_ref = c.peer_ref.clone();
            }
            cell.last_ms = cell.last_ms.max(c.last_ms);
            cell.sampled |= c.sampled;
            cell.folded |= folded;
            if cell.folded {
                cell.peer_ref = None;
            }
        }
        None => {
            row.insert(
                key.clone(),
                FlowRecord {
                    key,
                    count: c.count,
                    first_ms: c.first_ms,
                    last_ms: c.last_ms,
                    peer_ref: if folded { None } else { c.peer_ref.clone() },
                    sampled: c.sampled,
                    folded,
                },
            );
        }
    }
}

// ---- 칸 부호(varint + lz4 — 칸 하나 ~15~40 B, 상대 VM id가 있으면 +16) ----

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

fn get_bytes<'a>(buf: &'a [u8], pos: &mut usize, n: usize) -> Option<&'a [u8]> {
    let b = buf.get(*pos..*pos + n)?;
    *pos += n;
    Some(b)
}

fn verdict_code(v: Verdict) -> u8 {
    match v {
        Verdict::Allow => 0,
        Verdict::Deny => 1,
        Verdict::WouldDeny => 2,
        Verdict::Observe => 3,
    }
}

fn verdict_of(code: u8) -> Verdict {
    match code {
        0 => Verdict::Allow,
        1 => Verdict::Deny,
        2 => Verdict::WouldDeny,
        _ => Verdict::Observe,
    }
}

fn peer_kind_code(k: PeerKind) -> u8 {
    match k {
        PeerKind::Vm => 0,
        PeerKind::VmHidden => 1,
        PeerKind::Lb => 2,
        PeerKind::LbMonitor => 3,
        PeerKind::Router => 4,
        PeerKind::Node => 5,
        PeerKind::External => 6,
        PeerKind::ExternalPrivate => 7,
        PeerKind::Unknown => 255,
    }
}

fn peer_kind_of(code: u8) -> PeerKind {
    match code {
        0 => PeerKind::Vm,
        1 => PeerKind::VmHidden,
        2 => PeerKind::Lb,
        3 => PeerKind::LbMonitor,
        4 => PeerKind::Router,
        5 => PeerKind::Node,
        6 => PeerKind::External,
        7 => PeerKind::ExternalPrivate,
        _ => PeerKind::Unknown,
    }
}

/// 시간 줄: [판 1][칸 수] 그리고 칸마다
/// [NIC][표시: 방향 1·판정 2·sampled 1·folded 1·상대 2(없음·v4·v6)·풀린 상대 1][상대 주소·접두사][프로토콜][포트]
/// [규칙: 0 그룹(6바이트 + 순번)·1 default-in·2 default-out·3 missing·4 observe][수][처음 − 시간 시작][마지막 − 처음]
/// [풀린 상대: 종류·있음(id 1·nic 2)·id 16·nic]. 칸의 VM은 줄 열쇠에 있다.
fn encode_cells(cells: &[FlowRecord], hour: u32) -> Vec<u8> {
    let base = i64::from(hour) * MS_PER_HOUR;
    let mut out = Vec::with_capacity(cells.len() * 24 + 8);
    out.push(1);
    put_varint(&mut out, cells.len() as u64);
    for c in cells {
        let k = &c.key;
        put_varint(&mut out, u64::from(k.nic));
        let peer_bits: u8 = match k.peer.map(|p| p.addr) {
            None => 0,
            Some(IpAddr::V4(_)) => 1,
            Some(IpAddr::V6(_)) => 2,
        };
        let flags = u8::from(k.dir == FlowDir::Out)
            | (verdict_code(k.verdict) << 1)
            | (u8::from(c.sampled) << 3)
            | (u8::from(c.folded) << 4)
            | (peer_bits << 5)
            | (u8::from(c.peer_ref.is_some()) << 7);
        out.push(flags);
        if let Some(p) = k.peer {
            match p.addr {
                IpAddr::V4(a) => out.extend_from_slice(&a.octets()),
                IpAddr::V6(a) => out.extend_from_slice(&a.octets()),
            }
            out.push(p.prefix);
        }
        out.push(k.proto);
        put_varint(&mut out, u64::from(k.port));
        match &k.rule {
            RuleRef::Group { group, index } => {
                out.push(0);
                let code = prefix_code(group).unwrap_or(0);
                out.extend_from_slice(&code.to_be_bytes()[2..]);
                put_varint(&mut out, u64::from(*index));
            }
            RuleRef::DefaultIn => out.push(1),
            RuleRef::DefaultOut => out.push(2),
            RuleRef::Missing => out.push(3),
            RuleRef::Observe => out.push(4),
        }
        put_varint(&mut out, c.count);
        put_varint(&mut out, (c.first_ms - base).max(0) as u64);
        put_varint(&mut out, (c.last_ms - c.first_ms).max(0) as u64);
        if let Some(r) = &c.peer_ref {
            out.push(peer_kind_code(r.kind));
            out.push(u8::from(r.id.is_some()) | (u8::from(r.nic.is_some()) << 1));
            if let Some(id) = r.id {
                out.extend_from_slice(id.as_bytes());
            }
            if let Some(nic) = r.nic {
                put_varint(&mut out, u64::from(nic));
            }
        }
    }
    lz4_flex::compress_prepend_size(&out)
}

fn decode_cells(bytes: &[u8], vm: Uuid, hour: u32) -> anyhow::Result<Vec<FlowRecord>> {
    let bad = || anyhow::anyhow!("flow store row ({hour}, {vm}) is damaged");
    let raw = lz4_flex::decompress_size_prepended(bytes).map_err(|_| bad())?;
    if raw.first() != Some(&1) {
        return Err(bad());
    }
    let base = i64::from(hour) * MS_PER_HOUR;
    let mut pos = 1;
    let n = get_varint(&raw, &mut pos).ok_or_else(bad)? as usize;
    let mut out = Vec::with_capacity(n.min(MAX_FOLDED_PER_VM));
    for _ in 0..n {
        let cell = (|| -> Option<FlowRecord> {
            let nic = u16::try_from(get_varint(&raw, &mut pos)?).ok()?;
            let flags = *raw.get(pos)?;
            pos += 1;
            let peer = match (flags >> 5) & 3 {
                0 => None,
                1 => {
                    let b: [u8; 4] = get_bytes(&raw, &mut pos, 4)?.try_into().ok()?;
                    let prefix = *get_bytes(&raw, &mut pos, 1)?.first()?;
                    Some(Cidr::network(IpAddr::V4(Ipv4Addr::from(b)), prefix)?)
                }
                2 => {
                    let b: [u8; 16] = get_bytes(&raw, &mut pos, 16)?.try_into().ok()?;
                    let prefix = *get_bytes(&raw, &mut pos, 1)?.first()?;
                    Some(Cidr::network(IpAddr::V6(Ipv6Addr::from(b)), prefix)?)
                }
                _ => return None,
            };
            let proto = *get_bytes(&raw, &mut pos, 1)?.first()?;
            let port = u16::try_from(get_varint(&raw, &mut pos)?).ok()?;
            let rule = match *get_bytes(&raw, &mut pos, 1)?.first()? {
                0 => {
                    let mut b = [0u8; 8];
                    b[2..].copy_from_slice(get_bytes(&raw, &mut pos, 6)?);
                    let index = u16::try_from(get_varint(&raw, &mut pos)?).ok()?;
                    RuleRef::Group {
                        group: code_prefix(u64::from_be_bytes(b)),
                        index,
                    }
                }
                1 => RuleRef::DefaultIn,
                2 => RuleRef::DefaultOut,
                3 => RuleRef::Missing,
                4 => RuleRef::Observe,
                _ => return None,
            };
            let count = get_varint(&raw, &mut pos)?;
            let first_ms = base + get_varint(&raw, &mut pos)? as i64;
            let last_ms = first_ms + get_varint(&raw, &mut pos)? as i64;
            let peer_ref = if flags & 0x80 != 0 {
                let kind = peer_kind_of(*get_bytes(&raw, &mut pos, 1)?.first()?);
                let has = *get_bytes(&raw, &mut pos, 1)?.first()?;
                let id = if has & 1 != 0 {
                    Some(Uuid::from_slice(get_bytes(&raw, &mut pos, 16)?).ok()?)
                } else {
                    None
                };
                let nic = if has & 2 != 0 {
                    Some(u16::try_from(get_varint(&raw, &mut pos)?).ok()?)
                } else {
                    None
                };
                Some(PeerRef { kind, id, nic })
            } else {
                None
            };
            Some(FlowRecord {
                key: FlowKey {
                    vm,
                    nic,
                    dir: if flags & 1 != 0 {
                        FlowDir::Out
                    } else {
                        FlowDir::In
                    },
                    peer,
                    proto,
                    port,
                    verdict: verdict_of((flags >> 1) & 3),
                    rule,
                },
                count,
                first_ms,
                last_ms,
                peer_ref,
                sampled: flags & 0x08 != 0,
                folded: flags & 0x10 != 0,
            })
        })()
        .ok_or_else(bad)?;
        out.push(cell);
    }
    Ok(out)
}

/// 규칙 줄: [판 1][수] 그리고 규칙마다 [순번][허용][막음][막을 뻔함][마지막 + 1(0이면 없음)]
fn encode_rules(counts: &BTreeMap<u16, VerdictCounts>) -> Vec<u8> {
    let mut out = vec![1];
    put_varint(&mut out, counts.len() as u64);
    for (index, c) in counts {
        put_varint(&mut out, u64::from(*index));
        put_varint(&mut out, c.allowed);
        put_varint(&mut out, c.denied);
        put_varint(&mut out, c.would_deny);
        put_varint(&mut out, c.last_ms.map_or(0, |l| l.max(0) as u64 + 1));
    }
    out
}

fn decode_rules(raw: &[u8]) -> anyhow::Result<BTreeMap<u16, VerdictCounts>> {
    let bad = || anyhow::anyhow!("flow store rule row is damaged");
    if raw.first() != Some(&1) {
        return Err(bad());
    }
    let mut pos = 1;
    let n = get_varint(raw, &mut pos).ok_or_else(bad)?;
    let mut out = BTreeMap::new();
    for _ in 0..n {
        let mut v = [0u64; 5];
        for x in &mut v {
            *x = get_varint(raw, &mut pos).ok_or_else(bad)?;
        }
        out.insert(
            u16::try_from(v[0]).map_err(|_| bad())?,
            VerdictCounts {
                allowed: v[1],
                denied: v[2],
                would_deny: v[3],
                last_ms: v[4].checked_sub(1).map(|l| l as i64),
            },
        );
    }
    Ok(out)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
