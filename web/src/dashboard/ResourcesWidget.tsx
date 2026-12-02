// 자원 줄(클러스터 대시보드): CPU·메모리·스토리지·네트워크 네 카드 — 카드마다 지금 값(크게), 할당·사용 한 줄과 막대, 홈 머리에서
// 고른 기간의 작은 추세(올리면 그 시각·값)와 "평균 · 최대" 한 줄. 요약 숫자의 CPU·메모리 칸과 큰 "클러스터 부하" 차트 넷을 한
// 줄로 줄였다 — 카드 제목을 누르면 그 지표의 큰 차트(평균·최대·최소 표, "표로 보기")가 대화상자로 열린다. 지금 값·할당은
// `/capacity`의 합(섞인 판 409면 노드·VM 목록으로 셈한 할당만), 추세는 클러스터 모으기(`/metrics/cluster`), 네트워크 지금 값은
// 노드 5초 지표의 합이다.
import { Maximize2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { formatValue } from "@/charts/format";
import { MetricChart } from "@/charts/MetricChart";
import {
  type ChartSpec,
  fieldStats,
  NODE_CHARTS,
  pointTimes,
  type Range,
  useClusterHistory,
} from "@/charts/metrics";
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
import { UsageMeter } from "@/components/UsageMeter";
import { clusterCapacity } from "@/dashboard/CapacityWidget";
import { NetText } from "@/dashboard/NetText";
import { type Resource, Sparkline } from "@/dashboard/Sparkline";
import { lastValue, memText, rateText, useNodeLive } from "@/dashboard/usage";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { useCapacity } from "@/physical/api";
import { CPU_OVERCOMMIT_LIMIT } from "@/physical/capacity";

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

/** 두 열의 합(둘 다 모르는 점은 모름) */
function added(a: Values = [], b: Values = []): Values {
  return Array.from({ length: Math.max(a.length, b.length) }, (_, i) => {
    const x = a[i] ?? null;
    const y = b[i] ?? null;
    return x === null && y === null ? null : (x ?? 0) + (y ?? 0);
  });
}

/** 아는 값의 평균·최대(없으면 `null`) */
function avgMax(values: Values): { avg: number | null; max: number | null } {
  const known = values.filter((v): v is number => v !== null);
  if (known.length === 0) return { avg: null, max: null };
  return { avg: known.reduce((a, b) => a + b, 0) / known.length, max: Math.max(...known) };
}

/** 카드의 추세: 값·그 눈금 끝·값 글·평균·최대 */
interface Trend {
  resource: Resource;
  values: Values;
  max?: number;
  format: (v: number) => string;
  avg: number | null;
  peak: number | null;
  /** "평균 · 최대" 줄 앞의 이름(큰 값과 다른 것을 그릴 때 — 스토리지 카드의 디스크 I/O) */
  name?: string;
}

function ResourceCard({
  spec,
  title,
  help,
  value,
  unit,
  children,
  trend,
  times,
  range,
  query,
  onOpen,
}: {
  spec: ChartSpec;
  title: string;
  help?: React.ReactNode;
  /** 지금 값(크게). 모르면 "—" */
  value: string;
  /** 값 옆 작은 글("사용 · 1.7 GiB / 14.8 GiB") */
  unit?: string;
  /** 할당 막대·받기/보내기 줄 */
  children?: React.ReactNode;
  trend: Trend | undefined;
  times: number[];
  range: Range;
  query: { isError: boolean; error: unknown };
  onOpen(from: HTMLButtonElement): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const fmt = (v: number | null) => (v === null ? "—" : trend!.format(v));
  return (
    <Card
      role="group"
      aria-labelledby={id}
      data-resource-card={spec.id}
      // 휴대폰은 두 칸의 작은 카드: 지금 값과 할당만(추세는 큰 차트로 — 홈 길이)
      className="min-w-0 gap-2 px-4 py-3.5 max-md:gap-1.5 max-md:px-3 max-md:py-3"
    >
      <span className="flex items-center gap-1">
        {/* 제목이 큰 차트를 여는 단추다 */}
        <button
          type="button"
          aria-haspopup="dialog"
          title={t("home.res.open", { name: title })}
          onClick={(e) => onOpen(e.currentTarget)}
          className="group/open -mx-1 flex items-center gap-1 rounded px-1 text-xs text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          <span id={id}>{title}</span>
          <span className="sr-only">, {t("home.res.openHint")}</span>
          <Maximize2
            aria-hidden
            className="size-3 opacity-50 group-hover/open:opacity-100 group-focus-visible/open:opacity-100"
          />
        </button>
        {help}
      </span>
      <div className="flex min-w-0 items-baseline gap-1.5 max-md:flex-col max-md:gap-1">
        <span className="text-[26px] leading-none font-[650] whitespace-nowrap tabular-nums max-md:text-[22px]">
          {value}
        </span>
        {unit && (
          <span
            className="truncate text-xs text-muted-foreground tabular-nums max-md:max-w-full"
            title={unit}
          >
            {unit}
          </span>
        )}
      </div>
      <div className="flex min-w-0 flex-col justify-end text-xs text-muted-foreground md:min-h-9">
        {children}
      </div>
      {trend ? (
        <>
          <Sparkline
            values={trend.values}
            times={times}
            resource={trend.resource}
            max={trend.max}
            format={trend.format}
            className="h-16 max-md:hidden"
            label={t("home.spark", {
              name: trend.name ?? title,
              range: t(`home.range.${range}`),
              value: fmt(lastValue(trend.values)),
            })}
          />
          <p className="truncate text-xs text-muted-foreground tabular-nums max-md:hidden">
            {trend.name && `${trend.name} · `}
            {t("home.res.avgMax", { avg: fmt(trend.avg), max: fmt(trend.peak) })}
          </p>
        </>
      ) : query.isError ? (
        <p className="flex h-[5.5rem] items-center text-xs text-muted-foreground max-md:hidden">
          {errorMessage(t, query.error)}
        </p>
      ) : (
        // 차트 + "평균 · 최대" 줄만큼(기간을 바꿀 때 카드 높이가 흔들리지 않게)
        <div
          aria-hidden
          className="h-[5.5rem] animate-pulse rounded-[3px] bg-muted/60 max-md:hidden"
        />
      )}
    </Card>
  );
}

const SPEC = Object.fromEntries(NODE_CHARTS.map((s) => [s.id, s])) as Record<
  ChartSpec["id"],
  ChartSpec
>;

export function ResourcesWidget({ range }: { range: Range }) {
  const { t } = useTranslation();
  const capacity = useCapacity();
  const nodes = useList("node");
  const vms = useList("vm");
  const history = useClusterHistory(range);
  const live = useNodeLive();
  const [open, setOpen] = useState<ChartSpec["id"] | null>(null);
  // 큰 차트를 닫으면 연 카드 제목으로 포커스를 돌린다
  const [opener, setOpener] = useState<HTMLButtonElement | null>(null);

  const totals = capacity.data?.totals;
  // 섞인 판(409)·읽기 전: 노드·VM 목록으로 셈한 할당
  const legacy = nodes.data && vms.data ? clusterCapacity(nodes.data, vms.data) : undefined;
  const cpuAlloc = totals
    ? { value: totals.cpu.vcpus_allocated, total: totals.cpu.threads }
    : legacy && { value: legacy.vcpus, total: legacy.cpus };
  const memAlloc = totals
    ? { value: totals.memory.allocated_mib, total: totals.memory.total_mib }
    : legacy && { value: legacy.usedMib, total: legacy.memoryMib };
  const memUsed = totals?.memory.used_mib;
  const storage = totals?.storage;
  const of = (format: (n: number) => string, value: number, total: number) =>
    `${format(value)} / ${format(total)}`;
  const mib = (v: number) => formatValue(v, "mib");

  // 네트워크 지금 값: 지난 답에 있던 노드의 가장 새 5초 점의 합
  const last = (live.data?.answered ?? []).flatMap((id) => live.data!.series[id]?.at(-1) ?? []);
  const sumOf = (pick: (s: (typeof last)[number]) => number | null | undefined) =>
    last.some((s) => pick(s) != null) ? last.reduce((a, s) => a + (pick(s) ?? 0), 0) : null;
  const rx = sumOf((s) => s.net_rx_bps);
  const tx = sumOf((s) => s.net_tx_bps);

  const data = history.data;
  const col = (field: string): Values => data?.columns[field]?.avg ?? [];
  const stat = (field: string) => (data ? fieldStats(data, field) : { avg: null, max: null });
  const io = added(col("disk_read"), col("disk_write"));
  const net = added(col("net_rx"), col("net_tx"));
  const trends: Record<ChartSpec["id"], Trend> | undefined = data && {
    cpu: {
      resource: "cpu",
      values: col("cpu"),
      max: 100,
      format: (v) => formatValue(v, "percent"),
      avg: stat("cpu").avg ?? null,
      peak: stat("cpu").max ?? null,
    },
    memory: {
      resource: "mem",
      values: col("mem_used"),
      max: lastValue(col("mem_total")) ?? undefined,
      format: memText,
      avg: stat("mem_used").avg ?? null,
      peak: stat("mem_used").max ?? null,
    },
    disk: {
      resource: "io",
      values: io,
      format: rateText,
      avg: avgMax(io).avg,
      peak: avgMax(io).max,
      name: t("home.diskIo"),
    },
    network: {
      resource: "net",
      values: net,
      format: rateText,
      avg: avgMax(net).avg,
      peak: avgMax(net).max,
    },
  };
  const card = (id: ChartSpec["id"]) => ({
    spec: SPEC[id],
    trend: trends?.[id],
    times: data ? pointTimes(data, SPEC[id].fields) : [],
    range,
    query: history,
    onOpen: (from: HTMLButtonElement) => {
      setOpener(from);
      setOpen(id);
    },
  });
  const left = [
    ...(data?.unreachable ?? []).map((n) => t("metrics.nodeUnreachable", { node: n })),
    ...(data?.unsupported ?? []).map((n) => t("metrics.nodeUnsupported", { node: n })),
    ...(data?.skewed ?? []).map((n) => t("metrics.nodeSkewed", { node: n })),
    // 네트워크 지금 값(5초 지표의 합)에 들지 못한 온라인 노드
    ...(live.data && nodes.data
      ? nodes.data
          .filter((n) => n.status.online && !n.spec.witness && !live.data.answered.includes(n.id))
          .map((n) => t("home.res.noLive", { node: n.name }))
      : []),
  ];
  return (
    <section aria-label={t("home.widget.resources")} className="flex flex-col gap-2">
      <div className="grid grid-cols-2 gap-2 md:gap-3 xl:grid-cols-4">
        <ResourceCard
          {...card("cpu")}
          title={t("home.cpu")}
          help={<VcpuHelp className="-my-1" />}
          value={totals?.cpu.use_pct !== undefined ? usedPct(totals.cpu.use_pct, 100) : "—"}
          unit={t("home.used")}
        >
          {cpuAlloc && (
            <UsageMeter
              size="stack"
              hideLabel
              label={t("home.cpu")}
              rows={[
                {
                  name: t("meter.allocated"),
                  value: cpuAlloc.value,
                  total: cpuAlloc.total,
                  // 짧게("1026 / 624 vCPU" + "×1.6") — 큰 수에서 잘리지 않게(리뷰 1 중요 7)
                  text: t("home.cpuAllocShort", {
                    vcpus: cpuAlloc.value,
                    threads: cpuAlloc.total,
                  }),
                  limit: CPU_OVERCOMMIT_LIMIT,
                },
              ]}
            />
          )}
        </ResourceCard>
        <ResourceCard
          {...card("memory")}
          title={t("home.memory")}
          value={memUsed !== undefined && totals ? usedPct(memUsed, totals.memory.total_mib) : "—"}
          unit={
            memUsed !== undefined && totals
              ? `${t("home.used")} · ${of(mib, memUsed, totals.memory.total_mib)}`
              : t("home.used")
          }
        >
          {memAlloc && (
            <UsageMeter
              size="stack"
              hideLabel
              label={t("home.memory")}
              rows={[
                {
                  name: t("meter.allocated"),
                  value: memAlloc.value,
                  total: memAlloc.total,
                  text: of(mib, memAlloc.value, memAlloc.total),
                },
              ]}
            />
          )}
        </ResourceCard>
        <ResourceCard
          {...card("disk")}
          title={t("home.storage")}
          value={storage ? usedPct(storage.used_bytes, storage.total_bytes) : "—"}
          unit={
            storage
              ? `${t("home.used")} · ${of(formatBytes, storage.used_bytes, storage.total_bytes)}`
              : t("home.used")
          }
        >
          {storage && (
            <UsageMeter
              size="stack"
              hideLabel
              label={t("home.storage")}
              rows={[
                {
                  // 디스크 할당(씬 — 볼륨 크기의 합)
                  name: t("meter.provisioned"),
                  value: storage.provisioned_bytes,
                  total: storage.total_bytes,
                  text: of(formatBytes, storage.provisioned_bytes, storage.total_bytes),
                },
              ]}
            />
          )}
        </ResourceCard>
        <ResourceCard
          {...card("network")}
          title={t("home.network")}
          value={rx === null && tx === null ? "—" : rateText((rx ?? 0) + (tx ?? 0))}
        >
          <NetText rx={rx} tx={tx} className="tabular-nums" />
        </ResourceCard>
      </div>
      {left.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("metrics.leftOut", { nodes: left.join(", ") })}
        </p>
      )}
      <Dialog open={open !== null} onOpenChange={(o) => !o && setOpen(null)}>
        <DialogContent
          size="xl"

          onCloseAutoFocus={(e) => focusBack(e, { current: opener })}
        >
          <DialogHeader>
            <DialogTitle>
              {open && t("home.res.chartTitle", { name: t(`metrics.chart.${open}`) })}
            </DialogTitle>
            {/* CPU는 코어 수로 가중한 %, 나머지는 노드 합이다(AVG만) */}
            <DialogDescription>
              {t("home.res.chartNote", { range: t(`home.range.${range}`) })}
            </DialogDescription>
          </DialogHeader>
          {open && (
            <MetricChart
              spec={SPEC[open]}
              series={data}
              range={range}
              query={history}
              // 큰 차트는 창 높이를 따라 커진다(계획 85 — 큰 화면에서 작은 팝업이던 것)
              height={Math.round(Math.min(640, Math.max(220, window.innerHeight * 0.5)))}
            />
          )}
        </DialogContent>
      </Dialog>
    </section>
  );
}
