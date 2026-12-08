//! 사용량 셈(계획 87-4 — 설계 §3·§5.4·§7): 사건 → 구간(계량이 켜져 있던 구간으로 자름) → 할당 적분, 시간 칸 → 그 시간의
//! 구간에 나눠 담기, 덮음. IO 없는 함수 — 처리기가 장부에서 읽어 넘긴다.

use std::collections::{BTreeMap, HashMap};

use orbivisor_cluster::metering::ActiveRange;
use orbivisor_types::metering::{
    AllocTotals, BillingShape, DiskSpan, MS_PER_HOUR, MeterEvent, Period, Power, Quality, Span,
    UsageSlot, UsageTotals, VolumeShape, alloc_totals, attach_join, coverage, round_div3, vm_spans,
    volume_spans,
};
use uuid::Uuid;

/// 덮음이 이보다 작으면 `partial`(설계 §5.6)
pub(crate) const PARTIAL_BELOW: f64 = 0.99;

/// 질의 창. 할당 구간은 ms로 정확히 [from, until)이고, 사용 칸은 UTC 정시 칸이라 시작이 [from, until) 안인 시간만 센다 —
/// 그 칸들이 덮는 창이 `usage_*`다(롤링 기간이면 "13:00 ~ 지금").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Window {
    pub from_ms: u64,
    pub until_ms: u64,
    /// 사용 칸 시간 번호 [first_hour, end_hour)
    pub first_hour: u64,
    pub end_hour: u64,
    pub usage_from_ms: u64,
    pub usage_until_ms: u64,
}

impl Window {
    /// `until`은 부르는 쪽이 지금으로 묶어 둔다.
    pub fn new(from_ms: u64, until_ms: u64, now_ms: u64) -> Self {
        let first_hour = from_ms.div_ceil(MS_PER_HOUR);
        let end_hour = until_ms.div_ceil(MS_PER_HOUR).max(first_hour);
        let usage_from_ms = first_hour * MS_PER_HOUR;
        let usage_until_ms = (end_hour * MS_PER_HOUR).min(now_ms).max(usage_from_ms);
        Self {
            from_ms,
            until_ms,
            first_hour,
            end_hour,
            usage_from_ms,
            usage_until_ms,
        }
    }

    pub fn has_hour(&self, hour: u64) -> bool {
        (self.first_hour..self.end_hour).contains(&hour)
    }

    /// 사용 칸이 든 UTC 날 범위(닫힌 구간). 칸이 없으면 None.
    pub fn days(&self) -> Option<(u32, u32)> {
        (self.first_hour < self.end_hour).then(|| {
            (
                (self.first_hour / 24) as u32,
                ((self.end_hour - 1) / 24) as u32,
            )
        })
    }
}

/// 켜진 구간을 ms 구간으로(열려 있으면 끝 없음)
pub(crate) fn active_ms(active: &[ActiveRange]) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = active
        .iter()
        .map(|r| (r.from_ms, r.until_ms.unwrap_or(u64::MAX)))
        .filter(|(a, b)| a < b)
        .collect();
    out.sort_unstable();
    out
}

fn overlap(a: (u64, u64), b: (u64, u64)) -> u64 {
    a.1.min(b.1).saturating_sub(a.0.max(b.0))
}

/// 구간을 계량이 켜져 있던 구간으로 자른다(끈 동안은 장부에 없다 — 설계 §8.2). 차례는 그대로다.
pub(crate) fn cut<S: Clone>(spans: Vec<Span<S>>, active: &[(u64, u64)]) -> Vec<Span<S>> {
    let mut out = Vec::with_capacity(spans.len());
    for s in spans {
        for (a, b) in active {
            let (from, until) = (s.from_ms.max(*a), s.until_ms.min(*b));
            if from < until {
                out.push(Span {
                    from_ms: from,
                    until_ms: until,
                    value: s.value.clone(),
                    changed_by: s.changed_by.clone(),
                    raft_index: s.raft_index,
                });
            }
        }
    }
    out
}

/// 할당 적분 + 사용 합 + 덮음의 분모
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Acc {
    pub alloc: AllocTotals,
    pub usage: UsageTotals,
    /// 사용 창 안에서 돌던 시간(덮음의 분모 — 할당 사건이 진실이다)
    pub window_running_ms: u64,
}

impl Acc {
    pub fn add(&mut self, o: &Acc) {
        self.alloc.add(&o.alloc);
        self.usage.add(&o.usage);
        self.window_running_ms += o.window_running_ms;
    }

    /// 덮은 비율(0~1)
    pub fn coverage(&self) -> f64 {
        coverage(self.usage.measured_ms, self.window_running_ms)
    }

    /// 덮음 천분수(반올림 — 내보내기의 고정 셋째 자리)
    pub fn coverage_milli(&self) -> u128 {
        if self.window_running_ms == 0 {
            return 1000;
        }
        round_div3(
            u128::from(self.usage.measured_ms.min(self.window_running_ms)),
            u128::from(self.window_running_ms),
        )
    }

    /// 칸들의 품질 + 덮음 < 99 %면 `partial` + 계량 시작 전 창이면 `before_start`
    pub fn quality(&self, before_start: bool) -> Quality {
        let mut q = self.usage.quality;
        if self.coverage() < PARTIAL_BELOW {
            q = q.with(Quality::PARTIAL);
        }
        if before_start {
            q = q.with(Quality::BEFORE_START);
        }
        q
    }

    /// CPU 초(천분수)
    pub fn cpu_seconds_milli(&self) -> u128 {
        round_div3(u128::from(self.usage.cpu_ns), 1_000_000_000)
    }

    /// kWh(천분수 — 계획 93-3)
    pub fn energy_kwh_milli(&self) -> u128 {
        round_div3(u128::from(self.usage.energy_mwh), 1_000_000)
    }

    /// 탄소 kg(천분수)
    pub fn co2_kg_milli(&self) -> u128 {
        round_div3(u128::from(self.usage.co2_mg), 1_000_000)
    }
}

/// VM 하나의 할당 구간 하나(계량이 켜져 있던 동안, 창 안)
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Seg {
    pub span: Span<BillingShape>,
    pub folder_path: Option<String>,
    pub approx_time: bool,
    /// 이 구간 동안 붙어 있던 볼륨의 크기 구간
    pub disks: Vec<DiskSpan>,
    pub acc: Acc,
}

/// 구간 하나의 할당 적분(디스크 포함)과 사용 창 안에서 돌던 시간
fn seg_acc(span: &Span<BillingShape>, disks: &[DiskSpan], w: &Window) -> Acc {
    Acc {
        alloc: alloc_totals(std::slice::from_ref(span), disks),
        usage: UsageTotals::default(),
        window_running_ms: if span.value.power == Power::Running {
            overlap(
                (span.from_ms, span.until_ms),
                (w.usage_from_ms, w.usage_until_ms),
            )
        } else {
            0
        },
    }
}

/// 볼륨 사건의 크기 구간(창 안)
pub(crate) fn volume_sizes(
    volumes: &BTreeMap<Uuid, Vec<MeterEvent>>,
    ids: impl IntoIterator<Item = Uuid>,
    w: &Window,
) -> BTreeMap<Uuid, Vec<Span<VolumeShape>>> {
    let mut out = BTreeMap::new();
    for id in ids {
        if out.contains_key(&id) {
            continue;
        }
        if let Some(events) = volumes.get(&id) {
            out.insert(id, volume_spans(events, w.from_ms, w.until_ms));
        }
    }
    out
}

/// VM 하나의 구간(창 안, 계량이 켜져 있던 동안). 사건의 폴더 경로·대략 시각을 구간에 단다.
pub(crate) fn vm_segments(
    events: &[MeterEvent],
    volumes: &BTreeMap<Uuid, Vec<MeterEvent>>,
    w: &Window,
    active: &[(u64, u64)],
) -> Vec<Seg> {
    let spans = cut(vm_spans(events, w.from_ms, w.until_ms), active);
    let sizes = volume_sizes(
        volumes,
        spans.iter().flat_map(|s| s.value.disks.iter().copied()),
        w,
    );
    let by_index: HashMap<u64, &MeterEvent> = events.iter().map(|e| (e.raft_index, e)).collect();
    spans
        .into_iter()
        .map(|span| {
            let event = by_index.get(&span.raft_index);
            let disks = attach_join(std::slice::from_ref(&span), &sizes);
            Seg {
                acc: seg_acc(&span, &disks, w),
                folder_path: event.and_then(|e| e.folder_path.clone()),
                approx_time: event.is_some_and(|e| e.approx_time),
                disks,
                span,
            }
        })
        .collect()
}

/// 시간 `hour`의 칸이 들 구간: 그 시간과 겹치는 첫 구간(정시에 있던 구간 — 시간 중간에 폴더를 옮겼으면 옮기기 전 폴더), 겹치는
/// 것이 없으면 가장 가까운 앞 구간, 그것도 없으면 첫 구간. 구간은 시간 차례다.
pub(crate) fn seg_of_hour(segs: &[Seg], hour: u64) -> Option<usize> {
    if segs.is_empty() {
        return None;
    }
    let (a, b) = (hour * MS_PER_HOUR, (hour + 1) * MS_PER_HOUR);
    let i = segs.partition_point(|s| s.span.until_ms <= a);
    if i < segs.len() && segs[i].span.from_ms < b {
        return Some(i);
    }
    Some(i.saturating_sub(1).min(segs.len() - 1))
}

/// 칸 하나를 합으로
pub(crate) fn totals_of(s: &UsageSlot) -> UsageTotals {
    let mut t = UsageTotals::default();
    t.add_slot(s);
    t
}

/// VM 하나의 셈: 구간과(한 VM 질의면) 시간마다의 몫
#[derive(Debug, Clone, Default)]
pub(crate) struct VmCalc {
    pub segs: Vec<Seg>,
    /// (시간, 구간, 합) — 단계 막대용(목록 질의는 모으지 않는다)
    pub hours: Option<Vec<(u64, usize, UsageTotals)>>,
}

impl VmCalc {
    pub fn new(segs: Vec<Seg>, keep_hours: bool) -> Self {
        Self {
            segs,
            hours: keep_hours.then(Vec::new),
        }
    }

    /// 시간 `hour`의 몫을 그 시간의 구간에 담는다(구간이 없는 VM이면 버린다 — 계량 밖).
    pub fn add(&mut self, hour: u64, t: &UsageTotals) {
        if let Some(i) = seg_of_hour(&self.segs, hour) {
            self.segs[i].acc.usage.add(t);
            if let Some(h) = &mut self.hours {
                h.push((hour, i, t.clone()));
            }
        }
    }
}

/// 열린 칸(노드 계량기가 아직 장부에 넣지 않은 것)과 장부 칸 합치기: 칸 열쇠 (VM, 시간, 노드, 인스턴스)가 같으면 높은 `rev`가
/// 이긴다(같으면 장부).
#[derive(Debug, Default)]
pub(crate) struct OpenSlots(HashMap<(Uuid, u64, Uuid, u64), UsageSlot>);

fn key(s: &UsageSlot) -> (Uuid, u64, Uuid, u64) {
    (s.vm, s.hour, s.node, s.instance)
}

impl OpenSlots {
    pub fn new(slots: impl IntoIterator<Item = UsageSlot>) -> Self {
        let mut map: HashMap<_, UsageSlot> = HashMap::new();
        for s in slots {
            match map.get(&key(&s)) {
                Some(o) if o.rev >= s.rev => {}
                _ => {
                    map.insert(key(&s), s);
                }
            }
        }
        Self(map)
    }

    /// 장부 칸 `s`를 셀까: 같은 열쇠의 열린 칸이 더 새면 장부 칸을 버리고(열린 칸을 나중에 센다), 아니면 열린 칸을 버린다.
    pub fn take_ledger(&mut self, s: &UsageSlot) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let k = key(s);
        match self.0.get(&k) {
            Some(o) if o.rev > s.rev => false,
            Some(_) => {
                self.0.remove(&k);
                true
            }
            None => true,
        }
    }

    /// 남은 열린 칸(열쇠 차례 — 결정적)
    pub fn rest(self) -> Vec<UsageSlot> {
        let mut v: Vec<UsageSlot> = self.0.into_values().collect();
        v.sort_by_key(key);
        v
    }
}

/// 한 VM의 단계 막대: 기간 조각마다 보이는 구간의 할당(조각으로 자른 것)과 시작이 조각 안인 시간의 몫
pub(crate) fn bars(calc: &VmCalc, visible: &[bool], periods: &[Period], w: &Window) -> Vec<Acc> {
    let mut hours: Vec<&(u64, usize, UsageTotals)> = calc
        .hours
        .iter()
        .flatten()
        .filter(|(_, i, _)| visible[*i])
        .collect();
    hours.sort_by_key(|(h, _, _)| *h);
    let mut next = 0;
    periods
        .iter()
        .map(|p| {
            let mut acc = Acc::default();
            for (i, seg) in calc.segs.iter().enumerate() {
                if !visible[i] {
                    continue;
                }
                let (a, b) = (
                    seg.span.from_ms.max(p.from_ms),
                    seg.span.until_ms.min(p.until_ms),
                );
                if a >= b {
                    continue;
                }
                let span = Span {
                    from_ms: a,
                    until_ms: b,
                    value: seg.span.value.clone(),
                    changed_by: None,
                    raft_index: seg.span.raft_index,
                };
                let disks: Vec<DiskSpan> = seg
                    .disks
                    .iter()
                    .filter_map(|d| {
                        let (x, y) = (d.from_ms.max(a), d.until_ms.min(b));
                        (x < y).then(|| DiskSpan {
                            from_ms: x,
                            until_ms: y,
                            ..d.clone()
                        })
                    })
                    .collect();
                acc.add(&seg_acc(&span, &disks, w));
            }
            while next < hours.len() && hours[next].0 * MS_PER_HOUR < p.until_ms {
                let (h, _, t) = hours[next];
                if h * MS_PER_HOUR >= p.from_ms {
                    acc.usage.add(t);
                }
                next += 1;
            }
            acc
        })
        .collect()
}

/// 구간들(차례·겹침 없음으로 합친 것)
pub(crate) fn merge_ranges(mut v: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    v.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(v.len());
    for (a, b) in v {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// `[a, b)`에서 `ranges`(합친 것)와 겹치는(`inside`) 또는 겹치지 않는 조각들
pub(crate) fn split_by(a: u64, b: u64, ranges: &[(u64, u64)], inside: bool) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut at = a;
    for (x, y) in ranges {
        if *y <= at {
            continue;
        }
        if *x >= b {
            break;
        }
        let (x, y) = ((*x).max(at), (*y).min(b));
        if inside {
            out.push((x, y));
        } else if at < x {
            out.push((at, x));
        }
        at = y;
    }
    if !inside && at < b {
        out.push((at, b));
    }
    out
}

/// 볼륨 하나의 조각: 크기 구간을 붙음(`attached`)으로 고른 것. `mode`가 None이면 전부, Some(false)면 붙지 않은 동안만,
/// Some(true)면 붙은 동안만.
pub(crate) fn volume_pieces(
    events: &[MeterEvent],
    attached: &[(u64, u64)],
    mode: Option<bool>,
    w: &Window,
    active: &[(u64, u64)],
) -> Vec<(Span<VolumeShape>, u64, u128)> {
    let mut out = Vec::new();
    for span in cut(volume_spans(events, w.from_ms, w.until_ms), active) {
        let pieces = match mode {
            None => vec![(span.from_ms, span.until_ms)],
            Some(inside) => split_by(span.from_ms, span.until_ms, attached, inside),
        };
        let ms: u64 = pieces.iter().map(|(a, b)| b - a).sum();
        if ms > 0 {
            let byte_ms = u128::from(span.value.size_bytes) * u128::from(ms);
            out.push((span, ms, byte_ms));
        }
    }
    out
}
