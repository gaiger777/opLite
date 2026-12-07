// 사용량 표들(VM별·폴더별)의 숫자 열: 값 하나를 고르는 법과 꼴. 표의 칸·합계 줄·휴대폰 카드가 같은 정의를 쓴다.
import { AlertTriangle, Info } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { Column, Priority } from "@/components/data-table/DataTable";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { formatBytes } from "@/lib/format";
import type { UsageAmounts } from "@/usage/api";
import {
  coverageLow,
  formatAmount,
  formatCompact,
  formatCoverage,
  formatExact,
} from "@/usage/format";

/** 청구 기준(설계 §3.3): 실행 = 돌던 동안, 할당 = 있던 동안. vCPU·메모리 열만 바꾼다. */
export type Basis = "running" | "allocated";

type Kind = "amount" | "count" | "bytes" | "energy";

interface Metric {
  id: string;
  /** 머리 글 키(`usage.col.*`) */
  label: string;
  kind: Kind;
  priority: Priority;
  value(a: UsageAmounts, basis: Basis): number;
}

const METRICS: Metric[] = [
  { id: "running", label: "running", kind: "amount", priority: 1, value: (a) => a.running_hours },
  {
    id: "vcpu",
    label: "vcpuHours",
    kind: "amount",
    priority: 1,
    value: (a, b) => (b === "running" ? a.vcpu_hours_running : a.vcpu_hours_allocated),
  },
  {
    id: "memory",
    label: "memoryHours",
    kind: "amount",
    priority: 3,
    value: (a, b) => (b === "running" ? a.memory_gib_hours_running : a.memory_gib_hours_allocated),
  },
  { id: "disk", label: "diskHours", kind: "amount", priority: 3, value: (a) => a.disk_gib_hours },
  {
    id: "rxPackets",
    label: "rxPackets",
    kind: "count",
    priority: 2,
    value: (a) => a.net_rx_packets,
  },
  {
    id: "txPackets",
    label: "txPackets",
    kind: "count",
    priority: 2,
    value: (a) => a.net_tx_packets,
  },
  { id: "rxBytes", label: "rxBytes", kind: "bytes", priority: 3.5, value: (a) => a.net_rx_bytes },
  { id: "txBytes", label: "txBytes", kind: "bytes", priority: 3.5, value: (a) => a.net_tx_bytes },
  {
    id: "cpuSeconds",
    label: "cpuSeconds",
    kind: "amount",
    priority: 5,
    value: (a) => a.cpu_seconds,
  },
  {
    id: "diskRead",
    label: "diskRead",
    kind: "bytes",
    priority: 5,
    value: (a) => a.disk_read_bytes,
  },
  {
    id: "diskWrite",
    label: "diskWrite",
    kind: "bytes",
    priority: 5,
    value: (a) => a.disk_write_bytes,
  },
];

/**
 * 전력 몫 열(계획 93-7 — VM kWh·탄소 kg, 추정): 장부에 전력 칸이 있을 때만(기능 `usage-energy` — 없으면 응답에 칸이 없다).
 */
const ENERGY_METRICS: Metric[] = [
  {
    id: "energy",
    label: "energyKwh",
    kind: "energy",
    priority: 3,
    value: (a) => a.energy_kwh ?? 0,
  },
  { id: "co2", label: "co2Kg", kind: "energy", priority: 3.5, value: (a) => a.co2_kg ?? 0 },
];

/** 응답에 전력 칸이 있는지(0이면 칸이 빠지므로 하나라도 있으면) */
export function hasEnergy(rows: readonly UsageAmounts[], totals?: UsageAmounts): boolean {
  return totals?.energy_kwh !== undefined || rows.some((r) => r.energy_kwh !== undefined);
}

/**
 * 숫자 한 칸: 큰 수는 묶음(`12.4 M`·`3.2 GiB`), 풍선(`title`)에 정확한 값. 값이 바뀌어도 폭이 같게 고정폭 숫자(표가 준다).
 */
export function Num({ value, kind }: { value: number; kind: Kind }) {
  const { i18n } = useTranslation();
  const lang = i18n.language;
  const text =
    kind === "bytes"
      ? formatBytes(value)
      : kind === "count"
        ? formatCompact(value, lang)
        : kind === "energy"
          ? value.toLocaleString(lang, { maximumFractionDigits: 3 })
          : formatAmount(value, lang);
  const exact = kind === "bytes" ? `${formatExact(value, lang)} B` : formatExact(value, lang);
  return (
    <span className="whitespace-nowrap" title={text === exact ? undefined : exact}>
      {text}
    </span>
  );
}

/** 덮음 칸: 비율과, 99 % 아래면 주의(또는 품질 표시가 있으면 정보) 풍선 — 품질 목록(설계 §5.6) */
export function Coverage({ row, name }: { row: UsageAmounts; name: string }) {
  const { t } = useTranslation();
  const low = coverageLow(row);
  const value = formatCoverage(row.coverage);
  if (!low && row.quality.length === 0) {
    return <span className="whitespace-nowrap">{row.running_ms > 0 ? value : "—"}</span>;
  }
  const Icon = low ? AlertTriangle : Info;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          data-coverage-low={low ? "" : undefined}
          aria-label={t("usage.coverageOf", { name, value })}
          className="inline-flex items-center gap-1 rounded-sm whitespace-nowrap outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          {row.running_ms > 0 ? value : "—"}
          <Icon
            aria-hidden
            className={low ? "size-3.5 text-warning" : "size-3.5 text-muted-foreground"}
          />
        </button>
      </TooltipTrigger>
      <TooltipContent className="max-w-72">
        {low && <p className="font-medium">{t("usage.coverageLow", { value })}</p>}
        <ul className="list-disc pl-4">
          {row.quality.map((q) => (
            <li key={q}>{t(`usage.quality.${q}`, { defaultValue: q })}</li>
          ))}
        </ul>
      </TooltipContent>
    </Tooltip>
  );
}

/** 숫자 열들(`row`에서 기간 합을 꺼낸다). 열 id는 기준과 상관없이 같다(열 숨김 설정이 남게). */
export function metricColumns<T>(
  t: (key: string) => string,
  basis: Basis,
  amounts: (row: T) => UsageAmounts,
  energy = false,
): Column<T>[] {
  return [...METRICS, ...(energy ? ENERGY_METRICS : [])].map((m) => ({
    id: m.id,
    header:
      m.id === "vcpu" || m.id === "memory"
        ? `${t(`usage.col.${m.label}`)} (${t(`usage.basis.${basis}`)})`
        : t(`usage.col.${m.label}`),
    numeric: true,
    priority: m.priority,
    value: (row: T) => m.value(amounts(row), basis),
    cell: (row: T) => <Num value={m.value(amounts(row), basis)} kind={m.kind} />,
  }));
}

/** 합계 줄의 칸(숫자 열 id → 칸) */
export function metricTotals(totals: UsageAmounts, basis: Basis, energy = false) {
  return Object.fromEntries(
    [...METRICS, ...(energy ? ENERGY_METRICS : [])].map((m) => [
      m.id,
      <Num key={m.id} value={m.value(totals, basis)} kind={m.kind} />,
    ]),
  );
}

/** 휴대폰 카드 몸통: 실행 시간·vCPU·시간·받은/보낸 패킷(설계 §10.2) */
export function PhoneAmounts({ amounts, basis }: { amounts: UsageAmounts; basis: Basis }) {
  const { t } = useTranslation();
  const shown = METRICS.filter((m) => ["running", "vcpu", "rxPackets", "txPackets"].includes(m.id));
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-sm tabular-nums">
      {shown.map((m) => (
        <div key={m.id} className="contents">
          <dt className="text-muted-foreground">
            {m.id === "vcpu"
              ? `${t(`usage.col.${m.label}`)} (${t(`usage.basis.${basis}`)})`
              : t(`usage.col.${m.label}`)}
          </dt>
          <dd className="min-w-0">
            <Num value={m.value(amounts, basis)} kind={m.kind} />
          </dd>
        </div>
      ))}
    </dl>
  );
}
