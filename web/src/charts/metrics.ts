import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useContext, useEffect, useSyncExternalStore } from "react";

import { call, useApi } from "@/api/client";
import { listKey, type List } from "@/api/live";
import { appendPoint, MetricsContext, type MetricsTarget } from "@/api/metricsStream";
import type { components } from "@/api/schema";
import type { Unit } from "@/charts/format";

type Schemas = components["schemas"];
export type HistoryReply = Schemas["HistoryReply"];
export type ClusterHistory = Schemas["ClusterHistoryResponse"];
export type Cf = Schemas["Cf"];
export type Stat = Schemas["Stat"];
export type Pct = Schemas["Pct"];

/** 범위 고르기의 값. API의 `range`와 같다(1개월 30일, 1년 365일, 모두 지금에서 끝난다). */
export const RANGES = ["hour", "day", "week", "month", "year"] as const;
export type Range = (typeof RANGES)[number];

/** 1시간은 5초 점을 따라가고, 더 긴 범위는 1분마다 다시 읽는다(설계 §12). */
export function refetchMs(range: Range): number {
  return range === "hour" ? 5_000 : 60_000;
}

export { formatValue, type Unit } from "@/charts/format";

/** 차트 하나: 제목 키(`metrics.chart.<id>`), 단위, 그릴 칸(API 열 이름, 칸 이름 키 `metrics.field.<field>`) */
export interface ChartSpec {
  id: "cpu" | "memory" | "disk" | "network";
  unit: Unit;
  fields: string[];
}

/** 노드와 클러스터의 차트 넷 */
export const NODE_CHARTS: ChartSpec[] = [
  { id: "cpu", unit: "percent", fields: ["cpu"] },
  { id: "memory", unit: "mib", fields: ["mem_used", "mem_total"] },
  { id: "disk", unit: "bytesRate", fields: ["disk_read", "disk_write"] },
  { id: "network", unit: "bytesRate", fields: ["net_rx", "net_tx"] },
];

/** VM의 차트 넷 */
export const VM_CHARTS: ChartSpec[] = [
  { id: "cpu", unit: "percent", fields: ["cpu"] },
  { id: "memory", unit: "mib", fields: ["mem_rss"] },
  { id: "disk", unit: "bytesRate", fields: ["disk_read", "disk_write"] },
  { id: "network", unit: "bytesRate", fields: ["net_rx", "net_tx"] },
];

/** 차트가 그리는 응답의 부분. 노드·VM 기록과 클러스터 모으기가 같은 모양이다. */
export interface Series {
  start: number;
  step_ms: number;
  columns: Record<string, Cf>;
  stats?: Record<string, Stat>;
  pct?: Record<string, Pct>;
  covered_from?: number;
}

/** 점마다의 시각(유닉스 ms, 칸의 시작). 가장 긴 열의 길이만큼 */
export function pointTimes(series: Series, fields: string[]): number[] {
  const n = Math.max(0, ...fields.map((f) => series.columns[f]?.avg.length ?? 0));
  return Array.from({ length: n }, (_, i) => series.start + i * series.step_ms);
}

/**
 * 칸 하나의 범위 요약. 서버가 셈한 `stats`가 있으면 그것을, 없으면(클러스터 모으기는 AVG 열만) AVG 열에서 셈한다:
 * 평균은 아는 값의 평균, 최대·최소는 그 열의 최대·최소다.
 */
export function fieldStats(series: Series, field: string): Stat {
  const given = series.stats?.[field];
  if (given) {
    return given;
  }
  const known = (series.columns[field]?.avg ?? []).filter((v): v is number => v !== null);
  if (known.length === 0) {
    return { avg: null, max: null, min: null };
  }
  return {
    avg: known.reduce((a, b) => a + b, 0) / known.length,
    max: Math.max(...known),
    min: Math.min(...known),
  };
}

/** 스트림으로 점을 받는 동안의 다시 읽기 간격(요약 `stats`·`pct`를 새로 하고 어긋남을 바로잡는다) */
const STREAMING_REFETCH_MS = 60_000;

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function subscribeVisibility(onChange: () => void) {
  document.addEventListener("visibilitychange", onChange);
  return () => document.removeEventListener("visibilitychange", onChange);
}

const noWatch = () => () => {};

/**
 * 1시간 기록을 watch 연결의 지표 스트림으로 이어 붙인다(계획 100-4). 구독이 확인되면(첫 점) 한 번 다시 읽어 빈 구간을 메우고,
 * 틱을 놓치면(`gap`) 한 번 다시 읽는다. 스트림 중이면 참 — 그동안은 5초 폴링 대신 1분마다 다시 읽는다. 연결이 끊기거나 거절되거나
 * 탭이 숨으면 거짓(지금처럼 폴링, 숨은 탭은 폴링도 멈춘다). `key`가 이름이면(노드) 노드 목록에서 id를 찾는다.
 */
function useHistoryStream(
  kind: MetricsTarget["kind"],
  key: string,
  range: Range,
  enabled: boolean,
): boolean {
  const hub = useContext(MetricsContext);
  const queryClient = useQueryClient();
  const visible = useSyncExternalStore(
    subscribeVisibility,
    () => document.visibilityState !== "hidden",
  );
  const id = UUID.test(key)
    ? key
    : kind === "node"
      ? queryClient
          .getQueryData<List<{ id: string; name: string }>>(listKey("node"))
          ?.items.find((n) => n.name === key)?.id
      : undefined;
  const on = hub !== null && enabled && range === "hour" && visible && id !== undefined;
  useEffect(() => {
    if (!on) {
      return;
    }
    const queryKey = ["history", kind, key, range];
    return hub.subscribe({ kind, id }, (event) => {
      if (event.type === "sample") {
        queryClient.setQueryData<HistoryReply>(
          queryKey,
          (series) => series && appendPoint(series, event.at, event.values),
        );
      }
      if (event.type === "gap" || event.first) {
        void queryClient.invalidateQueries({ queryKey, exact: true });
      }
    });
  }, [on, hub, kind, id, key, range, queryClient]);
  return useSyncExternalStore(hub?.watch ?? noWatch, () => on && hub.streaming({ kind, id }));
}

/** 노드 지표 기록 */
export function useNodeHistory(key: string, range: Range, enabled = true) {
  const api = useApi();
  const streaming = useHistoryStream("node", key, range, enabled);
  return useQuery({
    queryKey: ["history", "node", key, range],
    queryFn: () =>
      call(
        api.GET("/nodes/{key}/metrics/history", { params: { path: { key }, query: { range } } }),
      ),
    refetchInterval: streaming ? STREAMING_REFETCH_MS : refetchMs(range),
    enabled,
  });
}

/** VM 지표 기록(VM 주인 노드가 답한다) */
export function useVmHistory(key: string, range: Range, enabled = true) {
  const api = useApi();
  const streaming = useHistoryStream("vm", key, range, enabled);
  return useQuery({
    queryKey: ["history", "vm", key, range],
    queryFn: () =>
      call(api.GET("/vms/{key}/metrics/history", { params: { path: { key }, query: { range } } })),
    refetchInterval: streaming ? STREAMING_REFETCH_MS : refetchMs(range),
    enabled,
  });
}

/** 클러스터 모으기(클러스터 열·노드 줄·상위 VM·풀). 대시보드 위젯들이 같은 캐시를 나눠 쓴다. */
export function useClusterHistory(range: Range, enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["history", "cluster", range],
    queryFn: () => call(api.GET("/metrics/cluster", { params: { query: { range } } })),
    refetchInterval: refetchMs(range),
    enabled,
  });
}
