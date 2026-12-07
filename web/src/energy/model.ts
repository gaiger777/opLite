// 에너지(계획 93)의 웹 모델: 기능 이름, "이 클러스터가 전력·DPM을 쓰나"(요청을 늘리지 않는 문), 단계 색, 값 꼴. 노드 목록·지도·
// 머리가 함께 쓰므로 가볍게(React 없음) 둔다.
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import type { StatusTone } from "@/components/StatusChip";

type S = components["schemas"];
export type PowerPhase = S["PowerPhase"];
export type PowerSource = S["PowerSource"];
export type DpmNodeView = S["DpmNodeView"];
export type DpmStatus = S["DpmStatus"];
export type DpmSettings = S["DpmSettings"];
export type DpmPlan = S["DpmPlan"];
export type DpmRefusal = S["DpmRefusal"];
export type OffHold = S["OffHold"];
export type CarbonSettings = S["CarbonSettings"];
export type CarbonSchedule = S["CarbonSchedule"];
export type DpmWindow = S["DpmWindow"];
export type EnergySummary = S["EnergySummary"];
export type EnergyHistory = S["EnergyHistory"];
export type EnergyTotals = S["EnergyTotals"];
export type NodePowerReading = S["NodePowerReading"];
export type NodePowerView = S["NodePowerView"];
export type NodePowerSpec = S["NodePowerSpec"];
export type WakeMethod = S["WakeMethod"];
export type WolPort = S["WolPort"];
export type PowerMeterConfig = S["PowerMeterConfig"];
export type PowerSourceSetting = S["PowerSourceSetting"];

/** 서버 `node::POWER_METRICS` — 전력 읽기·기록·`/energy`·전력 설정 */
export const POWER_FEATURE = "power-metrics";
/** 서버 `node::DPM` — 전원 관리(`/dpm`·`power-settings`·대기·깨우기) */
export const DPM_FEATURE = "dpm";

const every = (nodes: readonly Node[] | undefined, feature: string) =>
  !!nodes && nodes.length > 0 && nodes.every((n) => (n.status.features ?? []).includes(feature));

export { hasPower } from "@/energy/gate";

/** 노드 하나의 전력 원천(없으면 W를 모른다) */
export const powerSource = (node: Node): PowerSource | undefined => node.status.power?.source;

/**
 * 노드 단계(`GET /dpm`)를 물을지: 모든 노드가 `dpm`을 알고, 유지보수 노드가 있을 때만. 대기·비우기·깨우기 단계의 노드는 늘
 * 유지보수다(전원 관리가 켠다) — 그런 노드가 없는 클러스터는 요청이 늘지 않는다.
 */
export function wantsPhases(nodes: readonly Node[] | undefined): boolean {
  return every(nodes, DPM_FEATURE) && !!nodes?.some((n) => n.spec.maintenance);
}

/** 모든 노드가 기능을 안다 */
export const clusterHas = (nodes: readonly Node[] | undefined, feature: string) =>
  every(nodes, feature);

export const PHASES: readonly PowerPhase[] = [
  "active",
  "evacuating",
  "powering_off",
  "standby",
  "waking",
  "wake_failed",
];

export const PHASE_TONE: Record<PowerPhase, StatusTone> = {
  active: "success",
  evacuating: "warning",
  powering_off: "warning",
  standby: "neutral",
  waking: "info",
  wake_failed: "danger",
};

/** 깨울 수 있는 단계(`POST /nodes/{key}/wake`) */
export const wakeable = (phase: PowerPhase | undefined) =>
  phase === "standby" || phase === "wake_failed";

/** 바뀌는 중인 단계(칩이 깜박인다) */
export const moving = (phase: PowerPhase | undefined) =>
  phase === "evacuating" || phase === "powering_off" || phase === "waking";

const num = (v: number, lang: string, digits: number) =>
  v.toLocaleString(lang, { maximumFractionDigits: digits, minimumFractionDigits: digits });

/** W: 10 kW부터 kW */
export function formatWatts(w: number, lang: string): string {
  return Math.abs(w) >= 10_000
    ? `${num(w / 1000, lang, 1)} kW`
    : `${num(Math.round(w), lang, 0)} W`;
}

/** kWh: 작으면 소수 둘, 100 아래는 하나, 그 위는 정수 */
export function formatKwh(kwh: number, lang: string): string {
  const digits = Math.abs(kwh) < 10 ? 2 : Math.abs(kwh) < 100 ? 1 : 0;
  return `${num(kwh, lang, digits)} kWh`;
}

/** 탄소(g CO2e): 1 kg부터 kg, 1 t부터 t */
export function formatCo2(g: number, lang: string): string {
  if (Math.abs(g) >= 1_000_000) return `${num(g / 1_000_000, lang, 2)} t CO₂e`;
  if (Math.abs(g) >= 1000) return `${num(g / 1000, lang, 1)} kg CO₂e`;
  return `${num(Math.round(g), lang, 0)} g CO₂e`;
}

/** 시간 길이(초) → 시·분 수 */
export function hoursMinutes(secs: number): { h: number; m: number } {
  const mins = Math.max(0, Math.floor(secs / 60));
  return { h: Math.floor(mins / 60), m: mins % 60 };
}

/** `HH:MM`(또는 `24:00`) */
export const isHhmm = (s: string) => /^([01]\d|2[0-3]):[0-5]\d$|^24:00$/.test(s);

export const WEEKDAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] as const;

/** 서버 기본 DPM 설정(설계 §9.4 — 기본값 칸은 서버가 쓰지 않는다) */
export const DPM_DEFAULTS: Required<Omit<DpmSettings, "windows">> & { windows: DpmWindow[] } = {
  mode: "off",
  target_low_pct: 45,
  target_high_pct: 81,
  off_window_mins: 40,
  on_window_mins: 5,
  lookahead_hours: 2,
  require_history: true,
  min_on_hosts: 3,
  off_cooldown_mins: 30,
  min_on_mins: 60,
  max_cycles_per_day: 2,
  auto_wake_for_ha: true,
  windows: [],
};

/** 정수 칸의 범위(서버 검사와 같음) */
export const DPM_RANGES = {
  target_low_pct: [20, 95],
  target_high_pct: [20, 95],
  off_window_mins: [20, 240],
  on_window_mins: [2, 30],
  lookahead_hours: [1, 12],
  min_on_hosts: [2, 64],
  off_cooldown_mins: [5, 1440],
  min_on_mins: [10, 1440],
  max_cycles_per_day: [1, 10],
} as const;
export type DpmNumber = keyof typeof DPM_RANGES;

/** 409 `dpm_refused`의 거절 코드(`details.code`) */
export function refusalOf(details: unknown): DpmRefusal | undefined {
  const code = (details as { code?: unknown } | undefined)?.code;
  return typeof code === "string" ? (code as DpmRefusal) : undefined;
}

/** MAC 꼴(`:`·`-`), 서버 검사와 같은 겉모양만 */
export const isMac = (s: string) => /^[0-9a-f]{2}([:-][0-9a-f]{2}){5}$/i.test(s.trim());
