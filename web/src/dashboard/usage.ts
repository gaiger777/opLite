// 홈의 사용(실시간) 자료(계획 80-5): 노드는 1시간이면 5초 지표(`GET /metrics/nodes?since=`)를 쌓고, 더 긴 기간은 노드마다
// 기록(`/nodes/{key}/metrics/history`)이다. VM은 사용 목록(`GET /metrics/vms`, 80-4)의 최근 10분 점을 쌓고 긴 기간은 VM
// 기록이다. 보이지 않는 탭에서는 react-query가 폴링을 멈춘다(`refetchIntervalInBackground: false`).
import { useQuery, useQueryClient } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePrincipal } from "@/auth/AuthProvider";
import type { components } from "@/api/schema";
import { formatValue } from "@/charts/format";
import { RANGES, type HistoryReply, type Range } from "@/charts/metrics";

export type NodeSample = components["schemas"]["NodeSample"];
export type VmSample = components["schemas"]["VmSample"];
export type VmUsage = components["schemas"]["VmUsage"];
export type VmUsageResponse = components["schemas"]["VmUsageResponse"];
export type VmSort = "cpu" | "memory" | "disk_io" | "network";

/**
 * 홈 기간 — 클러스터 부하 차트와 같은 다섯(1시간·1일·1주·1개월·1년). 홈 머리의 고르기 하나가 노드별 현황·VM별 사용량·클러스터
 * 부하를 함께 정한다(사용자 피드백 — 고르기가 둘이면 헷갈린다).
 */
export const HOME_RANGES = RANGES;
export type HomeRange = Range;

const HOUR = 60 * 60 * 1000;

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

/** 노드 id → 최근 1시간의 5초 점, 지난 답에 있던 노드 */
export interface NodeLive {
  series: Record<string, NodeSample[]>;
  answered: string[];
}

export const NODE_LIVE_KEY = ["home", "nodes-live"] as const;

export async function fetchNodeLive(prev: NodeLive | undefined): Promise<NodeLive> {
  // `since`는 지난번에 답한 노드만으로 정한다. 답하지 않은(끊긴·뺀) 노드의 옛 끝 시각에 묶이면 5초마다 살아 있는 모든
  // 노드의 1시간 치를 다시 받는다(리뷰 C1). 돌아온 노드는 그 `since` 뒤의 점부터 잇는다(사이는 빈다).
  const since = prev ? minLast(prev.answered.map((id) => prev.series[id] ?? [])) : undefined;
  const res = await call(
    api.GET("/metrics/nodes", { params: { query: since === undefined ? {} : { since } } }),
  );
  // 이번에 답하지 않은 노드는 마지막으로 받은 점을 둔다(선이 끊기지 않게 — 카드가 따로 "닿지 않음"을 보인다).
  const series: NodeLive["series"] = { ...prev?.series };
  for (const s of res.nodes) {
    series[s.node] = mergeSamples(prev?.series[s.node] ?? [], s.samples);
  }
  return { series, answered: res.nodes.map((s) => s.node) };
}

/** 모든 노드의 5초 지표(1시간까지 쌓음). 앞 답을 캐시에서 읽어 `since`로 새 점만 묻는다. */
export function useNodeLive(enabled = true) {
  const qc = useQueryClient();
  return useQuery({
    queryKey: NODE_LIVE_KEY,
    queryFn: () => fetchNodeLive(qc.getQueryData<NodeLive>(NODE_LIVE_KEY)),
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
 * 이어 붙인다. 순위가 바뀌어도 이미 받은 VM의 점은 잇는다.
 */
export async function fetchVmUsage(
  sort: VmSort,
  limit: number,
  prev: VmUsageData | undefined,
  now = Date.now(),
): Promise<VmUsageData> {
  const old = new Map((prev?.vms ?? []).map((v) => [v.vm, v.samples]));
  const merge = (v: VmUsage): VmUsage => ({
    ...v,
    samples: mergeSamples(old.get(v.vm) ?? [], v.samples),
  });
  if (!prev || prev.vms.length === 0 || now - prev.rankedAt >= RERANK_MS) {
    const res = await call(api.GET("/metrics/vms", { params: { query: { sort, limit } } }));
    return { ...res, vms: res.vms.map(merge), rankedAt: now };
  }
  // 지난 답에서 읽힌(`ok`) VM만으로 정한다 — 꺼진·닿지 않는 VM의 옛 점에 묶이지 않게(리뷰 C1)
  const since = minLast(prev.vms.filter((v) => v.usage === "ok").map((v) => v.samples));
  const res = await call(
    api.GET("/metrics/vms", {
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

export function useVmUsage(sort: VmSort, limit: number, enabled = true) {
  const qc = useQueryClient();
  const key = vmUsageKey(sort, limit);
  return useQuery({
    queryKey: key,
    queryFn: () => fetchVmUsage(sort, limit, qc.getQueryData<VmUsageData>(key)),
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
