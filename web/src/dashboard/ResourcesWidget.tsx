// 자원 줄(클러스터 대시보드 2차): CPU·메모리·스토리지·네트워크 네 카드. 카드의 짜임은 모두 같다 —
//   제목(누르면 큰 차트) · 지금 값(크게) · 사용 막대(실시간 값만 막대다) · 숫자 사실들(할당·실행 중·전체 — 고정 값은 숫자로) ·
//   축이 있는 추세 차트(제 기간 고르기, 세로축 단위·가로축 시각, 올리면 정확한 시각·값) · "평균 · 최대"와 갱신 간격.
// 할당은 **있는 모든 VM**의 합이다(꺼져 있어도 지우기 전에는 할당된 것 — `/capacity`의 `vcpus_defined`·`defined_mib`, 옛 노드면
// VM 목록으로 센다). "실행 중"은 QEMU가 떠 있는 VM만이다. 1시간 차트는 노드의 5초 지표를 모아 그린다(`clusterLive` — 새 점마다
// 창이 5초씩 밀린다), 더 긴 기간은 클러스터 모으기(`/metrics/cluster`)다. 네트워크 지금 값은 노드 5초 지표의 합이다.
import { cn } from "cn";
import { Maximize2 } from "lucide-react";
import { Suspense, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import type { Node, Vm } from "@/api/types";
import { formatValue, type Unit } from "@/charts/format";
import { TimeChart } from "@/charts/lazyTimeChart";
import { MetricChart, nowValue } from "@/charts/MetricChart";
import {
  type ChartSpec,
  type ClusterHistory,
  NODE_CHARTS,
  pointTimes,
  useClusterHistory,
} from "@/charts/metrics";
import type { ChartLine } from "@/charts/TimeChart";
import { focusBack } from "@/components/focusBack";
import { InfoButton } from "@/components/InfoButton";
import { Card } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Bar, meterLevel, type MeterRow, Tag, valueText } from "@/components/UsageMeter";
import { ChartBasis, type NodePart } from "@/dashboard/ChartBasis";
import { ChartRange, RefreshNote } from "@/dashboard/ChartRange";
import { AllocValue, LimitValue, OverTag } from "@/dashboard/MeterFacts";
import { OvercommitNudge } from "@/dashboard/OvercommitNudge";
import { RESOURCE_CARD_MIN } from "@/dashboard/resourceRow";
import {
  type ClusterLive,
  clusterLive,
  type HomeChart,
  lastValue,
  liveSeries,
  memText,
  rateText,
  refreshSecs,
  smoothLive,
  useChartRange,
  useNodeLive,
  livePart,
  type NodeLive,
} from "@/dashboard/usage";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { useNow } from "@/lib/useNow";
import { shortRatio } from "@/dashboard/texts";
import { useCapacity } from "@/physical/api";
import { LEGACY_CPU_WARN_RATIO } from "@/physical/capacity";
import { BackupsShared } from "@/physical/BackupsShared";
import { clusterDisks, diskTotalText, otherUsed } from "@/physical/disks";
import { vcpus } from "@/vms/vcpus";

/** CPU 할당 옆 ⓘ: 노드 용량도 vCPU로 말한다 — 논리 CPU(스레드) 수 = 1:1 기준 vCPU 용량(사용자 피드백) */
export function VcpuHelp({ className }: { className?: string }) {
  const { t } = useTranslation();
  return (
    <InfoButton
      topic="nodes.vcpu"
      label={t("home.vcpuHelp")}
      line={t("home.vcpuHelpLine")}
      className={className}
    />
  );
}

/**
 * "할당"이 무엇인지(있는 모든 VM — 꺼져 있어도) 말하는 ⓘ. 자원 카드·노드별 현황·VM별 사용량이 함께 쓴다. 오버커밋 한도가
 * 있으면(`limited` — 계획 86) 할당은 켜기로 된 VM ÷ 할당 가능(물리 × 배율)이고 꺼진 것까지는 "만든 VM 전체"다.
 */
export function AllocHelp({
  className,
  limited = false,
}: {
  className?: string;
  limited?: boolean;
}) {
  const { t } = useTranslation();
  return (
    <InfoButton
      topic="home.alloc"
      label={t("home.allocHelp")}
      line={t(limited ? "home.oc.allocHelpLine" : "home.allocHelpLine")}
      className={className}
    />
  );
}

type Values = (number | null)[];

/**
 * 카드의 큰 사용률 글(네 카드가 같은 규칙): 0보다 크면 "0 %"라 하지 않고("<1 %") 가득 차지 않았으면 "100 %"라 하지
 * 않는다(">99 %"). 전체를 모르면 "—".
 */
export function usedPct(value: number, total: number): string {
  if (total <= 0) return "—";
  const p = (value / total) * 100;
  if (p > 0 && p < 1) return "<1 %";
  if (p > 99 && p < 100) return ">99 %";
  return `${Math.round(p)} %`;
}

/**
 * 있는 모든 VM의 할당(꺼진·실패한 VM 포함, 템플릿은 빼고 — 켜지 않는 VM이다) — `/capacity`가 새 칸(`vcpus_defined`·
 * `defined_mib`)을 모르는 옛 노드의 답이거나 섞인 판(409)일 때 웹이 VM 목록으로 서버와 같은 값을 센다. `node`를 주면 그 노드에
 * 속한(`status.node`) VM만.
 */
export function definedOf(
  vms: readonly Vm[],
  node?: string,
): { vms: number; vcpus: number; memoryMib: number } {
  const mine = vms.filter(
    (vm) => !vm.spec.template && (node === undefined || vm.status.node === node),
  );
  return {
    vms: mine.length,
    vcpus: mine.reduce((sum, vm) => sum + vcpus(vm), 0),
    memoryMib: mine.reduce((sum, vm) => sum + vm.spec.memory_mib, 0),
  };
}

/**
 * 합의 할당과 빠진 몫(서버 `capacity::build`와 같은 셈): 합은 **온라인 노드의 VM + 아직 노드가 없는 VM**이다 — 분모가 온라인
 * 노드의 용량이라, 노드 카드의 수를 더하면 합이 된다. 오프라인 노드(위트니스 빼고)의 VM은 `offline`에 따로 센다(카드 아래
 * "오프라인 노드의 VM n개 … 제외" 한 줄).
 */
export function clusterDefined(vms: readonly Vm[], nodes: readonly Node[]) {
  const offline = new Set(
    nodes.filter((n) => !n.spec.witness && !n.status.online).map((n) => n.id),
  );
  const out = (vm: Vm) => vm.status.node != null && offline.has(vm.status.node);
  return {
    total: definedOf(vms.filter((vm) => !out(vm))),
    offline: definedOf(vms.filter(out)),
  };
}

/** 1시간 실시간 선이 살아 있는지: 끝 점이 마지막으로 나아간 지(이 브라우저 시계) 이만큼 안이어야 "5초마다 갱신"이라 말한다 */
export const LIVE_STALE_MS = 20_000;
export function isLiveFresh(advancedAt: number | undefined, now: number, failed: boolean): boolean {
  return !failed && advancedAt !== undefined && now - advancedAt < LIVE_STALE_MS;
}

/** 두 열의 합(둘 다 모르는 점은 모름) */
function added(a: Values = [], b: Values = []): Values {
  return Array.from({ length: Math.max(a.length, b.length) }, (_, i) => {
    const x = a[i] ?? null;
    const y = b[i] ?? null;
    return x === null && y === null ? null : (x ?? 0) + (y ?? 0);
  });
}

/** 아는 값의 평균·최대(없으면 `null`) */
export function avgMax(values: Values): { avg: number | null; max: number | null } {
  const known = values.filter((v): v is number => v !== null);
  if (known.length === 0) return { avg: null, max: null };
  return { avg: known.reduce((a, b) => a + b, 0) / known.length, max: Math.max(...known) };
}

/** 카드가 그리는 선 하나(그 카드의 자원 색) */
interface CardTrend {
  times: number[];
  values: Values;
  /** 가로축 창(1시간 실시간: 끝 점에서 1시간 앞까지 — 새 점마다 5초씩 밀린다) */
  window?: [number, number];
  /** 세로축 꼭대기(메모리의 전체 메모리) */
  top?: number;
}

const HOUR_MS = 60 * 60 * 1000;

/** 카드마다: 차트의 단위·선 색(`--chart-1..4` = CPU 파랑·메모리 청록·디스크 주황·네트워크 자홍)·값 글 */
const CARD: Record<ChartSpec["id"], { unit: Unit; color: number; format: (v: number) => string }> =
  {
    cpu: { unit: "percent", color: 0, format: (v) => formatValue(v, "percent") },
    memory: { unit: "mib", color: 1, format: memText },
    disk: { unit: "bytesRate", color: 2, format: rateText },
    network: { unit: "bytesRate", color: 3, format: rateText },
  };

/** 차트 높이(가로축 눈금 글 포함) */
export const CARD_CHART_HEIGHT = 128;

/** 모으기 응답 → 카드의 선(CPU %, 메모리 사용 MiB, 디스크 읽기 + 쓰기, 네트워크 받기 + 보내기) */
export function historyTrend(id: ChartSpec["id"], data: ClusterHistory): CardTrend {
  const col = (field: string): Values => data.columns[field]?.avg ?? [];
  const spec = SPEC[id];
  const times = pointTimes(data, spec.fields);
  switch (id) {
    case "cpu":
      return { times, values: col("cpu") };
    case "memory":
      return { times, values: col("mem_used"), top: lastValue(col("mem_total")) ?? undefined };
    case "disk":
      return { times, values: added(col("disk_read"), col("disk_write")) };
    case "network":
      return { times, values: added(col("net_rx"), col("net_tx")) };
  }
}

/** 숫자 사실 하나: 작은 이름 위, 값 아래(휴대폰의 좁은 카드는 한 줄 — 이름 왼쪽·값 오른쪽) */
function Fact({
  name,
  children,
  title,
  sub,
}: {
  name: string;
  children: React.ReactNode;
  title?: string;
  /** 값 아래 옅은 한 줄("물리 24 × 4배" — 계획 86). 휴대폰의 작은 카드에는 없다 */
  sub?: string;
}) {
  return (
    <div
      data-fact={name}
      title={title}
      className="flex min-w-0 flex-col gap-0.5 max-md:flex-row max-md:items-baseline max-md:justify-between max-md:gap-2"
    >
      <dt className="truncate text-[11px] leading-4 text-muted-foreground">{name}</dt>
      {/* 휴대폰 한 줄에서는 값이 오른쪽에서 접힌다("77.1 GiB (디스크 2개, 풀 5개 공유)"가 카드 밖으로 나갔다) */}
      <dd className="flex min-w-0 items-baseline gap-1 text-[13px] leading-4 font-medium whitespace-nowrap tabular-nums max-md:flex-wrap max-md:justify-end max-md:text-right max-md:whitespace-normal">
        {children}
      </dd>
      {sub && (
        <dd
          data-sub
          className="text-[11px] leading-4 whitespace-nowrap text-muted-foreground tabular-nums max-md:hidden"
        >
          {sub}
        </dd>
      )}
    </div>
  );
}

function ResourceCard({
  id,
  title,
  help,
  value,
  unit,
  meter,
  facts,
  note,
  caption,
  hour,
  onOpen,
}: {
  id: ChartSpec["id"];
  title: string;
  help?: React.ReactNode;
  /** 지금 값(크게). 모르면 "—" */
  value: string;
  /** 값 옆 작은 글("사용") */
  unit?: string;
  /** 사용 막대(실시간 값 ÷ 전체). 전체가 없는 자원(네트워크)은 없다 */
  meter?: MeterRow;
  /** 숫자 사실들(`Fact`) */
  facts: React.ReactNode;
  /** 사실 아래 조용한 한 줄(주의) */
  note?: React.ReactNode;
  /** 차트가 그리는 것("사용률"·"디스크 I/O") */
  caption: string;
  /** 1시간 차트의 선(노드 5초 지표를 모은 것). 아직 없으면 `undefined` */
  hour: {
    trend: CardTrend | undefined;
    query: { isError: boolean; error: unknown };
    /** 새 점이 오고 있다(아니면 "5초마다 갱신"이라 말하지 않는다) */
    fresh: boolean;
  };
  onOpen(from: HTMLButtonElement): void;
}) {
  const { t } = useTranslation();
  const titleId = useId();
  const [range, setRange] = useChartRange(id as HomeChart);
  // 1시간이 아니면 그 기간의 클러스터 모으기(같은 기간을 고른 카드끼리 한 질의를 나눈다)
  const history = useClusterHistory(range, range !== "hour");
  const { unit: chartUnit, color, format } = CARD[id];
  const past = useMemo(
    // 1시간은 실시간 점을 쓴다(같은 캐시에 다른 위젯이 받아 둔 1시간 모으기가 있어도 읽지 않는다)
    () => (range !== "hour" && history.data ? historyTrend(id, history.data) : undefined),
    [id, range, history.data],
  );
  const trend = range === "hour" ? hour.trend : past;
  const query = range === "hour" ? hour.query : history;
  const stats = trend ? avgMax(trend.values) : undefined;
  const fmt = (v: number | null | undefined) => (v == null ? "—" : format(v));
  const lines = useMemo<ChartLine[]>(
    () => [{ label: caption, color, values: trend?.values ?? [], fill: true }],
    [caption, color, trend?.values],
  );
  const level = meter ? meterLevel(meter) : "ok";
  return (
    <Card
      role="group"
      aria-labelledby={titleId}
      data-resource-card={id}
      // 휴대폰은 두 칸의 작은 카드: 지금 값·막대·숫자만(추세는 큰 차트로 — 홈 길이)
      // 최소 높이는 조각을 받는 동안의 빈 칸과 같은 상수다(`resourceRow.ts` — 도착할 때 아래가 밀리지 않게)
      className={cn(
        "min-w-0 gap-2.5 px-4 py-3.5 max-md:gap-2 max-md:px-3 max-md:py-3",
        RESOURCE_CARD_MIN,
      )}
    >
      <span className="flex items-center gap-1">
        {/* 제목이 큰 차트를 여는 단추다 */}
        <button
          type="button"
          aria-haspopup="dialog"
          title={t("home.res.open", { name: title })}
          onClick={(e) => onOpen(e.currentTarget)}
          className="group/open -mx-1 flex items-center gap-1 rounded px-1 text-[13px] font-medium text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          <span id={titleId}>{title}</span>
          <span className="sr-only">, {t("home.res.openHint")}</span>
          <Maximize2
            aria-hidden
            className="size-3 opacity-50 group-hover/open:opacity-100 group-focus-visible/open:opacity-100"
          />
        </button>
        {help}
      </span>
      <div className="flex min-w-0 flex-col gap-1.5">
        <div className="flex min-w-0 flex-wrap items-baseline gap-x-1.5 gap-y-1">
          <span
            data-primary
            className="text-[28px] leading-none font-[650] tracking-tight whitespace-nowrap tabular-nums max-md:text-[22px]"
          >
            {value}
          </span>
          {unit && <span className="text-xs text-muted-foreground">{unit}</span>}
        </div>
        {/* 막대는 지금 쓰는 양만(실시간). 막대가 없는 카드도 같은 높이를 둔다 — 네 카드의 숫자 줄이 나란하게 */}
        {meter ? (
          <div
            role="meter"
            aria-label={`${title} ${meter.name}`}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={
              meter.total > 0 ? Math.min(100, Math.round((meter.value / meter.total) * 100)) : 0
            }
            aria-valuetext={valueText(t, meter, level)}
            data-level={level}
            data-usage-bar
            className="flex items-center gap-2"
          >
            <div className="min-w-0 flex-1">
              <Bar row={meter} level={level} size="sm" />
            </div>
            <Tag row={{ ...meter, overText: "" }} level={level} />
          </div>
        ) : (
          <div aria-hidden className="h-1.5" />
        )}
      </div>
      {/* 사실마다 제 폭(값이 잘리지 않게), 모자라면 다음 줄로. 휴대폰의 좁은 카드는 한 줄에 하나(접지 않는 세로 줄 — 접는 세로
          줄은 사실이 글 폭만큼 넓어져 카드 밖으로 나갔다) */}
      <dl className="flex flex-wrap gap-x-6 gap-y-1.5 max-md:flex-col max-md:flex-nowrap max-md:gap-y-1">
        {facts}
      </dl>
      {note}
      {/* 차트 구획은 카드 바닥에 붙는다 — 숫자 줄 수가 달라도(스토리지는 넷) 네 카드의 차트가 나란하다 */}
      <div className="mt-auto flex min-w-0 flex-col gap-1 border-t border-border/60 pt-2 max-md:hidden">
        <div className="flex min-w-0 items-center justify-between gap-2">
          <span
            className="truncate text-[11px] text-muted-foreground"
            title={t("home.res.chartOf", { name: caption, unit: t(`home.unitOf.${chartUnit}`) })}
          >
            {t("home.res.chartOf", { name: caption, unit: t(`home.unitOf.${chartUnit}`) })}
          </span>
          <ChartRange name={title} value={range} onChange={setRange} />
        </div>
        {trend ? (
          <div
            role="img"
            data-card-chart={range}
            aria-label={t("home.spark", {
              name: caption,
              range: t(`home.range.${range}`),
              value: fmt(lastValue(trend.values)),
            })}
            style={{ height: CARD_CHART_HEIGHT }}
          >
            <Suspense fallback={<ChartHold />}>
              <TimeChart
                times={trend.times}
                lines={lines}
                unit={chartUnit}
                height={CARD_CHART_HEIGHT}
                compact={range}
                window={trend.window}
                top={trend.top}
              />
            </Suspense>
          </div>
        ) : query.isError ? (
          <p
            className="flex items-center text-xs text-muted-foreground"
            style={{ height: CARD_CHART_HEIGHT }}
          >
            {errorMessage(t, query.error)}
          </p>
        ) : (
          <ChartHold />
        )}
        <p className="flex min-w-0 flex-wrap items-center justify-between gap-x-2 text-[11px] tabular-nums">
          <span className="text-muted-foreground">
            {t("home.res.avgMax", { avg: fmt(stats?.avg), max: fmt(stats?.max) })}
          </span>
          <RefreshNote secs={refreshSecs(range)} stalled={range === "hour" && !hour.fresh} />
        </p>
      </div>
    </Card>
  );
}

/** 차트 높이만 한 자리(읽는 동안·기간을 바꾸는 동안 — 카드 높이가 흔들리지 않게) */
function ChartHold() {
  return (
    <div
      aria-hidden
      className="animate-pulse rounded-[3px] bg-muted/60"
      style={{ height: CARD_CHART_HEIGHT }}
    />
  );
}

const SPEC = Object.fromEntries(NODE_CHARTS.map((s) => [s.id, s])) as Record<
  ChartSpec["id"],
  ChartSpec
>;

/**
 * 큰 차트 대화상자: 그 카드와 **같은 기간·같은 자료**다 — 기간은 한 값(`useChartRange`)이라 어느 쪽에서 바꿔도 함께 바뀌고,
 * 1시간이면 카드가 그리는 실시간 선(`live` — 노드 5초 지표를 모은 15초 묶음)을, 더 긴 기간이면 같은 클러스터 모으기를 그린다.
 */
function BigChart({
  id,
  live,
  liveQuery,
  nodes,
}: {
  id: ChartSpec["id"];
  live: ClusterLive | undefined;
  liveQuery: { data?: NodeLive; isError: boolean; error: unknown };
  /** 지표를 재는 노드 */
  nodes: Node[];
}) {
  const { t } = useTranslation();
  const [range, setRange] = useChartRange(id as HomeChart);
  const history = useClusterHistory(range, range !== "hour");
  const hourly = useMemo(() => (live && live.t.length > 0 ? liveSeries(live) : undefined), [live]);
  const series = range === "hour" ? hourly : history.data;
  const spec = SPEC[id];
  const now = useNow(30_000);
  const parts = useMemo<NodePart[]>(() => {
    if (range !== "hour") {
      return (history.data?.nodes ?? []).map((n) => ({ ...n, values: n.avg }));
    }
    const data = liveQuery.data;
    const cpus = Object.fromEntries(nodes.map((n) => [n.id, n.status.cpus]));
    return !data
      ? []
      : nodes.map((n) => {
          const { start, step_ms: step, columns } = livePart(data, cpus, n.id);
          // 차트의 "지금"과 같이, 오래된 값은 지금 값이 아니다.
          const last = spec.fields.map(
            (f) => [f, nowValue(columns[f]?.avg ?? [], { start, step, now })] as const,
          );
          return { name: n.name, cpus: n.status.cpus, values: Object.fromEntries(last) };
        });
  }, [range, history.data, liveQuery.data, nodes, spec, now]);
  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("home.res.chartTitle", { name: t(`metrics.chart.${id}`) })}</DialogTitle>
        <DialogDescription>
          {t("home.res.chartNote", {
            range: t(`home.range.${range}`),
            what: t(`home.basis.${id}.what`),
          })}
        </DialogDescription>
      </DialogHeader>
      <ChartRange name={t(`metrics.chart.${id}`)} value={range} onChange={setRange} />
      <MetricChart
        spec={spec}
        series={series}
        range={range}
        query={range === "hour" ? liveQuery : history}
        // 큰 차트는 창 높이를 따라 커진다(계획 85 — 큰 화면에서 작은 팝업이던 것). 아래의 산출 방법이 함께 보일 만큼
        height={Math.round(Math.min(560, Math.max(220, window.innerHeight * 0.4)))}
      />
      {series && (
        <ChartBasis
          spec={spec}
          range={range}
          stepMs={series.step_ms}
          parts={parts}
          nodes={range === "hour" ? parts.length : (history.data?.node_count ?? 0)}
        />
      )}
    </>
  );
}

export function ResourcesWidget() {
  const { t } = useTranslation();
  const capacity = useCapacity();
  const nodes = useList("node");
  const vms = useList("vm");
  const live = useNodeLive();
  const [open, setOpen] = useState<ChartSpec["id"] | null>(null);
  // 큰 차트를 닫으면 연 카드 제목으로 포커스를 돌린다
  const [opener, setOpener] = useState<HTMLButtonElement | null>(null);

  const totals = capacity.data?.totals;
  // 온라인 노드(위트니스 빼고)의 용량 — 섞인 판(409)·읽기 전에는 노드 목록으로
  const hosts = (nodes.data ?? []).filter((n) => n.status.online && !n.spec.witness);
  const threads =
    totals?.cpu.threads ?? (nodes.data ? hosts.reduce((s, n) => s + n.status.cpus, 0) : undefined);
  const memTotal =
    totals?.memory.total_mib ??
    (nodes.data ? hosts.reduce((s, n) => s + n.status.memory_mib, 0) : undefined);
  // 할당 = 있는 모든 VM(꺼진 것도, 템플릿 빼고). 서버가 새 칸을 주면 그 값, 아니면(옛 노드·409) VM 목록으로 센다 — 다만 이
  // 사용자가 모든 VM을 볼 수 없으면(폴더로 걸러진 목록) 목록으로 센 값은 모자라므로 보이지 않는다("—").
  const perms = usePermissions();
  const allVms = perms.has("system.read", { type: "object", kind: "vm" });
  const counted = vms.data && nodes.data ? clusterDefined(vms.data, nodes.data) : undefined;
  const listed = allVms ? counted?.total : undefined;
  const cpuAlloc = totals?.cpu.vcpus_defined ?? listed?.vcpus;
  const memAlloc = totals?.memory.defined_mib ?? listed?.memoryMib;
  const partial =
    !allVms && totals?.cpu.vcpus_defined === undefined && !!vms.data
      ? t("home.allocPartial")
      : undefined;
  // 합에서 뺀 오프라인 노드의 VM(분모가 온라인 노드의 용량이다) — 조용한 한 줄
  const excluded = allVms && counted && counted.offline.vms > 0 ? counted.offline : undefined;
  // 오버커밋 한도(계획 86): 할당 = 켜기로 된 VM ÷ 할당 가능, 꺼진 것까지는 "만든 VM 전체". 없으면 옛 화면 그대로
  const lim = totals?.limits;
  const limited = (capacity.data?.nodes ?? []).flatMap((n) =>
    n.online && n.limits ? [n.limits] : [],
  );
  /** 온라인 노드가 모두 같은 비율이면 그 %(덮어쓴 노드가 있으면 없음 — 덧붙임에 배율을 쓰지 않는다) */
  const same = (key: "cpu_pct" | "memory_pct") => {
    const all = new Set(limited.map((l) => l[key]));
    return all.size === 1 ? [...all][0] : undefined;
  };
  const cpuPct = same("cpu_pct");
  const memPct = same("memory_pct");
  const overCpu = limited.filter((l) => l.over_cpu).length;
  const overMem = limited.filter((l) => l.over_memory).length;
  const overLabel = (count: number) =>
    count > 0 && limited.length > 1 ? t("home.oc.overNodes", { count }) : undefined;
  const memUsed = totals?.memory.used_mib;
  // 디스크마다 한 번 센 스토리지(옛 서버면 풀마다의 합)
  const storage = capacity.data ? clusterDisks(capacity.data) : undefined;
  const other = storage && otherUsed(storage);
  const mib = (v: number) => formatValue(v, "mib");

  // 네트워크 지금 값: 지난 답에 있던 노드의 가장 새 5초 점의 합
  const last = (live.data?.answered ?? []).flatMap((id) => live.data!.series[id]?.at(-1) ?? []);
  const sumOf = (pick: (s: (typeof last)[number]) => number | null | undefined) =>
    last.some((s) => pick(s) != null) ? last.reduce((a, s) => a + (pick(s) ?? 0), 0) : null;
  const rx = sumOf((s) => s.net_rx_bps);
  const tx = sumOf((s) => s.net_tx_bps);

  // 1시간 차트: 노드 5초 지표를 클러스터 한 줄로(새 답마다 한 번 모은다)
  const cpus = useMemo(
    () => Object.fromEntries((nodes.data ?? []).map((n) => [n.id, n.status.cpus])),
    [nodes.data],
  );
  const hourly = useMemo(
    // 15초 평균(끝 점은 차는 중 — 5초 점마다 바뀐다)
    () => live.data && smoothLive(clusterLive(live.data.series, live.data.answered, cpus)),
    [live.data, cpus],
  );
  // 선이 실제로 나아가고 있는지: 끝 점의 시각이 바뀐 때를 적어 두고, 한동안 그대로면 "갱신 멈춤"
  const now = useNow(5_000);
  const end = hourly?.t.at(-1);
  const [advanced, setAdvanced] = useState<{ end?: number; at?: number }>({});
  if (end !== advanced.end) {
    setAdvanced({ end, at: end === undefined ? undefined : now });
  }
  const fresh = isLiveFresh(advanced.at, now, live.isError);
  const hour = (id: ChartSpec["id"]) => {
    if (!hourly || hourly.t.length === 0) return { trend: undefined, query: live, fresh };
    const window: [number, number] = [hourly.t.at(-1)! - HOUR_MS, hourly.t.at(-1)!];
    const values = {
      cpu: hourly.cpu,
      memory: hourly.memUsed,
      disk: hourly.io,
      network: hourly.net,
    };
    return {
      trend: {
        times: hourly.t,
        values: values[id],
        window,
        top: id === "memory" ? (lastValue(hourly.memTotal) ?? undefined) : undefined,
      },
      query: live,
      fresh,
    };
  };
  const card = (id: ChartSpec["id"]) => ({
    id,
    hour: hour(id),
    onOpen: (from: HTMLButtonElement) => {
      setOpener(from);
      setOpen(id);
    },
  });
  // 실시간 값(네트워크 지금 값·1시간 차트)에 들지 못한 온라인 노드: 답하지 않은 노드와, 답은 하지만 새 점이 뒤처진 노드
  const nameOf = (id: string) => nodes.data?.find((n) => n.id === id)?.name ?? id.slice(-8);
  const left =
    live.data && nodes.data
      ? [
          ...hosts
            .filter((n) => !live.data.answered.includes(n.id))
            .map((n) => t("home.res.noLive", { node: n.name })),
          ...(hourly?.lagging ?? []).map((id) => t("home.res.lagging", { node: nameOf(id) })),
        ]
      : [];
  const used = t("home.used");
  return (
    <section aria-label={t("home.widget.resources")} className="flex flex-col gap-2">
      <div className="grid grid-cols-2 gap-2 md:gap-3 xl:grid-cols-4">
        <ResourceCard
          {...card("cpu")}
          title={t("home.cpu")}
          help={<AllocHelp className="-my-1" limited={!!lim} />}
          value={totals?.cpu.use_pct !== undefined ? usedPct(totals.cpu.use_pct, 100) : "—"}
          unit={used}
          meter={
            totals?.cpu.use_pct !== undefined
              ? { name: used, value: totals.cpu.use_pct, total: 100 }
              : undefined
          }
          caption={t("home.res.cpuChart")}
          facts={
            lim ? (
              <>
                <Fact
                  name={t("meter.allocated")}
                  sub={
                    cpuPct !== undefined
                      ? t("home.oc.physCpu", {
                          threads: lim.shared_threads,
                          ratio: shortRatio(cpuPct),
                        })
                      : t("home.oc.physThreads", { threads: lim.shared_threads })
                  }
                >
                  <LimitValue
                    text={t("home.cpuAllocShort", {
                      vcpus: lim.vcpus_committed,
                      threads: lim.vcpus_allocatable,
                    })}
                    value={lim.vcpus_committed}
                    total={lim.vcpus_allocatable}
                    over={false}
                  />
                  {overCpu > 0 && <OverTag compact label={overLabel(overCpu)} />}
                </Fact>
                {lim.vcpus_defined !== undefined && (
                  <Fact name={t("home.oc.defined")}>
                    <DefinedValue
                      text={t("home.oc.vcpus", { count: lim.vcpus_defined })}
                      over={lim.vcpus_defined > lim.vcpus_allocatable}
                    />
                  </Fact>
                )}
              </>
            ) : (
              <>
                <Fact name={t("meter.allocated")}>
                  {cpuAlloc !== undefined && threads !== undefined ? (
                    // 있는 모든 VM ÷ 용량 — 넘쳐도 위험이 아니다(중립 "×2.6")
                    <AllocValue
                      text={t("home.cpuAllocShort", { vcpus: cpuAlloc, threads })}
                      value={cpuAlloc}
                      total={threads}
                    />
                  ) : (
                    <span title={partial}>—</span>
                  )}
                </Fact>
                <Fact name={t("home.running")}>
                  {totals ? (
                    // 오버커밋 주의·위험은 켜져 있는 VM의 값에만: 공유 vCPU ÷ 공유 스레드(×4까지 정상)
                    <AllocValue
                      text={t("home.vcpuCount", { count: totals.cpu.vcpus_allocated })}
                      value={totals.cpu.vcpus_shared}
                      total={Math.max(
                        0,
                        totals.cpu.threads - totals.cpu.reserved - totals.cpu.dedicated_total,
                      )}
                      limit={LEGACY_CPU_WARN_RATIO}
                      risk
                    />
                  ) : (
                    "—"
                  )}
                </Fact>
              </>
            )
          }
        />
        <ResourceCard
          {...card("memory")}
          title={t("home.memory")}
          value={memUsed !== undefined && totals ? usedPct(memUsed, totals.memory.total_mib) : "—"}
          unit={
            memUsed !== undefined && totals
              ? `${used} · ${mib(memUsed)} / ${mib(totals.memory.total_mib)}`
              : used
          }
          meter={
            memUsed !== undefined && totals
              ? { name: used, value: memUsed, total: totals.memory.total_mib }
              : undefined
          }
          caption={t("home.res.memChart")}
          facts={
            lim ? (
              <>
                <Fact
                  name={t("meter.allocated")}
                  sub={
                    memPct !== undefined
                      ? t(
                          (lim.host_reserve_mib ?? 0) > 0
                            ? "home.oc.physMemoryReserve"
                            : "home.oc.physMemory",
                          {
                            memory: mib(lim.normal_memory_mib),
                            reserve: mib(lim.host_reserve_mib ?? 0),
                            ratio: shortRatio(memPct),
                          },
                        )
                      : t("home.oc.physMemoryOnly", { memory: mib(lim.normal_memory_mib) })
                  }
                >
                  <LimitValue
                    text={`${mib(lim.memory_committed_mib)} / ${mib(lim.memory_allocatable_mib)}`}
                    value={lim.memory_committed_mib}
                    total={lim.memory_allocatable_mib}
                    over={false}
                  />
                  {overMem > 0 && <OverTag compact label={overLabel(overMem)} />}
                </Fact>
                {lim.memory_defined_mib !== undefined && (
                  <Fact name={t("home.oc.defined")}>
                    <DefinedValue
                      text={mib(lim.memory_defined_mib)}
                      over={lim.memory_defined_mib > lim.memory_allocatable_mib}
                    />
                  </Fact>
                )}
              </>
            ) : (
              <>
                <Fact name={t("meter.allocated")}>
                  {memAlloc !== undefined && memTotal !== undefined ? (
                    <AllocValue
                      text={`${mib(memAlloc)} / ${mib(memTotal)}`}
                      value={memAlloc}
                      total={memTotal}
                    />
                  ) : (
                    <span title={partial}>—</span>
                  )}
                </Fact>
                <Fact name={t("home.running")}>
                  {totals ? (
                    <AllocValue
                      text={mib(totals.memory.allocated_mib)}
                      value={totals.memory.allocated_mib}
                      total={totals.memory.total_mib}
                      risk
                    />
                  ) : (
                    "—"
                  )}
                </Fact>
              </>
            )
          }
        />
        <ResourceCard
          {...card("disk")}
          title={t("home.storage")}
          help={
            <InfoButton
              topic="home.storage"
              label={t("home.storageHelp")}
              line={t("home.storageHelpLine")}
              className="-my-1"
            />
          }
          value={storage ? usedPct(storage.used, storage.total) : "—"}
          unit={used}
          meter={storage ? { name: used, value: storage.used, total: storage.total } : undefined}
          caption={t("home.diskIo")}
          facts={
            <>
              <Fact name={t("home.capacityTotal")}>
                {storage ? diskTotalText(t, storage) : "—"}
              </Fact>
              <Fact name={t("meter.allocated")} title={t("home.storageAllocHint")}>
                {storage ? (
                  <AllocValue
                    text={formatBytes(storage.provisioned)}
                    value={storage.provisioned}
                    total={storage.total}
                  />
                ) : (
                  "—"
                )}
              </Fact>
              {storage?.vmUsed !== undefined && other !== undefined ? (
                // 사용을 나눈다: VM 디스크(볼륨)의 실제 사용과 그 밖(운영체제·이미지·백업)
                <>
                  <Fact
                    name={t("disk.vmUsed")}
                    title={
                      storage.provisioned > 0
                        ? t("disk.vmUsedHint", {
                            pct: fillText(t, storage.vmUsed, storage.provisioned),
                          })
                        : undefined
                    }
                  >
                    {formatBytes(storage.vmUsed)}
                  </Fact>
                  <Fact name={t("disk.otherUsed")} title={t("disk.otherUsedHint")}>
                    {formatBytes(other)}
                  </Fact>
                </>
              ) : (
                <>
                  <Fact name={t("meter.used")}>{storage ? formatBytes(storage.used) : "—"}</Fact>
                  <Fact
                    name={t("home.usedOfAlloc")}
                    // 만든 디스크가 없으면 비율도 설명도 없다
                    title={
                      storage && storage.provisioned > 0 ? t("home.usedOfAllocHint") : undefined
                    }
                  >
                    {storage ? fillText(t, storage.used, storage.provisioned) : "—"}
                  </Fact>
                </>
              )}
            </>
          }
          note={storage?.backupsShared ? <BackupsShared /> : undefined}
        />
        <ResourceCard
          {...card("network")}
          title={t("home.network")}
          value={rx === null && tx === null ? "—" : rateText((rx ?? 0) + (tx ?? 0))}
          unit={t("home.netBoth")}
          caption={t("home.res.netChart")}
          facts={
            <>
              <Fact name={t("home.netRx")}>
                <NetPart value={rx} />
              </Fact>
              <Fact name={t("home.netTx")}>
                <NetPart value={tx} />
              </Fact>
            </>
          }
        />
      </div>
      <OvercommitNudge suggested={capacity.data?.overcommit_suggested} />
      {left.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("metrics.leftOut", { nodes: left.join(", ") })}
        </p>
      )}
      {excluded && (
        <p data-alloc-excluded className="text-xs text-muted-foreground tabular-nums">
          {t("home.allocExcluded", {
            count: excluded.vms,
            vcpus: excluded.vcpus,
            memory: mib(excluded.memoryMib),
          })}
        </p>
      )}
      <Dialog open={open !== null} onOpenChange={(o) => !o && setOpen(null)}>
        <DialogContent size="xl" onCloseAutoFocus={(e) => focusBack(e, { current: opener })}>
          {open && <BigChart id={open} live={hourly} liveQuery={live} nodes={hosts} />}
        </DialogContent>
      </Dialog>
    </section>
  );
}

/** "만든 VM 전체"의 값(중립): 할당 가능을 넘으면 "모두 켜면 넘음" — 켤 때 막힐 수 있다(계획 86 설계 §3.2) */
export function DefinedValue({ text, over }: { text: string; over: boolean }) {
  const { t } = useTranslation();
  return (
    <>
      <span>{text}</span>
      {/* 휴대폰의 작은 카드에는 자리가 없어 올리면·읽어 주면 */}
      {over && (
        <span
          data-hint
          title={t("home.oc.allOnHint")}
          className="text-xs font-normal text-muted-foreground max-md:sr-only"
        >
          · {t("home.oc.allOn")}
        </span>
      )}
    </>
  );
}

const NetPart = ({ value }: { value: number | null }) => (
  <span>{value === null ? "—" : rateText(value)}</span>
);

/**
 * "할당 대비 사용"(만든 디스크 크기 가운데 실제로 쓴 몫 — 씬 프로비저닝이 얼마나 찼는지). 사용은 풀이 실제로 쓴 양이라 디스크 말고
 * 다른 자료(ISO·스냅샷·같은 파일시스템의 다른 파일)도 든다 — 할당보다 많이 썼으면 백분율(1500 % 같은)이 아니라 그렇다고 말한다.
 */
export function fillText(
  t: (key: string, values?: Record<string, unknown>) => string,
  used: number,
  provisioned: number,
): string {
  if (provisioned <= 0) return "—";
  if (used > provisioned) return t("home.usedOverAlloc");
  return usedPct(used, provisioned);
}
