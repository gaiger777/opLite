// 부하 분산 모니터링(계획 178)의 질의와 순수 도움 함수
import { useQuery } from "@tanstack/react-query";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { type Cf, type Range, refetchMs } from "@/charts/metrics";
import type { ChartMark } from "@/charts/TimeChart";
import type { Autoscale } from "@/lb/autoscale/autoscale";

type Schemas = components["schemas"];
export type LbMetrics = Schemas["LoadBalancerMetrics"];
export type LbMemberTraffic = Schemas["LbMemberTraffic"];

export function useLbMetrics(id: string, range: Range) {
  const api = useApi();
  return useQuery({
    queryKey: ["lb-metrics", id, range],
    queryFn: () =>
      call(
        api.GET("/load-balancers/{key}/metrics", {
          params: { path: { key: id }, query: { range } },
        }),
      ),
    refetchInterval: refetchMs(range),
  });
}

/** 목록의 작은 그래프: 부하 분산기마다 지난 1시간의 초당 새 연결 */
export function useLbRates(enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: ["lb-metrics", "list"],
    queryFn: () => call(api.GET("/metrics/load-balancers")),
    refetchInterval: 60_000,
    enabled,
  });
}

/** 멤버마다 새 연결의 몫(0~1). 새 연결이 없으면 열린 연결의 몫이고, 둘 다 없으면 0이다. 몫은 같은 리스너와 규칙 안에서 센다. */
export function shares(members: readonly LbMemberTraffic[]): number[] {
  return members.map((m) => {
    const same = members.filter((o) => o.listener === m.listener && o.rule === m.rule);
    for (const key of ["new", "open"] as const) {
      const sum = same.reduce((a, o) => a + o[key], 0);
      if (sum > 0) {
        return m[key] / sum;
      }
    }
    return 0;
  });
}

const MARKS = [
  ["lb_scale_out", "▲"],
  ["lb_scale_in", "▼"],
  ["lb_scale_failed", "✕"],
] as const;

type ScaleSeries = Pick<LbMetrics, "start" | "step_ms"> & { autoscale: Record<string, Cf> };

/** 늘림·줄임·실패가 있은 칸(MAX가 0보다 크다)의 표시와 그 수 */
export function scaleMarks(m: ScaleSeries): { marks: ChartMark[]; counts: number[] } {
  const marks: ChartMark[] = [];
  const counts = MARKS.map(([field, symbol]) => {
    let n = 0;
    (m.autoscale[field]?.max ?? []).forEach((v, i) => {
      if ((v ?? 0) > 0) {
        n += 1;
        marks.push({
          time: m.start + i * m.step_ms,
          symbol,
          ...(field === "lb_scale_failed" && { tone: "danger" as const }),
        });
      }
    });
    return n;
  });
  return { marks, counts };
}

/** 끝에서부터 `ok`인 칸이 이어진 분(아무 열도 모르는 칸은 건너뛴다) */
function lasting(
  columns: (number | null)[][],
  stepMs: number,
  ok: (v: (number | null)[]) => boolean,
) {
  const n = Math.max(0, ...columns.map((c) => c.length));
  let from = n;
  for (let i = n - 1; i >= 0; i -= 1) {
    const slot = columns.map((c) => c[i] ?? null);
    if (slot.every((v) => v === null)) {
      continue;
    }
    if (!ok(slot)) {
      break;
    }
    from = i;
  }
  return Math.floor(((n - from) * stepMs) / 60_000);
}

/**
 * 지금 이어지고 있는 조건과 그 분: 늘림 기준 이상 또는 줄임 기준 이하(서버 `Tracker::observe`와 같은 조건). 줄이기는 서비스 중인
 * 복제(`clones`)와 도는 VM 둘 이상이 있고, 한 대를 빼도 늘림 기준에 닿지 않을 때만이다.
 */
export function pending(
  cfg: Autoscale,
  m: ScaleSeries,
  clones: number,
): { kind: "above" | "below"; minutes: number } | undefined {
  const out = cfg.scale_out!;
  const cpu = m.autoscale.lb_cpu?.avg ?? [];
  const memory = m.autoscale.lb_memory?.avg ?? [];
  const over = (column: (number | null)[], at: number | undefined) =>
    at === undefined ? 0 : lasting([column], m.step_ms, ([v]) => v! >= at);
  const above = Math.max(over(cpu, out.cpu_percent), over(memory, out.memory_percent));
  if (above > 0) {
    return { kind: "above", minutes: above };
  }
  if (clones === 0) {
    return undefined;
  }
  const used = [
    { column: cpu, limit: out.cpu_percent },
    { column: memory, limit: out.memory_percent },
  ].filter((u): u is { column: (number | null)[]; limit: number } => u.limit != null);
  const low = cfg.scale_in!.percent;
  const below = lasting(
    [m.autoscale.lb_members?.avg ?? [], ...used.map((u) => u.column)],
    m.step_ms,
    ([members, ...values]) =>
      members != null &&
      members > 1 &&
      values.every(
        (v, i) => v !== null && v <= low && (v * members) / (members - 1) < used[i]!.limit,
      ),
  );
  return below > 0 ? { kind: "below", minutes: below } : undefined;
}
