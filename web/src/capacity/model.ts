// 용량 계획 화면(계획 81)의 순수 함수: 예측의 글·차트 자료, 가장 먼저 차는 풀, 시뮬레이션 단계 편집 → 요청 몸·CLI YAML.
// 그리기와 떨어져 있어 시험이 바로 부른다.
import type { TFunction } from "i18next";

import type { Unit } from "@/charts/format";
import { formatValue } from "@/charts/format";
import type { ForecastResponse, NodeForecast, PoolForecast, SimStep, Trend } from "@/capacity/api";

export const DAY_MS = 86_400_000;
/** 주의 선(서버 `WARN_RATIO`와 같다) */
export const WARN_RATIO = 0.8;

/** 예측의 단위 → 차트·글 단위. 논리 CPU(스레드)도 vCPU로 센다(사용자 요청 — 노드 용량도 "n vCPU"). */
export function unitOf(trend: Pick<Trend, "unit">): Unit {
  return trend.unit === "mib" ? "mib" : "vcpu";
}

export function valueText(trend: Pick<Trend, "unit">, value: number | null | undefined): string {
  return formatValue(value, unitOf(trend));
}

/** "4.1 vCPU / 16 vCPU" 대신 "4.1 / 16 vCPU", 메모리는 "12 GiB / 32 GiB" */
export function amountText(trend: Trend): string {
  if (trend.unit === "mib") {
    return `${valueText(trend, trend.current)} / ${valueText(trend, trend.capacity)}`;
  }
  const now = trend.current == null ? "—" : `${+trend.current.toFixed(1)}`;
  return `${now} / ${valueText(trend, trend.capacity)}`;
}

/** 날짜(UTC 자정 ms)를 짧게: ko "12월 22일", en "Dec 22" */
export function dayText(t: number, language: string): string {
  return new Date(t).toLocaleDateString(language, {
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  });
}

/** 오늘(UTC 자정) — 서버가 예측을 계산한 날 */
export function todayOf(generatedAt: number): number {
  return Math.floor(generatedAt / DAY_MS) * DAY_MS;
}

/** 그날까지 남은 날(오늘이면 0) */
export function daysFrom(today: number, t: number): number {
  return Math.round((t - today) / DAY_MS);
}

/** 빠르면 이 날 수 안에 가득 차면 위험 색(경보 `capacity_runway`의 기본 30일과 같다) */
export const SOON_DAYS = 30;

/** 상태의 색 */
export function statusTone(
  trend: Trend,
  generatedAt: number,
): "success" | "warning" | "danger" | "neutral" {
  switch (trend.status) {
    case "already_full":
      return "danger";
    case "ok":
    case "low_confidence": {
      const early = trend.full_range?.early ?? trend.full_at;
      return early != null && daysFrom(todayOf(generatedAt), early) <= SOON_DAYS
        ? "danger"
        : "warning";
    }
    case "no_growth":
    case "beyond_horizon":
      return "success";
    case "insufficient_data":
    case "no_baseline":
      return "neutral";
  }
}

/** 상태 칩의 글(번역 키): 늘고 있고 30일 안에 찰 수 있으면 "곧 가득", 아니면 상태 이름 */
export function statusKey(trend: Trend, generatedAt: number): string {
  if (trend.status === "ok" && statusTone(trend, generatedAt) === "danger") {
    return "capacityPlan.status.soon";
  }
  return `capacityPlan.status.${trend.status}`;
}

/** 가득 차는 날의 80 % 구간 글: "12월 15일 ~ 1월 9일", 늦은 끝을 모르면 "12월 15일 ~ ?" 대신 "빠르면 12월 15일" */
export function rangeText(t: TFunction, trend: Trend, language: string): string | undefined {
  const r = trend.full_range;
  if (!r) return undefined;
  return r.late != null
    ? t("capacityPlan.range", {
        early: dayText(r.early, language),
        late: dayText(r.late, language),
      })
    : t("capacityPlan.rangeEarlyOnly", { early: dayText(r.early, language) });
}

/**
 * 한 줄 요약(위젯·표·차트 머리): 언제 가득 차는지 또는 왜 말하지 않는지. 쉬운 말 — "자료 5일 더 필요", "늘지 않음", "이미 가득",
 * "가득: 약 21일 뒤 · 12월 22일(12월 15일 ~ 1월 9일)", 오늘이면 "가득: 오늘 · 12월 1일".
 */
export function fullText(
  t: TFunction,
  trend: Trend,
  generatedAt: number,
  language: string,
): string {
  switch (trend.status) {
    case "insufficient_data":
      return t("capacityPlan.text.insufficient", { count: trend.days_needed ?? 1 });
    case "no_growth":
      return t("capacityPlan.text.noGrowth");
    case "already_full":
      return t("capacityPlan.text.alreadyFull");
    case "beyond_horizon":
      return t("capacityPlan.text.beyond", { count: trend.horizon_days });
    case "no_baseline":
      return t("capacityPlan.text.noBaseline");
    case "ok":
    case "low_confidence": {
      if (trend.full_at == null) return t("capacityPlan.text.noGrowth");
      const days = daysFrom(todayOf(generatedAt), trend.full_at);
      const range = rangeText(t, trend, language);
      // 오늘 차면 "약 0일 뒤" 대신 "오늘"
      return t(days <= 0 ? "capacityPlan.text.fullToday" : "capacityPlan.text.full", {
        count: days,
        date: dayText(trend.full_at, language),
        range: range ? ` (${range})` : "",
      });
    }
  }
}

/** 하루 증가 글: "+1.2 GiB/일", 모르면 "—" */
export function slopeText(t: TFunction, trend: Trend): string {
  const s = trend.slope_per_day;
  if (s == null) return "—";
  const value =
    trend.unit === "mib" ? valueText(trend, Math.abs(s)) : `${+Math.abs(s).toFixed(2)} vCPU`;
  return t("capacityPlan.perDay", { value: `${s < 0 ? "−" : "+"}${value}` });
}

/** 양쪽 80 % 구간의 t 값(서버 `forecast::t90`과 같은 표) */
export function t90(df: number): number {
  const T = [
    3.078, 1.886, 1.638, 1.533, 1.476, 1.44, 1.415, 1.397, 1.383, 1.372, 1.363, 1.356, 1.35, 1.345,
    1.341, 1.337, 1.333, 1.33, 1.328, 1.325, 1.323, 1.321, 1.319, 1.318, 1.316, 1.315, 1.314, 1.313,
    1.311, 1.31,
  ];
  if (df <= 0) return Number.POSITIVE_INFINITY;
  return df <= 30 ? T[df - 1]! : 1.282;
}

export interface Projection {
  /** 점마다의 시각(UTC 자정 ms): 창의 날들 + 앞날 */
  times: number[];
  /** 하루 값(앞날은 `null`) */
  daily: (number | null)[];
  /** 맞춘 직선(창 전체와 앞날 — 자료가 모자라면 모두 `null`) */
  line: (number | null)[];
  /** 80 % 예측 구간(앞날만) */
  upper: (number | null)[];
  lower: (number | null)[];
  capacity: number[];
  warn: number[];
}

/**
 * 차트 자료: 창의 하루 값, 그 위의 직선(점선), 앞날의 80 % 예측 구간(면), 기준·주의 가로선. 서버가 날짜를 셈한 같은 식이다 —
 * 구간 `ŷ(x) ± t₀.₉₀(n−2)·s·√(1 + 1/n + (x−x̄)²/Sxx)`, x = 오늘부터의 날 수. 앞날은 가득 차는 날의 늦은 끝(없으면 그 날)에서
 * 일주일 더, 적어도 창의 절반, 지평선을 넘지 않는다.
 */
export function projection(trend: Trend, generatedAt: number, windowDays: number): Projection {
  const today = todayOf(generatedAt);
  const known = trend.daily.flatMap((d) =>
    d.value != null && Number.isFinite(d.value) ? [[daysFrom(today, d.t), d.value] as const] : [],
  );
  const a = trend.intercept;
  const b = trend.slope_per_day;
  const fitted = a != null && b != null;
  let ahead = 0;
  if (fitted) {
    const end = trend.full_range?.late ?? trend.full_at;
    const toEnd = end != null ? daysFrom(today, end) + 7 : 0;
    ahead = Math.min(trend.horizon_days, Math.max(Math.ceil(windowDays / 2), toEnd));
  }
  // 구간의 반폭에 쓰는 값(창의 알려진 날)
  const n = known.length;
  const xbar = n > 0 ? known.reduce((s, p) => s + p[0], 0) / n : 0;
  const sxx = known.reduce((s, p) => s + (p[0] - xbar) ** 2, 0);
  const sse = fitted ? known.reduce((s, p) => s + (p[1] - (a + b * p[0])) ** 2, 0) : 0;
  const sd = n > 2 ? Math.sqrt(sse / (n - 2)) : 0;
  const half = (x: number) =>
    n > 2 && sxx > 0 ? t90(n - 2) * sd * Math.sqrt(1 + 1 / n + (x - xbar) ** 2 / sxx) : 0;

  const out: Projection = {
    times: [],
    daily: [],
    line: [],
    upper: [],
    lower: [],
    capacity: [],
    warn: [],
  };
  const push = (t: number, daily: number | null) => {
    const x = daysFrom(today, t);
    out.times.push(t);
    out.daily.push(daily);
    out.line.push(fitted ? a + b * x : null);
    const future = fitted && x >= 0;
    out.upper.push(future ? a + b * x + half(x) : null);
    out.lower.push(future ? Math.max(0, a + b * x - half(x)) : null);
    out.capacity.push(trend.capacity);
    out.warn.push(trend.capacity * WARN_RATIO);
  };
  for (const d of trend.daily) {
    push(d.t, d.value != null && Number.isFinite(d.value) ? d.value : null);
  }
  for (let x = 0; x <= ahead; x += 1) {
    push(today + x * DAY_MS, null);
  }
  return out;
}

/** 가장 먼저 차는 풀(사용): 가득 차는 날이 가장 이른 것, 없으면 지금 사용률이 가장 높은 것 */
export function firstFullPool(pools: readonly PoolForecast[]): PoolForecast | undefined {
  const share = (p: PoolForecast) =>
    p.used.capacity > 0 && p.used.current != null ? p.used.current / p.used.capacity : 0;
  const when = (p: PoolForecast) =>
    p.used.status === "already_full" ? 0 : (p.used.full_range?.early ?? p.used.full_at);
  return [...pools].sort((x, y) => {
    const wx = when(x);
    const wy = when(y);
    if (wx != null && wy != null && wx !== wy) return wx - wy;
    if (wx != null && wy == null) return -1;
    if (wx == null && wy != null) return 1;
    // 가득 찰 날을 모르면 자료가 모자란 풀(막 만든 풀)보다 기록이 있는 풀을 먼저
    const sx = x.used.status === "insufficient_data" ? 1 : 0;
    const sy = y.used.status === "insufficient_data" ? 1 : 0;
    return sx - sy || share(y) - share(x) || x.pool.localeCompare(y.pool);
  })[0];
}

// ---- 예측 범위·자원 ----

export type Scope =
  { kind: "cluster" } | { kind: "node"; node: NodeForecast } | { kind: "pool"; pool: PoolForecast };

export type Resource =
  "cpu" | "memory" | "vcpus_alloc" | "memory_alloc" | "data_fs" | "used" | "provisioned";

/** 차트 색(`--chart-N`의 N − 1): CPU·vCPU 1, 메모리 2, 스토리지 3 */
export const RESOURCE_COLOR: Record<Resource, number> = {
  cpu: 0,
  vcpus_alloc: 0,
  memory: 1,
  memory_alloc: 1,
  data_fs: 2,
  used: 2,
  provisioned: 2,
};

/** 범위의 자원과 예측(차례대로) */
export function trendsOf(scope: Scope, forecast: ForecastResponse): [Resource, Trend][] {
  switch (scope.kind) {
    case "cluster": {
      const c = forecast.cluster;
      return [
        ["cpu", c.cpu],
        ["memory", c.memory],
        ["vcpus_alloc", c.vcpus_alloc],
        ["memory_alloc", c.memory_alloc],
      ];
    }
    case "node": {
      const n = scope.node;
      return [
        ["cpu", n.cpu],
        ["memory", n.memory],
        ["vcpus_alloc", n.vcpus_alloc],
        ["memory_alloc", n.memory_alloc],
        ["data_fs", n.data_fs],
      ];
    }
    case "pool":
      return [
        ["used", scope.pool.used],
        ["provisioned", scope.pool.provisioned],
      ];
  }
}

/** 범위 고르기의 풀 값: 공유 풀 "pool:<id>", 노드 로컬 풀은 노드마다 줄이 있어 "pool:<id>@<노드>" */
export function poolScope(p: PoolForecast): string {
  return p.shared ? `pool:${p.id}` : `pool:${p.id}@${p.node}`;
}

/** 풀 줄의 이름: 노드 로컬 풀은 노드를 붙인다 */
export function poolName(p: PoolForecast): string {
  return p.shared ? p.pool : `${p.pool} (${p.node})`;
}

/** 범위 고르기의 값: "cluster", "node:<id>", [poolScope] */
export function scopeOf(value: string, forecast: ForecastResponse): Scope {
  const [kind, id] = value.split(":");
  if (kind === "node") {
    const node = forecast.nodes.find((n) => n.id === id);
    if (node) return { kind: "node", node };
  }
  if (kind === "pool") {
    const pool =
      forecast.pools.find((p) => poolScope(p) === value) ??
      forecast.pools.find((p) => p.id === id?.split("@")[0]);
    if (pool) return { kind: "pool", pool };
  }
  return { kind: "cluster" };
}

// ---- 시뮬레이션 단계 편집 ----

export type StepKind = "fail" | "add_vms" | "add_nodes" | "drain";
export const STEP_KINDS: readonly StepKind[] = ["fail", "add_vms", "add_nodes", "drain"];
/** 서버 한도(`POST /simulate`): 단계 1~16, VM 더하기 합 ≤ 500, 노드 더하기 합 ≤ 32 */
export const MAX_STEPS = 16;
export const MAX_VMS = 500;
export const MAX_NODES = 32;

/** 화면의 단계 하나(입력 글 그대로 — 보낼 때 `stepsBody`가 숫자로) */
export type StepForm =
  | { kind: "fail"; nodes: string[]; tag: string }
  | {
      kind: "add_vms";
      count: string;
      vcpus: string;
      memoryGib: string;
      pool: string;
      diskGib: string;
      /** "" HA 아님, "*" HA(그룹 없음), 그 밖은 HA 그룹 이름 */
      ha: string;
    }
  | { kind: "add_nodes"; like: string; count: string }
  | { kind: "drain"; node: string };

export function newStep(kind: StepKind, firstNode = ""): StepForm {
  switch (kind) {
    case "fail":
      return { kind, nodes: firstNode ? [firstNode] : [], tag: "" };
    case "add_vms":
      return { kind, count: "1", vcpus: "2", memoryGib: "4", pool: "", diskGib: "", ha: "*" };
    case "add_nodes":
      return { kind, like: firstNode, count: "1" };
    case "drain":
      return { kind, node: firstNode };
  }
}

const whole = (s: string) => (/^\d+$/.test(s.trim()) ? Number(s.trim()) : Number.NaN);
const positive = (s: string) => {
  const v = Number(s.trim());
  return s.trim() !== "" && Number.isFinite(v) && v > 0 ? v : Number.NaN;
};

/** 단계의 잘못(번역 키) — 없으면 `undefined` */
export function stepError(step: StepForm): string | undefined {
  switch (step.kind) {
    case "fail":
      if (step.tag.trim()) {
        return /^[^=\s]+=[^=\s]*$/.test(step.tag.trim()) ? undefined : "capacityPlan.sim.err.tag";
      }
      return step.nodes.length > 0 ? undefined : "capacityPlan.sim.err.failNodes";
    case "add_vms": {
      const count = whole(step.count);
      if (!(count >= 1 && count <= MAX_VMS)) return "capacityPlan.sim.err.vmCount";
      if (!(whole(step.vcpus) >= 1)) return "capacityPlan.sim.err.vcpus";
      if (Number.isNaN(positive(step.memoryGib))) return "capacityPlan.sim.err.memory";
      if (step.pool && Number.isNaN(positive(step.diskGib))) return "capacityPlan.sim.err.disk";
      return undefined;
    }
    case "add_nodes": {
      if (!step.like) return "capacityPlan.sim.err.like";
      const count = whole(step.count);
      return count >= 1 && count <= MAX_NODES ? undefined : "capacityPlan.sim.err.nodeCount";
    }
    case "drain":
      return step.node ? undefined : "capacityPlan.sim.err.drainNode";
  }
}

/** 단계 목록 전체의 잘못(합 한도) */
export function stepsError(steps: readonly StepForm[]): string | undefined {
  if (steps.length === 0) return "capacityPlan.sim.err.none";
  let vms = 0;
  let nodes = 0;
  for (const s of steps) {
    if (s.kind === "add_vms") vms += whole(s.count) || 0;
    if (s.kind === "add_nodes") nodes += whole(s.count) || 0;
  }
  if (vms > MAX_VMS) return "capacityPlan.sim.err.vmTotal";
  if (nodes > MAX_NODES) return "capacityPlan.sim.err.nodeTotal";
  return undefined;
}

const GIB = 1024 ** 3;

/** 화면 단계 → `POST /simulate`의 단계(잘못이 없을 때만 부른다) */
export function stepBody(step: StepForm): SimStep {
  switch (step.kind) {
    case "fail":
      return step.tag.trim()
        ? { fail: { node_tag: step.tag.trim() } }
        : { fail: { nodes: [...step.nodes] } };
    case "add_vms": {
      const body: Extract<SimStep, { add_vms: unknown }>["add_vms"] = {
        count: whole(step.count),
        vcpus: whole(step.vcpus),
        memory_mib: Math.round(positive(step.memoryGib) * 1024),
      };
      if (step.pool) {
        body.disks = [{ pool: step.pool, size_bytes: Math.round(positive(step.diskGib) * GIB) }];
      }
      if (step.ha) {
        body.ha = step.ha === "*" ? {} : { group: step.ha };
      }
      return { add_vms: body };
    }
    case "add_nodes":
      return { add_nodes: { like: step.like, count: whole(step.count) } };
    case "drain":
      return { drain: { node: step.node } };
  }
}

/**
 * 같은 단계의 CLI 파일(`orbivisorctl simulate -f steps.yaml`): 단계마다 한 줄, 값은 JSON 흐름 모양(YAML이 그대로 읽는다 —
 * 따옴표·이스케이프를 따로 셈하지 않는다).
 */
export function stepsYaml(steps: readonly SimStep[]): string {
  const lines = steps.map((step) => {
    const [kind, value] = Object.entries(step)[0]!;
    return `- ${kind}: ${JSON.stringify(value)}`;
  });
  return ["# orbivisorctl simulate -f steps.yaml", ...lines, ""].join("\n");
}
