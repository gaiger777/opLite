//! 사용량 내보내기(계획 87-4 — 설계 §7.3): CSV(RFC 4180, UTF-8 BOM 없음, LF)·JSON. 열 이름·차례 고정(영어 snake_case),
//! 시각은 ISO 8601 UTC + 요청 시간대 열, 고정 소수 셋째 자리, 원 정수 칸. 만든 시각을 본문에 넣지 않아 같은 질의·같은 장부면
//! 바이트까지 같다. 줄을 쪽으로 나눠 흘려 낸다.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::convert::Infallible;

use bytes::Bytes;
use futures_util::Stream;
use orbivisor_types::metering::{MS_PER_HOUR, fmt3, round_div3};

use super::calc::Acc;
use super::{
    UsageAmounts, UsageFolderList, UsagePeriod, UsageVmDetail, UsageVmRow, UsageVolumeList, iso,
};

/// 한 번에 흘려 보내는 줄 수
const CHUNK_ROWS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Csv,
    Json,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Format::Csv => "text/csv; charset=utf-8",
            Format::Json => "application/json",
        }
    }
}

/// 칸 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cell {
    Text(String),
    Int(u64),
    /// 128비트 원 정수(JSON에서는 글 — JavaScript 수의 정밀도 밖)
    Big(u128),
    /// 천분수(고정 소수 셋째 자리)
    Milli(u128),
    Bool(bool),
    Null,
}

/// 내보낼 표
#[derive(Debug, Clone)]
pub(crate) struct Table {
    pub from_ms: u64,
    pub until_ms: u64,
    pub tz: String,
    pub usage_from_ms: u64,
    pub usage_until_ms: u64,
    pub columns: Vec<Cow<'static, str>>,
    pub rows: Vec<Vec<Cell>>,
}

/// 모든 표(볼륨 빼고)에 붙는 합 열(차례 고정)
pub(crate) const AMOUNT_COLUMNS: [&str; 26] = [
    "running_hours",
    "vcpu_hours_allocated",
    "vcpu_hours_running",
    "memory_gib_hours_allocated",
    "memory_gib_hours_running",
    "disk_gib_hours",
    "cpu_seconds",
    "disk_read_bytes",
    "disk_write_bytes",
    "disk_read_ops",
    "disk_write_ops",
    "net_rx_bytes",
    "net_tx_bytes",
    "net_rx_packets",
    "net_tx_packets",
    "coverage",
    "quality",
    "present_ms",
    "running_ms",
    "vcpu_ms_allocated",
    "vcpu_ms_running",
    "memory_mib_ms_allocated",
    "memory_mib_ms_running",
    "disk_byte_ms",
    "cpu_ns",
    "measured_ms",
];

/// `include=energy`일 때만 합 열 끝에 붙는 열(계획 93-3 — 없으면 계획 87 바이트 그대로)
pub(crate) const ENERGY_COLUMNS: [&str; 2] = ["energy_kwh", "co2_kg"];

/// 내보내기에 덧붙이는 열(`include`)
#[derive(Debug, Clone, Default)]
pub(crate) struct Extra {
    /// 전력 열(계획 93-3)
    pub energy: bool,
    /// GPU 시간 열(계획 94 §11 — `include=gpu`): 표의 줄에 나온 (풀, 프로필)마다 `gpu_hours_<풀>[_<프로필>]`, 풀·프로필
    /// 차례. [`Extra::with_gpu`]가 채운다.
    pub gpu: Vec<(String, Option<String>)>,
}

impl Extra {
    /// `gpu`면 `accs`에 나온 (풀, 프로필)을 GPU 열로 둔다(없으면 열도 없다 — GPU를 쓰지 않는 클러스터는 바이트 그대로).
    pub fn with_gpu<'a>(energy: bool, gpu: bool, accs: impl IntoIterator<Item = &'a Acc>) -> Self {
        let cols: BTreeSet<(String, Option<String>)> = if gpu {
            accs.into_iter()
                .flat_map(|a| &a.usage.gpu)
                .map(|g| (g.pool.clone(), g.profile.clone()))
                .collect()
        } else {
            BTreeSet::new()
        };
        Self {
            energy,
            gpu: cols.into_iter().collect(),
        }
    }

    fn gpu_columns(&self) -> impl Iterator<Item = Cow<'static, str>> + '_ {
        self.gpu.iter().map(|(pool, profile)| {
            Cow::Owned(match profile {
                Some(p) => format!("gpu_hours_{pool}_{p}"),
                None => format!("gpu_hours_{pool}"),
            })
        })
    }
}

/// 합 칸들. 반올림은 원 정수에서 한 번(설계 §5.7) — `UsageAmounts`의 수(f64)가 아니라 같은 정수에서 다시 낸다. `energy`가
/// 아니면 전력 열도 품질 `power_estimated`도 싣지 않는다(계획 87 바이트 그대로).
fn amount_cells(acc: &Acc, a: &UsageAmounts, extra: &Extra) -> Vec<Cell> {
    let energy = extra.energy;
    let t = &acc.alloc;
    let u = &acc.usage;
    let quality: Vec<&str> = (a.quality.iter())
        .map(String::as_str)
        .filter(|q| energy || *q != "power_estimated")
        .collect();
    let mut cells = vec![
        Cell::Milli(t.running_hours_milli()),
        Cell::Milli(t.vcpu_hours_milli(false)),
        Cell::Milli(t.vcpu_hours_milli(true)),
        Cell::Milli(t.memory_gib_hours_milli(false)),
        Cell::Milli(t.memory_gib_hours_milli(true)),
        Cell::Milli(t.disk_gib_hours_milli()),
        Cell::Milli(acc.cpu_seconds_milli()),
        Cell::Int(u.disk_read_bytes),
        Cell::Int(u.disk_write_bytes),
        Cell::Int(u.disk_read_ops),
        Cell::Int(u.disk_write_ops),
        Cell::Int(u.net_rx_bytes),
        Cell::Int(u.net_tx_bytes),
        Cell::Int(u.net_rx_packets),
        Cell::Int(u.net_tx_packets),
        Cell::Milli(acc.coverage_milli()),
        Cell::Text(quality.join(";")),
        Cell::Int(t.present_ms),
        Cell::Int(t.running_ms),
        Cell::Big(t.vcpu_ms_allocated),
        Cell::Big(t.vcpu_ms_running),
        Cell::Big(t.memory_mib_ms_allocated),
        Cell::Big(t.memory_mib_ms_running),
        Cell::Big(t.disk_byte_ms),
        Cell::Int(u.cpu_ns),
        Cell::Int(u.measured_ms),
    ];
    if energy {
        cells.extend([
            Cell::Milli(acc.energy_kwh_milli()),
            Cell::Milli(acc.co2_kg_milli()),
        ]);
    }
    for (pool, profile) in &extra.gpu {
        let seconds = acc
            .usage
            .gpu
            .iter()
            .find(|g| &g.pool == pool && &g.profile == profile)
            .map_or(0, |g| g.seconds);
        cells.push(Cell::Milli(round_div3(u128::from(seconds), 3600)));
    }
    cells
}

fn table(period: &UsagePeriod, head: &[&'static str], amounts: bool, extra: &Extra) -> Table {
    let mut columns: Vec<Cow<'static, str>> = ["period_from", "period_until", "tz"]
        .into_iter()
        .chain(head.iter().copied())
        .map(Cow::Borrowed)
        .collect();
    if amounts {
        columns.extend(AMOUNT_COLUMNS.map(Cow::Borrowed));
    }
    if amounts && extra.energy {
        columns.extend(ENERGY_COLUMNS.map(Cow::Borrowed));
    }
    if amounts {
        columns.extend(extra.gpu_columns());
    }
    Table {
        from_ms: period.from_ms,
        until_ms: period.until_ms,
        tz: period.tz.clone(),
        usage_from_ms: period.window.from_ms,
        usage_until_ms: period.window.until_ms,
        columns,
        rows: Vec::new(),
    }
}

fn text(s: &str) -> Cell {
    Cell::Text(s.to_string())
}

fn opt_id(id: Option<uuid::Uuid>) -> Cell {
    id.map_or(Cell::Null, |i| Cell::Text(i.to_string()))
}

/// 기간 열(조각의 시작·끝 ISO UTC와 시간대)
fn period_cells(from_ms: u64, until_ms: u64, tz: &str) -> Vec<Cell> {
    vec![
        Cell::Text(iso(from_ms)),
        Cell::Text(iso(until_ms)),
        text(tz),
    ]
}

/// VM별(줄 차례: 폴더 경로, 이름, id)
pub(crate) fn vms(period: &UsagePeriod, rows: &[(UsageVmRow, Acc)], extra: &Extra) -> Table {
    let mut t = table(
        period,
        &["vm", "name", "folder", "folder_path", "deleted", "template"],
        true,
        extra,
    );
    for (r, acc) in rows {
        let mut row = period_cells(period.from_ms, period.until_ms, &period.tz);
        row.extend([
            Cell::Text(r.vm.to_string()),
            text(&r.name),
            opt_id(r.folder),
            text(&r.folder_path),
            Cell::Bool(r.deleted),
            Cell::Bool(r.template),
        ]);
        row.extend(amount_cells(acc, &r.amounts, extra));
        t.rows.push(row);
    }
    t
}

/// VM 하나의 단계 막대
pub(crate) fn vm(d: &UsageVmDetail, accs: &[Acc], extra: &Extra) -> Table {
    let mut t = table(&d.period, &["label", "vm", "name"], true, extra);
    for (b, acc) in d.bars.iter().zip(accs) {
        let mut row = period_cells(b.from_ms, b.until_ms, &d.period.tz);
        row.extend([text(&b.label), Cell::Text(d.vm.to_string()), text(&d.name)]);
        row.extend(amount_cells(acc, &b.amounts, extra));
        t.rows.push(row);
    }
    t
}

/// 폴더별(하위 포함, 경로 차례)
pub(crate) fn folders(list: &UsageFolderList, accs: &[Acc], extra: &Extra) -> Table {
    let p = &list.period;
    let mut t = table(p, &["folder", "folder_path", "deleted", "vms"], true, extra);
    for (r, acc) in list.rows.iter().zip(accs) {
        let mut row = period_cells(p.from_ms, p.until_ms, &p.tz);
        row.extend([
            opt_id(r.folder),
            text(&r.path),
            Cell::Bool(r.deleted),
            Cell::Int(r.vms as u64),
        ]);
        row.extend(amount_cells(acc, &r.amounts, extra));
        t.rows.push(row);
    }
    t
}

/// 볼륨별(풀 이름, 이름, id 차례)
pub(crate) fn volumes(list: &UsageVolumeList) -> Table {
    let p = &list.period;
    let mut t = table(
        p,
        &[
            "volume",
            "name",
            "pool",
            "pool_backend",
            "folder",
            "deleted",
            "size_bytes",
            "ms",
            "gib_hours",
            "byte_ms",
        ],
        false,
        &Extra::default(),
    );
    for r in &list.rows {
        let mut row = period_cells(p.from_ms, p.until_ms, &p.tz);
        row.extend([
            Cell::Text(r.volume.to_string()),
            text(&r.name),
            text(&r.pool.name),
            r.pool.backend.as_deref().map_or(Cell::Null, text),
            opt_id(r.folder),
            Cell::Bool(r.deleted),
            Cell::Int(r.size_bytes),
            Cell::Int(r.ms),
            Cell::Milli(round_div3(
                r.byte_ms,
                (1u128 << 30) * u128::from(MS_PER_HOUR),
            )),
            Cell::Big(r.byte_ms),
        ]);
        t.rows.push(row);
    }
    t
}

/// CSV 글 칸 하나([`csv_cell`]의 글 — 다른 CSV 내보내기도 같은 규칙을 쓴다, 계획 113 이전 보고서).
pub(crate) fn csv_text(s: &str, out: &mut String) {
    let guarded;
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        guarded = format!("'{s}");
        &guarded
    } else {
        s
    };
    if s.contains([',', '"', '\n', '\r']) {
        out.push('"');
        out.push_str(&s.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(s);
    }
}

/// CSV 칸(쉼표·따옴표·줄바꿈이 있으면 따옴표로 싸고 따옴표는 둘로). 글이 수식처럼 시작하면(`=`·`+`·`-`·`@`·탭·CR) 앞에
/// `'`를 붙여 스프레드시트가 수식으로 읽지 않게 한다(CSV 주입 — 이름 규칙이 막지만 장부의 옛 이름·바깥 이름도 실린다).
fn csv_cell(c: &Cell, out: &mut String) {
    match c {
        Cell::Text(s) => csv_text(s, out),
        Cell::Int(v) => out.push_str(&v.to_string()),
        Cell::Big(v) => out.push_str(&v.to_string()),
        Cell::Milli(v) => out.push_str(&fmt3(*v)),
        Cell::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Cell::Null => {}
    }
}

fn json_cell(c: &Cell, out: &mut String) {
    match c {
        Cell::Text(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Cell::Int(v) => out.push_str(&v.to_string()),
        Cell::Big(v) => {
            out.push('"');
            out.push_str(&v.to_string());
            out.push('"');
        }
        Cell::Milli(v) => out.push_str(&fmt3(*v)),
        Cell::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Cell::Null => out.push_str("null"),
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// 머리(CSV는 열 이름 줄, JSON은 여는 부분)
fn head(t: &Table, kind: &str, format: Format) -> String {
    match format {
        Format::Csv => {
            let mut s = t.columns.join(",");
            s.push('\n');
            s
        }
        Format::Json => format!(
            "{{\"kind\":{},\"period_from\":{},\"period_until\":{},\"tz\":{},\"usage_from\":{},\"usage_until\":{},\"rows\":[",
            json_str(kind),
            json_str(&iso(t.from_ms)),
            json_str(&iso(t.until_ms)),
            json_str(&t.tz),
            json_str(&iso(t.usage_from_ms)),
            json_str(&iso(t.usage_until_ms)),
        ),
    }
}

fn row(t: &Table, i: usize, format: Format, out: &mut String) {
    let cells = &t.rows[i];
    match format {
        Format::Csv => {
            for (n, c) in cells.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                csv_cell(c, out);
            }
            out.push('\n');
        }
        Format::Json => {
            out.push_str(if i == 0 { "\n{" } else { ",\n{" });
            for (n, (c, name)) in cells.iter().zip(&t.columns).enumerate() {
                if n > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(name);
                out.push_str("\":");
                json_cell(c, out);
            }
            out.push('}');
        }
    }
}

/// JSON의 닫는 부분
const JSON_TAIL: &str = "\n]}\n";

/// 표 전체를 한 글로(시험)
#[cfg(test)]
pub(crate) fn render(t: &Table, kind: &str, format: Format) -> String {
    let mut out = head(t, kind, format);
    for i in 0..t.rows.len() {
        row(t, i, format, &mut out);
    }
    if format == Format::Json {
        out.push_str(JSON_TAIL);
    }
    out
}

/// 표를 쪽으로 흘려 낸다(머리, 줄 [`CHUNK_ROWS`]개씩, JSON이면 닫는 부분)
pub(crate) fn stream(
    t: Table,
    kind: String,
    format: Format,
) -> impl Stream<Item = Result<Bytes, Infallible>> + Send {
    let n = t.rows.len();
    let chunks = n.div_ceil(CHUNK_ROWS);
    futures_util::stream::iter((0..=chunks + 1).map(move |c| {
        let mut out = String::new();
        if c == 0 {
            out = head(&t, &kind, format);
        } else if c <= chunks {
            for i in (c - 1) * CHUNK_ROWS..(c * CHUNK_ROWS).min(n) {
                row(&t, i, format, &mut out);
            }
        } else if format == Format::Json {
            out.push_str(JSON_TAIL);
        }
        Ok(Bytes::from(out))
    }))
}
