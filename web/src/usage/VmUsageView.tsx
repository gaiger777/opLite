import { ChevronRight, Download, Gauge } from "lucide-react";
import { type ReactNode, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { CopyButton } from "@/components/CopyButton";
import { EmptyState } from "@/components/EmptyState";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatMib } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";
import {
  exportHref,
  isMissing,
  isUnavailable,
  type Period,
  periodQuery,
  type Step,
  type UsageBar,
  type UsageVmDetail,
  useUsageVm,
} from "@/usage/api";
import { Num } from "@/usage/columns";
import {
  formatAmount,
  formatCompact,
  formatCoverage,
  formatExact,
  formatMinute,
} from "@/usage/format";
import {
  type Change,
  changes,
  defaultStep,
  diskLanes,
  type Field,
  pendings,
  type Pending,
  type Stair,
  stairs,
  stepFits,
} from "@/usage/model";
import { PeriodWindow } from "@/usage/UsagePeriodPicker";

const STEPS: Step[] = ["hour", "day", "week", "month"];

/** 칸 값의 글(vCPU 수·메모리·디스크 크기) */
function valueText(field: Field | "disk", value: number): string {
  return field === "vcpus"
    ? `${value} vCPU`
    : field === "memory"
      ? formatMib(value)
      : formatBytes(value);
}

/**
 * 바뀐 곳 표시(계단 위의 세로 줄): 누르면 언제·누가·무엇으로·작업·감사 줄(설계 §10.4). 풍선이 아니라 눌러 여는 판이다(링크·복사
 * 단추를 담는다).
 */
function ChangeMarker({ change, left }: { change: Change; left: number }) {
  const { t } = useTranslation();
  const id = useId();
  const field = t(`usage.vm.lane.${change.field}`);
  // "vCPU 1 → 2"·"메모리 4 GiB → 8 GiB"(칸 이름이 이미 vCPU다)
  const shown = (v: number) => (change.field === "vcpus" ? String(v) : valueText(change.field, v));
  const from = shown(change.from);
  const to = shown(change.to);
  const time = formatMinute(change.at);
  const by = change.segment.changed_by;
  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          data-change-marker=""
          aria-label={t("usage.vm.changeOf", { time, field, from, to })}
          style={{ left: `${left}%` }}
          className="absolute inset-y-0 z-10 -ml-2 flex w-4 justify-center rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <span aria-hidden className="h-full w-0.5 bg-foreground/70" />
        </button>
      </PopoverTrigger>
      <PopoverContent className="w-auto max-w-80 text-sm" aria-labelledby={`${id}-title`}>
        <p id={`${id}-title`} className="font-medium">
          {t("usage.vm.change", { field, from, to })}
        </p>
        <dl className="mt-2 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
          <dt className="text-muted-foreground">{t("usage.vm.when")}</dt>
          <dd className="tabular-nums">{time}</dd>
          <dt className="text-muted-foreground">{t("usage.vm.by")}</dt>
          <dd>{by?.actor ?? t("usage.vm.system")}</dd>
          <dt className="text-muted-foreground">{t("usage.vm.how")}</dt>
          <dd>{t(`usage.vm.sources.${by?.source ?? "system"}`)}</dd>
          {by?.task && (
            <>
              <dt className="text-muted-foreground">{t("usage.vm.task")}</dt>
              <dd>
                <Link
                  to={`/tasks?task=${encodeURIComponent(by.task)}`}
                  className="underline underline-offset-4"
                >
                  {t("usage.vm.openTask")}
                </Link>
              </dd>
            </>
          )}
          {by?.request && (
            <>
              <dt className="text-muted-foreground">{t("usage.vm.auditEntry")}</dt>
              <dd className="inline-flex items-center gap-1">
                <code className="text-xs break-all">{by.request}</code>
                <CopyButton text={by.request} label={t("usage.vm.copyAudit")} />
              </dd>
            </>
          )}
        </dl>
        {change.segment.approx_time && (
          <p className="mt-2 text-xs text-muted-foreground">{t("usage.vm.approxTime")}</p>
        )}
      </PopoverContent>
    </Popover>
  );
}

/** 보류 값 ◇(그 구간 끝 — "다음 재시작 때") */
function PendingMark({ pending, left }: { pending: Pending; left: number }) {
  const { t } = useTranslation();
  const text = t("usage.vm.pendingOf", {
    field: t(`usage.vm.lane.${pending.field}`),
    value: valueText(pending.field, pending.value),
  });
  return (
    <span
      role="img"
      data-pending=""
      aria-label={text}
      title={text}
      style={{ left: `${left}%` }}
      className="absolute top-0 z-10 -ml-1.5 text-xs leading-none text-foreground"
    >
      ◇
    </span>
  );
}

/**
 * 계단 한 줄(vCPU·메모리·디스크 볼륨 하나): 칸마다 높이 = 값 ÷ 그 줄의 최대, 꺼진 동안은 빗금, 칸 안에 값(자리가 나면). 화면
 * 읽기에는 줄 전체를 한 문장으로(`role="img"`), 바뀐 곳 단추는 따로 포커스된다.
 */
function Lane({
  label,
  field,
  steps,
  from,
  until,
  color,
  marks,
}: {
  label: string;
  field: Field | "disk";
  steps: Stair[];
  from: number;
  until: number;
  color: string;
  marks?: ReactNode[];
}) {
  const { t } = useTranslation();
  const span = Math.max(1, until - from);
  const pct = (ms: number) => ((Math.min(Math.max(ms, from), until) - from) / span) * 100;
  const max = Math.max(1, ...steps.map((s) => s.value));
  const described = steps
    .map((s) =>
      t(s.off ? "usage.vm.offText" : "usage.vm.stepText", {
        value: valueText(field, s.value),
        from: formatMinute(s.from),
        until: formatMinute(s.until),
      }),
    )
    .join("; ");
  return (
    <div
      className="grid grid-cols-1 items-center gap-x-3 gap-y-1 sm:grid-cols-[minmax(5rem,9rem)_1fr]"
      data-lane={label}
    >
      <span className="truncate text-xs text-muted-foreground" title={label}>
        {label}
      </span>
      <div className="relative h-10 rounded-sm bg-alloc-track">
        <div
          role="img"
          aria-label={t("usage.vm.laneOf", { lane: label, steps: described })}
          className="absolute inset-0"
        >
          {steps.map((s) => {
            const left = pct(s.from);
            const width = pct(s.until) - left;
            return (
              <div
                key={s.from}
                data-stair=""
                data-off={s.off ? "" : undefined}
                className="absolute bottom-0 overflow-hidden border-t-2"
                style={{
                  left: `${left}%`,
                  width: `${width}%`,
                  height: `${Math.max(12, (s.value / max) * 100)}%`,
                  borderColor: color,
                  background: s.off
                    ? `repeating-linear-gradient(135deg, color-mix(in oklch, ${color} 30%, transparent) 0 3px, transparent 3px 7px)`
                    : `color-mix(in oklch, ${color} 22%, transparent)`,
                }}
              >
                {width > 8 && (
                  <span
                    aria-hidden
                    className="block truncate px-1 text-[11px] leading-4 tabular-nums"
                  >
                    {valueText(field, s.value)}
                  </span>
                )}
              </div>
            );
          })}
        </div>
        {marks}
      </div>
    </div>
  );
}

/** 할당 계단(설계 §10.4): vCPU·메모리·디스크 볼륨마다, 바뀐 곳·보류 표시와 범례 */
function AllocationChart({ data }: { data: UsageVmDetail }) {
  const { t } = useTranslation();
  const from = data.from_ms;
  const until = data.until_ms;
  const span = Math.max(1, until - from);
  const pct = (ms: number) => ((Math.min(Math.max(ms, from), until) - from) / span) * 100;
  const lane = (field: Field, color: string) => (
    <Lane
      label={t(`usage.vm.lane.${field}`)}
      field={field}
      steps={stairs(data.segments, (s) => (field === "vcpus" ? s.vcpus : s.memory_mib))}
      from={from}
      until={until}
      color={color}
      marks={[
        ...changes(data.segments, field).map((c) => (
          <ChangeMarker key={`c${c.at}`} change={c} left={pct(c.at)} />
        )),
        ...pendings(data.segments, field).map((p) => (
          <PendingMark key={`p${p.from}`} pending={p} left={pct(p.until)} />
        )),
      ]}
    />
  );
  return (
    <section aria-labelledby="usage-allocation" className="flex flex-col gap-2">
      <h3 id="usage-allocation" className="text-sm font-medium">
        {t("usage.vm.allocation")}
      </h3>
      {lane("vcpus", "var(--chart-cpu)")}
      {lane("memory", "var(--chart-mem)")}
      {diskLanes(data.disks).map((d) => (
        <Lane
          key={d.volume}
          label={t("usage.vm.lane.disk", { name: d.name })}
          field="disk"
          steps={d.stairs}
          from={from}
          until={until}
          color="var(--chart-io)"
        />
      ))}
      <div className="grid grid-cols-1 gap-3 text-[11px] text-muted-foreground tabular-nums sm:grid-cols-[minmax(5rem,9rem)_1fr]">
        <span className="max-sm:hidden" />
        <span className="flex justify-between">
          <span>{formatMinute(from)}</span>
          <span>{formatMinute(until)}</span>
        </span>
      </div>
      <p className="flex flex-wrap gap-x-4 text-xs text-muted-foreground">
        <span>{t("usage.vm.legend.off")}</span>
        <span>{t("usage.vm.legend.change")}</span>
        <span>{t("usage.vm.legend.pending")}</span>
      </p>
    </section>
  );
}

/** 합계 한 줄(설계 §10.4): 실행 · vCPU·시간 · 메모리 GiB·시간 · 디스크 GiB·시간 · 덮음 */
function TotalsLine({ data }: { data: UsageVmDetail }) {
  const { t } = useTranslation();
  const a = data.totals;
  const item = (label: string, node: ReactNode) => (
    <span className="whitespace-nowrap">
      <span className="text-muted-foreground">{label}</span> {node}
    </span>
  );
  return (
    <p
      data-slot="usage-totals"
      className="flex flex-wrap gap-x-4 gap-y-1 rounded-md border bg-surface-1 px-3 py-2 text-sm tabular-nums"
    >
      <span className="font-medium">{t("usage.totals")}</span>
      {item(t("usage.col.running"), <Num value={a.running_hours} kind="amount" />)}
      {item(
        `${t("usage.col.vcpuHours")} (${t("usage.basis.running")})`,
        <Num value={a.vcpu_hours_running} kind="amount" />,
      )}
      {item(
        `${t("usage.col.memoryHours")} (${t("usage.basis.running")})`,
        <Num value={a.memory_gib_hours_running} kind="amount" />,
      )}
      {item(t("usage.col.diskHours"), <Num value={a.disk_gib_hours} kind="amount" />)}
      {item(t("usage.col.coverage"), a.running_ms > 0 ? formatCoverage(a.coverage) : "—")}
    </p>
  );
}

type Unit = "packets" | "bytes";

/** 막대 묶음의 한 줄(받음·보냄 …). 둘째 줄은 같은 색을 옅게 */
interface Series {
  name: string;
  pick(b: UsageBar): number;
}

/** 막대 한 묶음(받음·보냄 또는 읽기·쓰기): 칸마다 줄 수만큼 막대, 높이 = 값 ÷ 최대. 올리면(`title`) 정확한 값과 품질 */
function Bars({
  title,
  bars,
  series,
  format,
  color,
  step,
}: {
  title: string;
  bars: UsageBar[];
  series: Series[];
  format(v: number): string;
  color: string;
  step: string;
}) {
  const { t, i18n } = useTranslation();
  const max = Math.max(1, ...bars.flatMap((b) => series.map((s) => s.pick(b))));
  const shade = (i: number) => (i === 0 ? color : `color-mix(in oklch, ${color} 45%, transparent)`);
  return (
    <div className="flex flex-col gap-1">
      <div
        role="img"
        aria-label={t("usage.vm.barsOf", { title, count: bars.length, step })}
        className="flex h-28 items-end gap-px border-b"
      >
        {bars.map((b) => {
          const quality = b.quality.map((q) => t(`usage.quality.${q}`, { defaultValue: q }));
          const tip = [
            `${b.label} — ${series
              .map(
                (s) => `${s.name} ${format(s.pick(b))} (${formatExact(s.pick(b), i18n.language)})`,
              )
              .join(" · ")}`,
            ...(quality.length > 0
              ? [t("usage.vm.barQuality", { quality: quality.join(", ") })]
              : []),
          ].join("\n");
          return (
            <div
              key={b.from_ms}
              data-bar={b.label}
              title={tip}
              className="flex h-full min-w-0 flex-1 items-end gap-px hover:bg-muted/60"
            >
              {series.map((s, i) => (
                <span
                  key={s.name}
                  className="block flex-1"
                  style={{ height: `${(s.pick(b) / max) * 100}%`, background: shade(i) }}
                />
              ))}
            </div>
          );
        })}
      </div>
      <div className="flex justify-between gap-2 text-[11px] text-muted-foreground tabular-nums">
        <span>{bars[0]?.label}</span>
        <span className="flex gap-3">
          {series.map((s, i) => (
            <span key={s.name} className="inline-flex items-center gap-1">
              <span aria-hidden className="inline-block size-2" style={{ background: shade(i) }} />
              {s.name}
            </span>
          ))}
        </span>
        <span>{bars.at(-1)?.label}</span>
      </div>
    </div>
  );
}

/** 표로 보기(접기): 구간 표(시작·끝·전원·vCPU·메모리·디스크·누가·무엇으로)와 막대마다의 표 */
function TablesView({ data }: { data: UsageVmDetail }) {
  const { t, i18n } = useTranslation();
  const lang = i18n.language;
  const names = new Map(data.disks.map((d) => [d.volume, d] as const));
  return (
    <details className="group">
      <summary className="inline-flex cursor-pointer items-center gap-1 rounded-sm text-sm font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring">
        <ChevronRight aria-hidden className="size-4 transition-transform group-open:rotate-90" />
        {t("usage.vm.table.show")}
      </summary>
      <div className="flex flex-col gap-4 pt-2">
        <div className="overflow-x-auto">
          <Table aria-label={t("usage.vm.table.segments")} className="text-xs tabular-nums">
            <TableHeader>
              <TableRow>
                <TableHead>{t("usage.vm.table.start")}</TableHead>
                <TableHead>{t("usage.vm.table.end")}</TableHead>
                <TableHead>{t("usage.vm.table.power")}</TableHead>
                <TableHead className="text-right">{t("usage.vm.lane.vcpus")}</TableHead>
                <TableHead className="text-right">{t("usage.vm.lane.memory")}</TableHead>
                <TableHead>{t("usage.vm.table.disks")}</TableHead>
                <TableHead>{t("usage.vm.table.who")}</TableHead>
                <TableHead>{t("usage.vm.table.source")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {data.segments.map((s) => (
                <TableRow key={`${s.from_ms}-${s.raft_index}`}>
                  <TableCell>{formatMinute(s.from_ms)}</TableCell>
                  <TableCell>{formatMinute(s.until_ms)}</TableCell>
                  <TableCell>{t(`usage.vm.power.${s.power}`)}</TableCell>
                  <TableCell className="text-right">
                    {s.vcpus}
                    {s.configured_vcpus !== undefined && ` ◇ ${s.configured_vcpus}`}
                  </TableCell>
                  <TableCell className="text-right">
                    {formatMib(s.memory_mib)}
                    {s.configured_memory_mib !== undefined &&
                      ` ◇ ${formatMib(s.configured_memory_mib)}`}
                  </TableCell>
                  <TableCell className="whitespace-normal">
                    {(s.disks ?? []).map((v) => names.get(v)?.name ?? v.slice(-8)).join(", ")}
                  </TableCell>
                  <TableCell>{s.changed_by?.actor ?? t("usage.vm.system")}</TableCell>
                  <TableCell>{t(`usage.vm.sources.${s.changed_by?.source ?? "system"}`)}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
        <div className="max-h-80 overflow-auto">
          <Table aria-label={t("usage.vm.table.steps")} className="text-xs tabular-nums">
            <TableHeader>
              <TableRow>
                <TableHead>{t("usage.vm.table.label")}</TableHead>
                <TableHead className="text-right">{t("usage.col.running")}</TableHead>
                <TableHead className="text-right">{t("usage.col.rxPackets")}</TableHead>
                <TableHead className="text-right">{t("usage.col.txPackets")}</TableHead>
                <TableHead className="text-right">{t("usage.col.rxBytes")}</TableHead>
                <TableHead className="text-right">{t("usage.col.txBytes")}</TableHead>
                <TableHead className="text-right">{t("usage.col.cpuSeconds")}</TableHead>
                <TableHead className="text-right">{t("usage.col.diskRead")}</TableHead>
                <TableHead className="text-right">{t("usage.col.diskWrite")}</TableHead>
                <TableHead className="text-right">{t("usage.col.coverage")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {data.bars.map((b) => (
                <TableRow key={b.from_ms}>
                  <TableCell>{b.label}</TableCell>
                  <TableCell className="text-right">
                    {formatAmount(b.running_hours, lang)}
                  </TableCell>
                  <TableCell className="text-right">
                    {formatExact(b.net_rx_packets, lang)}
                  </TableCell>
                  <TableCell className="text-right">
                    {formatExact(b.net_tx_packets, lang)}
                  </TableCell>
                  <TableCell className="text-right">{formatBytes(b.net_rx_bytes)}</TableCell>
                  <TableCell className="text-right">{formatBytes(b.net_tx_bytes)}</TableCell>
                  <TableCell className="text-right">{formatAmount(b.cpu_seconds, lang)}</TableCell>
                  <TableCell className="text-right">{formatBytes(b.disk_read_bytes)}</TableCell>
                  <TableCell className="text-right">{formatBytes(b.disk_write_bytes)}</TableCell>
                  <TableCell className="text-right">
                    {b.running_ms > 0 ? formatCoverage(b.coverage) : "—"}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      </div>
    </details>
  );
}

/**
 * VM 하나의 사용량(계획 87-6 — 설계 §10.4): 할당 계단(vCPU·메모리·디스크 볼륨마다, 꺼진 동안 빗금, 바뀐 곳 → 누가·언제·무엇으로,
 * 보류 ◇), 합계 한 줄, 네트워크 막대(시간·날·주·달, 패킷 | 바이트, 받음·보냄), CPU 초·디스크 막대(접힘), 표로 보기, CSV. VM
 * 모니터 탭의 "사용량" 보기와 지운 VM의 넓은 서랍이 같이 쓴다. `vmKey`는 id(지운 VM도).
 */
export function VmUsageView({ vmKey, period }: { vmKey: string; period: Period }) {
  const { t, i18n } = useTranslation();
  const lang = i18n.language;
  const [chosen, setChosen] = useState<{ period: Period; step: Step } | null>(null);
  // 기간을 바꾸면 그 기간의 기본 단위로 돌아간다
  const step =
    chosen && JSON.stringify(chosen.period) === JSON.stringify(period)
      ? chosen.step
      : defaultStep(period);
  const [unit, setUnit] = useState<Unit>("packets");
  const usage = useUsageVm(vmKey, period, step);
  const data = usage.data;
  if (isUnavailable(usage.error) && !data) {
    return (
      <EmptyState
        icon={Gauge}
        title={t("usage.empty.unavailableTitle")}
        description={t("usage.empty.unavailable")}
      />
    );
  }
  if (isMissing(usage.error) && !data) {
    return <EmptyState icon={Gauge} title={t("usage.vm.empty")} />;
  }
  if (!data) {
    return usage.isError ? (
      <p className="text-sm text-destructive">{errorMessage(t, usage.error)}</p>
    ) : (
      <div aria-busy className="flex flex-col gap-3">
        <span className="sr-only">{t("common.loading")}</span>
        <Skeleton className="h-40 w-full" />
        <Skeleton className="h-28 w-full" />
      </div>
    );
  }
  if (data.started_ms === undefined) {
    return (
      <EmptyState
        icon={Gauge}
        title={t("usage.empty.notStartedTitle")}
        description={t("usage.empty.notStarted")}
      />
    );
  }
  const a = data.totals;
  const csv = exportHref("vm", "csv", { vm: data.vm, ...periodQuery(period), step });
  const stepName = t(`usage.vm.step.${step}`);
  const packets = unit === "packets";
  return (
    <div className="flex flex-col gap-5" data-slot="vm-usage">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <PeriodWindow head={data} />
        {data.open && (
          <StatusChip tone="warning" hint={stateHint("usage.open")}>
            {t("usage.open")}
          </StatusChip>
        )}
        {data.final && <StatusChip tone="success">{t("usage.final")}</StatusChip>}
        {data.hidden_segments > 0 && (
          <span role="note" className="text-sm text-muted-foreground">
            {t("usage.hidden", { count: data.hidden_segments })}
          </span>
        )}
        <Button asChild variant="outline" size="sm" className="ml-auto">
          <a href={csv} download aria-label={t("usage.vm.csvLabel")}>
            <Download aria-hidden />
            {t("usage.vm.csv")}
          </a>
        </Button>
      </div>
      {data.segments.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("usage.vm.empty")}</p>
      ) : (
        <AllocationChart data={data} />
      )}
      <TotalsLine data={data} />
      <section aria-labelledby="usage-network" className="flex flex-col gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <h3 id="usage-network" className="mr-auto text-sm font-medium">
            {t("usage.vm.network")}
          </h3>
          <ToggleGroup
            type="single"
            variant="outline"
            size="sm"
            spacing={0}
            value={step}
            onValueChange={(v) => v && setChosen({ period, step: v as Step })}
            aria-label={t("usage.vm.step.label")}
          >
            {STEPS.map((s) => (
              <ToggleGroupItem
                key={s}
                value={s}
                disabled={!stepFits(s, data.from_ms, data.until_ms)}
                className="px-2.5 text-xs"
              >
                {t(`usage.vm.step.${s}`)}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
          <ToggleGroup
            type="single"
            variant="outline"
            size="sm"
            spacing={0}
            value={unit}
            onValueChange={(v) => v && setUnit(v as Unit)}
            aria-label={t("usage.vm.unit.label")}
          >
            {(["packets", "bytes"] as const).map((u) => (
              <ToggleGroupItem key={u} value={u} className="px-2.5 text-xs">
                {t(`usage.vm.unit.${u}`)}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
        </div>
        <Bars
          title={`${t("usage.vm.network")} (${t(`usage.vm.unit.${unit}`)})`}
          bars={data.bars}
          series={[
            {
              name: t("usage.vm.rx"),
              pick: packets ? (b) => b.net_rx_packets : (b) => b.net_rx_bytes,
            },
            {
              name: t("usage.vm.tx"),
              pick: packets ? (b) => b.net_tx_packets : (b) => b.net_tx_bytes,
            },
          ]}
          format={(v) =>
            packets ? t("usage.vm.packets", { count: formatCompact(v, lang) }) : formatBytes(v)
          }
          color="var(--chart-net)"
          step={stepName}
        />
        <p className="text-sm tabular-nums" data-slot="net-total">
          {t("usage.vm.netTotal", {
            rxPackets: formatExact(a.net_rx_packets, lang),
            rxBytes: formatBytes(a.net_rx_bytes),
            txPackets: formatExact(a.net_tx_packets, lang),
            txBytes: formatBytes(a.net_tx_bytes),
          })}
        </p>
      </section>
      <details className="group">
        <summary className="inline-flex cursor-pointer items-center gap-1 rounded-sm text-sm font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring">
          <ChevronRight aria-hidden className="size-4 transition-transform group-open:rotate-90" />
          {t("usage.vm.cpuDisk")}
        </summary>
        <div className="grid gap-4 pt-2 lg:grid-cols-2">
          <div className="flex flex-col gap-1">
            <h4 className="text-xs font-medium">{t("usage.vm.cpu")}</h4>
            <Bars
              title={t("usage.vm.cpu")}
              bars={data.bars}
              series={[{ name: t("usage.vm.cpu"), pick: (b) => b.cpu_seconds }]}
              format={(v) => formatAmount(v, lang)}
              color="var(--chart-cpu)"
              step={stepName}
            />
          </div>
          <div className="flex flex-col gap-1">
            <h4 className="text-xs font-medium">{t("usage.vm.diskRw")}</h4>
            <Bars
              title={t("usage.vm.diskRw")}
              bars={data.bars}
              series={[
                { name: t("usage.vm.read"), pick: (b) => b.disk_read_bytes },
                { name: t("usage.vm.write"), pick: (b) => b.disk_write_bytes },
              ]}
              format={formatBytes}
              color="var(--chart-io)"
              step={stepName}
            />
          </div>
        </div>
      </details>
      <TablesView data={data} />
    </div>
  );
}
