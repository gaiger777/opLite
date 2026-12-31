// 홈의 사용(실시간) 자료(계획 80-5): 노드는 1시간이면 5초 지표(`GET /metrics/nodes?since=`)를 쌓고, 더 긴 기간은 노드마다
// 기록(`/nodes/{key}/metrics/history`)이다. VM은 사용 목록(`GET /metrics/vms`, 80-4)의 최근 10분 점을 쌓고 긴 기간은 VM
// 기록이다. 보이지 않는 탭에서는 react-query가 폴링을 멈춘다(`refetchIntervalInBackground: false`).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useSyncExternalStore } from "react";

import { api, type ApiClient, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import { usePrincipal } from "@/auth/AuthProvider";
import type { components } from "@/api/schema";
import { formatValue } from "@/charts/format";
import { RANGES, type HistoryReply, type Range } from "@/charts/metrics";
import { readUserPref, writeUserPref } from "@/lib/prefs";

export type NodeSample = components["schemas"]["NodeSample"];
export type VmSample = components["schemas"]["VmSample"];
export type VmUsage = components["schemas"]["VmUsage"];
export type VmUsageResponse = components["schemas"]["VmUsageResponse"];
export type VmSort = "cpu" | "memory" | "disk_io" | "network";

/**
 * 홈 기간 — 다섯(1시간·1일·1주·1개월·1년). 차트마다 제 기간을 고른다(대시보드 2차 — 사용자: "각 차트별로"): 자원 카드 넷(CPU·
 * 메모리·스토리지·네트워크), 노드별 현황, VM별 사용량, 스토리지 풀, 클러스터 부하. 홈 머리의 고르기 하나는 없앴다 — 두 층이면
 * 어느 것이 이기는지 헷갈린다.
 */
export const HOME_RANGES = RANGES;
export type HomeRange = Range;

const MINUTE = 60 * 1000;
const HOUR = 60 * MINUTE;

/** 옛 홈 기간(1h·6h·24h·7d·30d·1y)을 가까운 새 값으로. 6시간은 1시간보다 1일 쪽(비율 4배 대 6배)이다. */
const OLD_RANGES: Record<string, HomeRange> = {
  "1h": "hour",
  "6h": "day",
  "24h": "day",
  "7d": "week",
  "30d": "month",
  "1y": "year",
};

/** 저장된 홈 기간 → 지금 값(모르면 1시간) */
export function homeRangeOf(saved: string | null | undefined): HomeRange {
  if (!saved) return "hour";
  return HOME_RANGES.find((r) => r === saved) ?? OLD_RANGES[saved] ?? "hour";
}

/** 제 기간을 가진 홈 차트(사용자별로 `home.range.<id>`에 기억한다) */
export const HOME_CHARTS = [
  "cpu",
  "memory",
  "disk",
  "network",
  "nodes",
  "vms",
  "clusterCharts",
] as const;
export type HomeChart = (typeof HOME_CHARTS)[number];

const rangeKey = (chart: HomeChart) => `home.range.${chart}`;

/**
 * 차트 하나의 저장된 기간. 차트별 값이 없으면 옛 홈 머리의 기간(`home.range` — 1차 대시보드까지 하나였다)을 따른다: 그때 고른
 * 기간이 모든 차트의 처음 값이 된다.
 */
export function readChartRange(user: string, chart: HomeChart): HomeRange {
  return homeRangeOf(readUserPref(user, rangeKey(chart)) ?? readUserPref(user, "home.range"));
}

const rangeListeners = new Set<() => void>();
const subscribeRange = (listener: () => void) => {
  rangeListeners.add(listener);
  return () => {
    rangeListeners.delete(listener);
  };
};

/**
 * 차트 하나의 기간(사용자별로 기억 — 다시 열어도 그대로). 같은 차트를 그리는 곳(자원 카드와 그 큰 차트 대화상자)이 같은 값을
 * 본다 — 한쪽에서 바꾸면 다른 쪽도 곧바로 바뀐다(저장값이 곧 상태다).
 */
export function useChartRange(chart: HomeChart): [HomeRange, (r: HomeRange) => void] {
  const { user } = usePrincipal();
  const range = useSyncExternalStore(subscribeRange, () => readChartRange(user, chart));
  return [
    range,
    (r) => {
      writeUserPref(user, rangeKey(chart), r);
      for (const listener of rangeListeners) listener();
    },
  ];
}

/** 그 기간의 차트가 새 점을 받는 간격(초) — 카드가 "5초마다"·"1분마다"로 말한다 */
export const refreshSecs = (range: HomeRange) => (range === "hour" ? LIVE_MS : HISTORY_MS) / 1000;

/** 좁은 칸의 값 글: CPU %, 속도·메모리는 10 넘으면 소수 없이("44 MiB/s"). 홈 VM 위젯과 VM 목록(첫 묶음)이 함께 쓴다(리뷰 C6). */
export const pctText = (v: number) => `${Math.round(v)} %`;
export function rateText(v: number): string {
  if (!Number.isFinite(v)) return formatValue(v, "bytesRate");
  // 1000 넘는 값은 다음 단위로("1022 KiB/s" → "1 MiB/s") — 좁은 값 칸의 글이 9자를 넘지 않게
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let value = Math.max(0, v);
  let unit = 0;
  while (value >= 999.5 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const shown = value >= 10 ? Math.round(value) : +value.toFixed(1);
  return `${shown} ${units[unit]}/s`;
}
export const memText = (v: number) => formatValue(v, "mib").replace(/^(\d{2,})\.\d /, "$1 ");

/** 실시간 폴링(5초 지표)과 기록 다시 읽기 */
export const LIVE_MS = 5_000;
export const HISTORY_MS = 60_000;
/** VM 순위는 1분마다 다시 매긴다(그 사이 5초 폴링은 같은 VM의 새 점만 — 줄이 5초마다 뛰지 않게). */
export const RERANK_MS = 60_000;
/** 기록 한 줄의 점 수(스파크라인 폭에 넉넉함) */
const HISTORY_POINTS = 120;

/** 차트 하나에 그릴 값(시각 순). 모르는 점은 `null` */
export interface Trend {
  t: number[];
  cpu: (number | null)[];
  /** 노드: 사용 %, VM: RSS MiB */
  mem: (number | null)[];
  /** 디스크 읽기 + 쓰기 바이트/초 */
  io: (number | null)[];
  /** 네트워크 받기 + 보내기 바이트/초(차트), 받기·보내기 따로(값 글) */
  net: (number | null)[];
  rx: (number | null)[];
  tx: (number | null)[];
}

const sum = (a?: number | null, b?: number | null) =>
  (a ?? null) === null && (b ?? null) === null ? null : (a ?? 0) + (b ?? 0);

/** 같은 열의 끝 값(모르는 점은 건너뛴다) */
export function lastValue(values: readonly (number | null)[]): number | null {
  for (let i = values.length - 1; i >= 0; i -= 1) {
    const v = values[i];
    if (v !== null && v !== undefined) return v;
  }
  return null;
}

/**
 * 옛 점 뒤에 새 점을 잇는다(마지막 시각 뒤의 것만 — `since`를 여러 노드의 가장 이른 값으로 물어 겹친다). `windowMs`보다 오래된
 * 점은 버린다(끝 점 기준 — 노드 시계).
 */
export function mergeSamples<S extends { t: number }>(
  old: readonly S[],
  fresh: readonly S[],
  windowMs = HOUR,
): S[] {
  const lastT = old.at(-1)?.t ?? Number.NEGATIVE_INFINITY;
  const merged = [...old, ...fresh.filter((s) => s.t > lastT)];
  const end = merged.at(-1)?.t ?? 0;
  return merged.filter((s) => s.t > end - windowMs);
}

export const minLast = (series: readonly (readonly { t: number }[])[]) => {
  const lasts = series.flatMap((s) => (s.length > 0 ? [s.at(-1)!.t] : []));
  return lasts.length > 0 ? Math.min(...lasts) : undefined;
};

/** 네트워크 칸: 받기·보내기와 그 합 */
function netOf(samples: readonly { net_rx_bps?: number | null; net_tx_bps?: number | null }[]) {
  return {
    net: samples.map((s) => sum(s.net_rx_bps, s.net_tx_bps)),
    rx: samples.map((s) => s.net_rx_bps ?? null),
    tx: samples.map((s) => s.net_tx_bps ?? null),
  };
}

export function nodeTrend(samples: readonly NodeSample[]): Trend {
  return {
    t: samples.map((s) => s.t),
    cpu: samples.map((s) => s.cpu ?? null),
    mem: samples.map((s) =>
      s.mem_used_mib != null && s.mem_total_mib ? (s.mem_used_mib / s.mem_total_mib) * 100 : null,
    ),
    io: samples.map((s) => sum(s.disk_read_bps, s.disk_write_bps)),
    ...netOf(samples),
  };
}

export function vmTrend(samples: readonly VmSample[]): Trend {
  return {
    t: samples.map((s) => s.t),
    cpu: samples.map((s) => s.cpu ?? null),
    mem: samples.map((s) => s.mem_rss_mib ?? null),
    io: samples.map((s) => sum(s.disk_read_bps, s.disk_write_bps)),
    ...netOf(samples),
  };
}

/** 기록 응답 → 차트 값. 노드 메모리는 `mem_used ÷ mem_total`(%), VM은 `mem_rss`(MiB) */
export function historyTrend(reply: HistoryReply, kind: "node" | "vm"): Trend {
  const col = (f: string) => reply.columns[f]?.avg ?? [];
  const n = Math.max(col("cpu").length, col("disk_read").length);
  const at = <T>(values: readonly T[], i: number) => values[i] ?? null;
  const used = col("mem_used");
  const total = col("mem_total");
  return {
    t: Array.from({ length: n }, (_, i) => reply.start + i * reply.step_ms),
    cpu: Array.from({ length: n }, (_, i) => at(col("cpu"), i)),
    mem: Array.from({ length: n }, (_, i) => {
      if (kind === "vm") return at(col("mem_rss"), i);
      const u = at(used, i);
      const tot = at(total, i);
      return u !== null && tot ? (u / tot) * 100 : null;
    }),
    io: Array.from({ length: n }, (_, i) => sum(at(col("disk_read"), i), at(col("disk_write"), i))),
    net: Array.from({ length: n }, (_, i) => sum(at(col("net_rx"), i), at(col("net_tx"), i))),
    rx: Array.from({ length: n }, (_, i) => at(col("net_rx"), i)),
    tx: Array.from({ length: n }, (_, i) => at(col("net_tx"), i)),
  };
}

/** 클러스터의 5초 점(자원 카드의 1시간 차트). 시각은 5초 눈금에 맞춘 것 */
export interface ClusterLive {
  t: number[];
  /** 스레드 수로 가중한 사용률 % */
  cpu: (number | null)[];
  /** MiB */
  memUsed: (number | null)[];
  memTotal: (number | null)[];
  /** 바이트/초: 디스크 읽기·쓰기와 그 합, 네트워크 받기·보내기와 그 합 */
  read: (number | null)[];
  write: (number | null)[];
  io: (number | null)[];
  rx: (number | null)[];
  tx: (number | null)[];
  net: (number | null)[];
  /**
   * 답은 하지만 새 점이 뒤처진 노드(멈춘 수집·느린 시계·빈 답) — 선의 끝을 이 노드에 맞춰 기다리지 않는다. 카드가 "넣지 못한
   * 노드" 줄에 적는다.
   */
  lagging: string[];
}

const LIVE_FIELDS = [
  "cpu",
  "memUsed",
  "memTotal",
  "read",
  "write",
  "io",
  "rx",
  "tx",
  "net",
] as const;

export const emptyLive = (): ClusterLive => ({
  t: [],
  cpu: [],
  memUsed: [],
  memTotal: [],
  read: [],
  write: [],
  io: [],
  rx: [],
  tx: [],
  net: [],
  lagging: [],
});

/** 가장 새 점에서 이만큼(눈금 수 — 15초) 넘게 뒤처진 노드는 기다리지 않는다 */
export const LIVE_LAG_SLOTS = 3;

/** 한 노드의 앞뒤 점이 이만큼(눈금 수 — 1분) 안에 떨어져 있으면(사이에 빈 눈금 11개까지) 직전 점으로 잇는다(데몬을 다시 시작한 동안) */
export const LIVE_BRIDGE_SLOTS = 12;

/**
 * 노드의 5초 점을 클러스터 한 줄로 모은다(대시보드 2차 — "실시간인데 차트가 느리다": 클러스터 모으기 `/metrics/cluster`의 1시간은
 * 35초 칸이라 선이 35초에 한 번만 나아갔다). 노드마다 재는 때가 몇 초씩 어긋나므로 5초 눈금(`stepMs`)에 맞춰 더한다:
 * - 눈금 하나에 그 노드의 점이 없으면 바로 앞 눈금의 점을 쓴다(5.003초 간격이 눈금 하나를 건너뛸 때).
 * - 점이 잠깐(`LIVE_BRIDGE_SLOTS`) 비었다가 돌아온 노드는 그 사이를 직전 점으로 잇는다 — 노드의 데몬이 다시 시작하는 몇 초 동안
 *   클러스터 메모리 전체가 노드 하나만큼 줄어 보이지 않게. 더 길면 정말 빠진 것이라 잇지 않는다.
 * - 끝: 답하는 노드 가운데 가장 새 눈금에서 `LIVE_LAG_SLOTS` 안에 있는 노드들이 **모두 다다른** 눈금까지 — 한 노드만 먼저 온 새
 *   점으로 합이 푹 꺼졌다 올라오지 않게. 그보다 뒤처진 노드(수집이 멈춤·시계가 느림·빈 답)는 기다리지 않고 `lagging`에 적는다 —
 *   노드 하나가 클러스터 선 전체를 얼리지 않는다.
 * - 처음: 끝에서 `windowMs` 앞까지만. 답하지 않게 된 노드의 옛 점이 창 밖이면 버린다(그 옛 시각에서 시작해 몇 천 눈금을 돌고
 *   평균·최대에 그 노드만의 값이 섞이던 것 — 리뷰 1).
 * - CPU는 노드 스레드 수(`cpus`)로 가중한 %, 나머지는 합. 그 눈금에 점이 하나도 없으면 모름(`null`).
 * - `only`: 같은 눈금에서 이 노드의 몫만(더하면 클러스터의 값이 된다 — `ChartBasis`).
 */
export function clusterLive(
  series: Readonly<Record<string, readonly NodeSample[]>>,
  answered: readonly string[],
  cpus: Readonly<Record<string, number>>,
  stepMs = LIVE_MS,
  windowMs = HOUR,
  only?: string,
): ClusterLive {
  const slot = (t: number) => Math.round(t / stepMs);
  const out = emptyLive();
  const all = Object.entries(series)
    .filter(([, samples]) => samples.length > 0)
    .map(([id, samples]) => {
      const map = new Map<number, NodeSample>();
      let prev: NodeSample | undefined;
      for (const s of samples) {
        const at = slot(s.t);
        if (prev && at - slot(prev.t) <= LIVE_BRIDGE_SLOTS) {
          for (let gap = slot(prev.t) + 1; gap < at; gap += 1) map.set(gap, prev);
        }
        map.set(at, s);
        prev = s;
      }
      return { id, map, first: slot(samples[0]!.t), last: slot(samples.at(-1)!.t) };
    });
  // 답했지만 점이 하나도 없는 노드도 뒤처진 것이다
  out.lagging = answered.filter((id) => !all.some((n) => n.id === id));
  if (all.length === 0) return out;
  const live = all.filter((n) => answered.includes(n.id));
  const pool = live.length > 0 ? live : all;
  const newest = Math.max(...pool.map((n) => n.last));
  const fresh = pool.filter((n) => n.last >= newest - LIVE_LAG_SLOTS);
  out.lagging.push(...live.filter((n) => !fresh.includes(n)).map((n) => n.id));
  const end = Math.min(...fresh.map((n) => n.last));
  const from = end - Math.round(windowMs / stepMs);
  // 창 안에 점이 있는 노드만(끝 뒤로 앞서 나간 점은 쓰지 않는다)
  const nodes = all.filter((n) => n.last > from && n.first <= end);
  const first = Math.max(from + 1, Math.min(...nodes.map((n) => n.first)));
  const counted = only === undefined ? nodes : nodes.filter((n) => n.id === only);
  for (let at = first; at <= end; at += 1) {
    const here = counted.flatMap((n) => {
      const s = n.map.get(at) ?? n.map.get(at - 1);
      return s ? [{ s, weight: cpus[n.id] ?? 1 }] : [];
    });
    const total = (pick: (s: NodeSample) => number | null | undefined) =>
      here.some((h) => pick(h.s) != null) ? here.reduce((a, h) => a + (pick(h.s) ?? 0), 0) : null;
    const known = here.filter((h) => h.s.cpu != null);
    const weight = known.reduce((a, h) => a + h.weight, 0);
    out.t.push(at * stepMs);
    out.cpu.push(weight > 0 ? known.reduce((a, h) => a + h.s.cpu! * h.weight, 0) / weight : null);
    out.memUsed.push(total((s) => s.mem_used_mib));
    out.memTotal.push(total((s) => s.mem_total_mib));
    out.read.push(total((s) => s.disk_read_bps));
    out.write.push(total((s) => s.disk_write_bps));
    out.io.push(total((s) => sum(s.disk_read_bps, s.disk_write_bps)));
    out.rx.push(total((s) => s.net_rx_bps));
    out.tx.push(total((s) => s.net_tx_bps));
    out.net.push(total((s) => sum(s.net_rx_bps, s.net_tx_bps)));
  }
  return out;
}

/** 1시간 차트의 한 점이 담는 5초 점의 수(15초 평균) */
export const LIVE_SMOOTH = 3;

/**
 * 5초 점을 `every`개씩 묶어 평균한다(15초) — 5초 점 그대로는 디스크·네트워크 선이 톱니가 된다. 묶음의 경계는 시각에 맞춰(눈금
 * 번호 ÷ `every`) 지난 점은 다시 바뀌지 않고, **아직 차는 끝 묶음**만 새 5초 점마다 값과 시각(그 묶음의 마지막 점)이 바뀐다 —
 * 그래서 선의 끝이 5초마다 움직인다.
 */
export function smoothLive(live: ClusterLive, every = LIVE_SMOOTH, stepMs = LIVE_MS): ClusterLive {
  const out = { ...emptyLive(), lagging: live.lagging };
  let from = 0;
  while (from < live.t.length) {
    const bucket = Math.floor(Math.round(live.t[from]! / stepMs) / every);
    let to = from;
    while (to < live.t.length && Math.floor(Math.round(live.t[to]! / stepMs) / every) === bucket) {
      to += 1;
    }
    out.t.push(live.t[to - 1]!);
    for (const f of LIVE_FIELDS) {
      const known = live[f].slice(from, to).filter((v): v is number => v !== null);
      out[f].push(known.length > 0 ? known.reduce((a, b) => a + b, 0) / known.length : null);
    }
    from = to;
  }
  return out;
}

/** 1시간 차트의 끝 점에서 노드 `id`의 몫. 끝 묶음(15초)만 보면 되므로 마지막 1분만 모은다. */
export function livePart(
  data: NodeLive,
  cpus: Readonly<Record<string, number>>,
  id: string,
): ReturnType<typeof liveSeries>["columns"] {
  return liveSeries(smoothLive(clusterLive(data.series, data.answered, cpus, LIVE_MS, MINUTE, id)))
    .columns;
}

/**
 * 모은 실시간 선을 기록 응답의 꼴(`start`·`step_ms`·열)로 — 큰 차트 대화상자가 카드와 **같은 자료**를 그린다(1시간: 15초 묶음,
 * 끝 묶음은 차는 중). 열 이름은 클러스터 모으기와 같다.
 */
export function liveSeries(
  live: ClusterLive,
  stepMs = LIVE_MS * LIVE_SMOOTH,
): { start: number; step_ms: number; columns: Record<string, { avg: (number | null)[] }> } {
  const start = live.t.length > 0 ? Math.floor(live.t[0]! / stepMs) * stepMs : 0;
  const col = (avg: (number | null)[]) => ({ avg });
  return {
    start,
    step_ms: stepMs,
    columns: {
      cpu: col(live.cpu),
      mem_used: col(live.memUsed),
      mem_total: col(live.memTotal),
      disk_read: col(live.read),
      disk_write: col(live.write),
      net_rx: col(live.rx),
      net_tx: col(live.tx),
    },
  };
}

/** 노드 id → 최근 1시간의 5초 점, 지난 답에 있던 노드 */
export interface NodeLive {
  series: Record<string, NodeSample[]>;
  answered: string[];
}

export const NODE_LIVE_KEY = ["home", "nodes-live"] as const;

export async function fetchNodeLive(
  prev: NodeLive | undefined,
  client: ApiClient = api,
): Promise<NodeLive> {
  // `since`는 지난번에 답한 노드만으로 정한다. 답하지 않은(끊긴·뺀) 노드의 옛 끝 시각에 묶이면 5초마다 살아 있는 모든
  // 노드의 1시간 치를 다시 받는다(리뷰 C1). 돌아온 노드는 그 `since` 뒤의 점부터 잇는다(사이는 빈다).
  const since = prev ? minLast(prev.answered.map((id) => prev.series[id] ?? [])) : undefined;
  const res = await call(
    client.GET("/metrics/nodes", { params: { query: since === undefined ? {} : { since } } }),
  );
  // 이번에 답하지 않은 노드는 마지막으로 받은 점을 둔다(선이 끊기지 않게 — 카드가 따로 "닿지 않음"을 보인다).
  const series: NodeLive["series"] = { ...prev?.series };
  for (const s of res.nodes) {
    series[s.node] = mergeSamples(prev?.series[s.node] ?? [], s.samples);
  }
  // 답하지 않게 된 노드의 점은 창(1시간)을 벗어나면 버린다 — 영영 쌓아 두지 않는다(리뷰 1)
  const newest = Math.max(...res.nodes.map((s) => series[s.node]?.at(-1)?.t ?? -Infinity));
  for (const [id, samples] of Object.entries(series)) {
    if (Number.isFinite(newest) && (samples.at(-1)?.t ?? -Infinity) <= newest - HOUR) {
      delete series[id];
    }
  }
  return { series, answered: res.nodes.map((s) => s.node) };
}

/** 모든 노드의 5초 지표(1시간까지 쌓음). 앞 답을 캐시에서 읽어 `since`로 새 점만 묻는다. */
export function useNodeLive(enabled = true) {
  const qc = useQueryClient();
  const client = useApi();
  return useQuery({
    queryKey: NODE_LIVE_KEY,
    queryFn: () => fetchNodeLive(qc.getQueryData<NodeLive>(NODE_LIVE_KEY), client),
    refetchInterval: LIVE_MS,
    refetchIntervalInBackground: false,
    enabled,
  });
}

/** 긴 기간의 기록 질의(기록 API의 `range` day·week·month·year) */
export function historyQuery(range: Exclude<HomeRange, "hour">) {
  return { range, points: HISTORY_POINTS };
}

/** 노드 하나의 기간 기록(1시간이면 묻지 않는다 — 실시간 점을 쓴다) */
export function useNodeTrendHistory(key: string, range: HomeRange, enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["history", "node", key, "home", range],
    queryFn: async () =>
      historyTrend(
        await call(
          api.GET("/nodes/{key}/metrics/history", {
            params: { path: { key }, query: historyQuery(range as Exclude<HomeRange, "hour">) },
          }),
        ),
        "node",
      ),
    refetchInterval: HISTORY_MS,
    refetchIntervalInBackground: false,
    enabled: enabled && range !== "hour",
  });
}

export function useVmTrendHistory(key: string, range: HomeRange, enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["history", "vm", key, "home", range],
    queryFn: async () =>
      historyTrend(
        await call(
          api.GET("/vms/{key}/metrics/history", {
            params: { path: { key }, query: historyQuery(range as Exclude<HomeRange, "hour">) },
          }),
        ),
        "vm",
      ),
    refetchInterval: HISTORY_MS,
    refetchIntervalInBackground: false,
    enabled: enabled && range !== "hour",
  });
}

export interface VmUsageData extends VmUsageResponse {
  /** 마지막으로 순위를 매긴 시각(브라우저 시계) */
  rankedAt: number;
}

export const vmUsageKey = (sort: VmSort, limit: number) => ["home", "vm-usage", sort, limit];

/**
 * VM 사용 목록. 1분마다(또는 처음) `sort`·`limit`로 순위를 매기고, 그 사이 5초마다는 같은 VM들의 새 점만(`vms`·`since`) 물어
 * 이어 붙인다. 순위가 바뀌어도 이미 받은 VM의 점은 잇는다. `windowMs`를 주면 순위를 매길 때도 점을 그만큼만(처음) 또는
 * 지난번 뒤로만 받는다 — VM 100개를 노드별로 묶는 홈 보기가 1분마다 VM마다 점 120개(수 MB)를 다시 받지 않게.
 */
export async function fetchVmUsage(
  sort: VmSort,
  limit: number,
  prev: VmUsageData | undefined,
  now = Date.now(),
  windowMs?: number,
  client: ApiClient = api,
): Promise<VmUsageData> {
  const old = new Map((prev?.vms ?? []).map((v) => [v.vm, v.samples]));
  const merge = (v: VmUsage): VmUsage => ({
    ...v,
    samples: mergeSamples(old.get(v.vm) ?? [], v.samples),
  });
  if (!prev || prev.vms.length === 0 || now - prev.rankedAt >= RERANK_MS) {
    const after =
      windowMs === undefined
        ? undefined
        : (minLast((prev?.vms ?? []).filter((v) => v.usage === "ok").map((v) => v.samples)) ??
          now - windowMs);
    const res = await call(
      client.GET("/metrics/vms", {
        params: { query: { sort, limit, ...(after === undefined ? {} : { since: after }) } },
      }),
    );
    return { ...res, vms: res.vms.map(merge), rankedAt: now };
  }
  // 지난 답에서 읽힌(`ok`) VM만으로 정한다 — 꺼진·닿지 않는 VM의 옛 점에 묶이지 않게(리뷰 C1)
  const since = minLast(prev.vms.filter((v) => v.usage === "ok").map((v) => v.samples));
  const res = await call(
    client.GET("/metrics/vms", {
      params: {
        query: {
          vms: prev.vms.map((v) => v.vm).join(","),
          limit,
          ...(since === undefined ? {} : { since }),
        },
      },
    }),
  );
  const byId = new Map(res.vms.map((v) => [v.vm, v]));
  // 순서는 지난 순위 그대로(지워졌거나 읽을 수 없게 된 VM은 빠진다), 합계·닿지 않은 노드는 새 답
  const vms = prev.vms.flatMap((v) => {
    const fresh = byId.get(v.vm);
    return fresh ? [merge(fresh)] : [];
  });
  return { ...res, total: prev.total, vms, rankedAt: prev.rankedAt };
}

export function useVmUsage(sort: VmSort, limit: number, enabled = true, windowMs?: number) {
  const qc = useQueryClient();
  const client = useApi();
  const key = vmUsageKey(sort, limit);
  return useQuery({
    queryKey: key,
    queryFn: () =>
      fetchVmUsage(sort, limit, qc.getQueryData<VmUsageData>(key), Date.now(), windowMs, client),
    refetchInterval: LIVE_MS,
    refetchIntervalInBackground: false,
    enabled,
  });
}

/** VM 사용 목록 기능(서버 `VM_METRICS_LIST`) — 접속한 노드가 알릴 때만 끝점을 쓴다. */
export const VM_METRICS_FEATURE = "vm-metrics-list";

/**
 * 접속한 노드(`whoami`의 `node`, 없으면 `/cluster`의 `node`)가 VM 사용 목록을 아는지: `yes`·`no`(옛 노드 — 업그레이드 중)·
 * `pending`. 노드를 읽을 수 없으면(폴더 사용자 — 끝점이 읽을 수 있는 VM만 준다) 물어 본다(`yes`).
 */
export function useVmUsageSupport(clusterRead: boolean): "yes" | "no" | "pending" {
  const api = useApi();
  const serving = usePrincipal().node?.id;
  const nodes = useList("node");
  const cluster = useQuery({
    queryKey: ["cluster"],
    queryFn: () => call(api.GET("/cluster")),
    enabled: clusterRead && !serving,
  });
  const id = serving ?? cluster.data?.node;
  if (!clusterRead || nodes.isError || (!serving && cluster.isError)) return "yes";
  if (!id || !nodes.data) return "pending";
  const me = nodes.data.find((n) => n.id === id);
  if (!me) return "yes";
  return (me.status.features ?? []).includes(VM_METRICS_FEATURE) ? "yes" : "no";
}
