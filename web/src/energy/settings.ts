// 설정 › 에너지(계획 93-7)의 순수 함수: 저장된 탄소·DPM 설정 ↔ 폼 값, 입력 오류, 보낼 `PATCH /settings` 몸. 그리기와 따로
// 둔다(시험이 바로 부른다).
import type { components } from "@/api/schema";
import {
  type CarbonSettings,
  DPM_DEFAULTS,
  DPM_RANGES,
  type DpmNumber,
  type DpmSettings,
  isHhmm,
  type WEEKDAYS,
} from "@/energy/model";

type Weekday = (typeof WEEKDAYS)[number];
type EnergySettings = components["schemas"]["EnergySettings"];

/** 일정·허용 창 한 줄(입력 그대로) */
export interface SpanForm {
  days: Weekday[];
  from: string;
  until: string;
  /** 탄소 일정만 */
  intensity?: string;
}

export interface CarbonForm {
  /** 탄소 설정이 있다(끄면 `carbon: null`) */
  on: boolean;
  intensity: string;
  timezone: string;
  schedule: SpanForm[];
  pue: string;
}

export function carbonFormOf(c: CarbonSettings | undefined): CarbonForm {
  return {
    on: !!c,
    intensity: c ? String(c.intensity_g_per_kwh) : "",
    timezone: c?.timezone ?? "",
    schedule: (c?.schedule ?? []).map((s) => ({
      days: [...s.days],
      from: s.from,
      until: s.until,
      intensity: String(s.intensity_g_per_kwh),
    })),
    pue: c?.pue === undefined ? "" : String(c.pue),
  };
}

const intOk = (s: string, lo: number, hi: number) => {
  const n = Number(s.trim());
  return s.trim() !== "" && Number.isInteger(n) && n >= lo && n <= hi;
};

/** 시간대가 브라우저가 아는 IANA 이름인지(서버도 같은 이름표를 쓴다) */
export function knownZone(zone: string): boolean {
  try {
    new Intl.DateTimeFormat("en", { timeZone: zone });
    return true;
  } catch {
    return false;
  }
}

/** 한 줄 검사(일정·허용 창 공통): 요일 하나 이상, `HH:MM`, 시작 ≠ 끝(끝이 이르면 자정을 넘김) */
function spanErrors(s: SpanForm, prefix: string, e: Record<string, string>) {
  if (s.days.length === 0) e[`${prefix}.days`] = "energy.settings.errors.days";
  if (!isHhmm(s.from) || s.from === "24:00") e[`${prefix}.from`] = "energy.settings.errors.time";
  if (!isHhmm(s.until)) e[`${prefix}.until`] = "energy.settings.errors.time";
  else if (s.from === s.until) e[`${prefix}.until`] = "energy.settings.errors.same";
}

/** 탄소 입력 오류(칸 → 번역 키) */
export function carbonErrors(f: CarbonForm): Record<string, string> {
  const e: Record<string, string> = {};
  if (!f.on) return e;
  if (!intOk(f.intensity, 0, 2000)) e.intensity = "energy.settings.errors.intensity";
  if (f.timezone.trim() && !knownZone(f.timezone.trim()))
    e.timezone = "energy.settings.errors.timezone";
  if (f.schedule.length > 64) e.schedule = "energy.settings.errors.tooMany";
  f.schedule.forEach((s, i) => {
    spanErrors(s, `schedule.${i}`, e);
    if (!intOk(s.intensity ?? "", 0, 2000))
      e[`schedule.${i}.intensity`] = "energy.settings.errors.intensity";
  });
  if (f.pue.trim()) {
    const n = Number(f.pue);
    if (!Number.isFinite(n) || n < 1 || n > 3) e.pue = "energy.settings.errors.pue";
  }
  return e;
}

/** 폼 값 → 탄소 설정(검사를 지난 뒤) */
export function carbonOf(f: CarbonForm): CarbonSettings | null {
  if (!f.on) return null;
  return {
    intensity_g_per_kwh: Number(f.intensity),
    ...(f.timezone.trim() && { timezone: f.timezone.trim() }),
    ...(f.schedule.length > 0 && {
      schedule: f.schedule.map((s) => ({
        days: s.days,
        from: s.from,
        until: s.until,
        intensity_g_per_kwh: Number(s.intensity),
      })),
    }),
    ...(f.pue.trim() && { pue: Number(f.pue) }),
  };
}

/** 저장된 것과 같은지(보낼 꼴로 견준다) */
export const sameCarbon = (a: CarbonForm, b: CarbonForm) =>
  JSON.stringify(carbonOf(a)) === JSON.stringify(carbonOf(b));

/** DPM 폼: 숫자 칸은 입력 그대로(글), 나머지는 값 */
export type DpmForm = Record<DpmNumber, string> & {
  mode: NonNullable<DpmSettings["mode"]>;
  require_history: boolean;
  auto_wake_for_ha: boolean;
  windows: SpanForm[];
};

export const DPM_NUMBERS = Object.keys(DPM_RANGES) as DpmNumber[];

/** 저장된 DPM 설정(기본값 칸은 없다 — 기본값으로 채운다) */
export function dpmSettingsOf(energy: EnergySettings | undefined): typeof DPM_DEFAULTS {
  return {
    ...DPM_DEFAULTS,
    ...(energy?.dpm as Partial<DpmSettings> | undefined),
  } as typeof DPM_DEFAULTS;
}

export function dpmFormOf(d: typeof DPM_DEFAULTS): DpmForm {
  const nums = Object.fromEntries(DPM_NUMBERS.map((k) => [k, String(d[k])])) as Record<
    DpmNumber,
    string
  >;
  return {
    ...nums,
    mode: d.mode,
    require_history: d.require_history,
    auto_wake_for_ha: d.auto_wake_for_ha,
    windows: (d.windows ?? []).map((w) => ({ days: [...w.days], from: w.from, until: w.until })),
  };
}

/** DPM 입력 오류: 범위(서버와 같음), 낮음 + 10 ≤ 높음, 허용 창 16줄 */
export function dpmErrors(f: DpmForm): Record<string, string> {
  const e: Record<string, string> = {};
  for (const k of DPM_NUMBERS) {
    const [lo, hi] = DPM_RANGES[k];
    if (!intOk(f[k], lo, hi)) e[k] = "energy.settings.errors.range";
  }
  if (
    !e.target_low_pct &&
    !e.target_high_pct &&
    Number(f.target_low_pct) + 10 > Number(f.target_high_pct)
  ) {
    e.target_high_pct = "energy.settings.errors.gap";
  }
  if (f.windows.length > 16) e.windows = "energy.settings.errors.tooMany";
  f.windows.forEach((w, i) => spanErrors(w, `windows.${i}`, e));
  return e;
}

/** 바뀐 칸만(`PATCH /settings`의 `energy.dpm`·`POST /dpm/preview`의 `settings`) */
export function dpmChanges(f: DpmForm, saved: DpmForm): Partial<DpmSettings> {
  const out: Record<string, unknown> = {};
  if (f.mode !== saved.mode) out.mode = f.mode;
  for (const k of DPM_NUMBERS) {
    if (Number(f[k]) !== Number(saved[k])) out[k] = Number(f[k]);
  }
  if (f.require_history !== saved.require_history) out.require_history = f.require_history;
  if (f.auto_wake_for_ha !== saved.auto_wake_for_ha) out.auto_wake_for_ha = f.auto_wake_for_ha;
  const win = (x: DpmForm) => JSON.stringify(x.windows);
  if (win(f) !== win(saved)) {
    out.windows = f.windows.map((w) => ({ days: w.days, from: w.from, until: w.until }));
  }
  return out as Partial<DpmSettings>;
}
