import { cn } from "cn";
import { Suspense, useId, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import {
  DEFAULT_WINDOW,
  type ForecastResponse,
  type ForecastWindow,
  type Trend,
  useForecast,
  WHAT_IF_RATIOS,
  WINDOWS,
} from "@/capacity/api";
import {
  amountText,
  dayText,
  fullText,
  projection,
  RESOURCE_COLOR,
  type Resource,
  rangeText,
  type Scope,
  poolName,
  poolScope,
  scopeOf,
  slopeText,
  statusKey,
  statusTone,
  trendsOf,
  unitOf,
} from "@/capacity/model";
import { GpuRoom } from "@/capacity/GpuRoom";
import { Pending } from "@/capacity/parts";
import { InlineField } from "@/components/InlineField";
import type { ChartLine } from "@/charts/TimeChart";
import { TimeChart } from "@/charts/lazyTimeChart";
import { useRows } from "@/components/Pager";
import { StatusChip } from "@/components/StatusChip";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import {
  NativeSelect,
  NativeSelectOptGroup,
  NativeSelectOption,
} from "@/components/ui/native-select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatBytes, formatStamp } from "@/lib/format";
import { useCapacity } from "@/physical/api";
import { BackupsShared } from "@/physical/BackupsShared";
import { clusterDisks, diskTotalText, nodeDisks, otherUsed } from "@/physical/disks";
import { stateHint } from "@/stateHints/stateHint";

/** 예측의 까닭과 할 일. 늘지 않거나 기간 안에 차지 않으면 정상이다. */
function trendHint(trend: Trend, generatedAt: number) {
  if (trend.status === "no_growth" || trend.status === "beyond_horizon") {
    return null;
  }
  const soon = trend.status === "ok" && statusTone(trend, generatedAt) === "danger";
  return stateHint(soon ? "capacity.soon" : `capacity.${trend.status}`);
}

const CHART_HEIGHT = 180;

/** 자원 하나의 차트: 하루 값 선, 직선(점선), 앞날의 80 % 구간 면, 주의·가득 가로선 */
function TrendChart({
  name,
  resource,
  trend,
  generatedAt,
  windowDays,
}: {
  name: string;
  resource: Resource;
  trend: Trend;
  generatedAt: number;
  windowDays: number;
}) {
  const { t, i18n } = useTranslation();
  const id = useId();
  const p = useMemo(
    () => projection(trend, generatedAt, windowDays),
    [trend, generatedAt, windowDays],
  );
  const color = RESOURCE_COLOR[resource];
  const lines: ChartLine[] = useMemo(() => {
    const out: ChartLine[] = [{ label: t("capacityPlan.chart.daily"), color, values: p.daily }];
    if (p.line.some((v) => v != null)) {
      out.push({
        label: t("capacityPlan.chart.line"),
        color,
        values: p.line,
        dash: [6, 4],
        max: p.upper,
        min: p.lower,
      });
    }
    out.push(
      { label: t("capacityPlan.chart.warn"), color, tone: "warning", values: p.warn, dash: [2, 3] },
      { label: t("capacityPlan.chart.full"), color, tone: "danger", values: p.capacity },
    );
    return out;
  }, [p, color, t]);
  const tone = statusTone(trend, generatedAt);
  return (
    <Card role="region" aria-labelledby={id} className="min-w-0" data-resource={resource}>
      <CardHeader>
        <CardTitle id={id}>
          <h2>{name}</h2>
        </CardTitle>
      </CardHeader>
      <CardContent className="flex flex-col gap-2">
        <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
          <p className="text-sm font-medium tabular-nums">{amountText(trend)}</p>
          <StatusChip tone={tone} hint={trendHint(trend, generatedAt)}>
            {t(statusKey(trend, generatedAt))}
          </StatusChip>
        </div>
        <p className="text-sm">{fullText(t, trend, generatedAt, i18n.language)}</p>
        <p className="text-xs text-muted-foreground">
          {[
            slopeText(t, trend),
            trend.r2 != null && t("capacityPlan.r2", { value: trend.r2.toFixed(2) }),
            trend.unsteady && t("capacityPlan.unsteady"),
            t("capacityPlan.daysUsed", { used: trend.days_used, missing: trend.days_missing }),
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
        <Suspense fallback={<div style={{ height: CHART_HEIGHT }} />}>
          <TimeChart times={p.times} lines={lines} unit={unitOf(trend)} height={CHART_HEIGHT} />
        </Suspense>
      </CardContent>
    </Card>
  );
}

/** 자원 표: 자원·지금·하루 증가·주의·가득·범위·R²·상태 */
function TrendTable({
  rows,
  generatedAt,
  labelledBy,
}: {
  rows: [string, Trend][];
  generatedAt: number;
  labelledBy: string;
}) {
  const { t, i18n } = useTranslation();
  const day = (v: number | undefined) => (v == null ? "—" : dayText(v, i18n.language));
  // 휴대폰은 하루 증가·주의·범위·R²를 빼고 칸 글을 접는다(표 안 가로 스크롤 대신 — 그 값은 위 카드에도 있다, 계획 85-8)
  const wide = "max-md:hidden";
  const fold = "whitespace-nowrap max-md:whitespace-normal";
  const { rows: shown, pager } = useRows("capacity-trends", rows);
  return (
    <div className="flex flex-col gap-2">
      <Table aria-labelledby={labelledBy}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("capacityPlan.col.resource")}</TableHead>
            <TableHead>{t("capacityPlan.col.now")}</TableHead>
            <TableHead className={wide}>{t("capacityPlan.col.slope")}</TableHead>
            <TableHead className={wide}>{t("capacityPlan.col.warn")}</TableHead>
            <TableHead>{t("capacityPlan.col.full")}</TableHead>
            <TableHead className={wide}>{t("capacityPlan.col.range")}</TableHead>
            <TableHead className={wide}>{t("capacityPlan.col.r2")}</TableHead>
            <TableHead>{t("capacityPlan.col.status")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {shown.map(([name, trend]) => (
            <TableRow key={name}>
              <TableCell className="font-medium max-md:whitespace-normal">{name}</TableCell>
              <TableCell className={cn("tabular-nums", fold)}>{amountText(trend)}</TableCell>
              <TableCell className={cn("tabular-nums whitespace-nowrap", wide)}>
                {slopeText(t, trend)}
              </TableCell>
              <TableCell className={cn("whitespace-nowrap", wide)}>{day(trend.warn_at)}</TableCell>
              <TableCell className={fold}>{day(trend.full_at)}</TableCell>
              <TableCell className={cn("whitespace-nowrap", wide)}>
                {rangeText(t, trend, i18n.language) ?? "—"}
              </TableCell>
              <TableCell className={cn("tabular-nums", wide)}>
                {trend.r2?.toFixed(2) ?? "—"}
              </TableCell>
              <TableCell>
                <StatusChip
                  tone={statusTone(trend, generatedAt)}
                  hint={trendHint(trend, generatedAt)}
                >
                  {t(statusKey(trend, generatedAt))}
                </StatusChip>
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      {pager}
    </div>
  );
}

/**
 * 지금 스토리지(디스크마다 한 번 — `/capacity`): 클러스터·노드 범위는 전체(디스크·풀 수)와 사용을 VM 디스크·그 외로 나눠 한 줄,
 * 풀 범위는 그 풀이 다른 풀과 한 디스크를 나눠 쓰면 그 풀의 "사용"이 디스크 전체의 사용임을 말한다. 용량을 읽지 못하면 없다.
 */
function DiskNote({ scope }: { scope: Scope }) {
  const { t } = useTranslation();
  const capacity = useCapacity();
  const c = capacity.data;
  if (!c) return null;
  if (scope.kind === "pool") {
    const node = c.nodes.find((n) => n.node === scope.pool.node);
    const disk = node?.disks?.find((d) => d.pools.includes(scope.pool.pool));
    if (scope.pool.shared || !disk || disk.pools.length < 2) return null;
    return (
      <p data-disk-note className="text-xs text-muted-foreground">
        {t("disk.forecastPoolShared", {
          pools: disk.pools.filter((p) => p !== scope.pool.pool).join("·"),
          total: formatBytes(disk.total_bytes),
        })}
      </p>
    );
  }
  const node = scope.kind === "node" ? c.nodes.find((n) => n.id === scope.node.id) : undefined;
  if (scope.kind === "node" && !node) return null;
  const s = node ? nodeDisks(node) : clusterDisks(c);
  const other = otherUsed(s);
  return (
    <div data-disk-note className="flex flex-col gap-0.5 text-xs text-muted-foreground">
      <p className="tabular-nums">
        {t("disk.planLine", { total: diskTotalText(t, s), used: formatBytes(s.used) })}
        {s.vmUsed !== undefined &&
          other !== undefined &&
          ` (${t("disk.vmUsed")} ${formatBytes(s.vmUsed)} · ${t("disk.otherUsed")} ${formatBytes(other)})`}
      </p>
      {s.backupsShared && <BackupsShared />}
    </div>
  );
}

/**
 * 할당 기준의 비율과 출처(계획 86): "설정값 ×4.0" · 한도가 없으면 "기본 ×4.0" · 고른 "만약 ×8.0". 다른 비율은 거르기 줄의
 * 고르기(`RatioPicker`)로 물어본다(설정은 바뀌지 않는다). 옛 서버의 답(출처 없음)은 지금 화면 그대로 — 줄이 없다.
 */
function RatioLine({ forecast }: { forecast: ForecastResponse }) {
  const { t } = useTranslation();
  const source = forecast.ratio_source;
  if (!source) return null;
  const ratio = forecast.vcpu_ratio.toFixed(1);
  const memory = forecast.memory_ratio?.toFixed(1);
  return (
    <div
      data-ratio-source={source}
      className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-sm"
    >
      <p>
        {t(`capacityPlan.ratio.${source}`, { ratio })}
        {source === "settings" && memory && (
          <span className="text-muted-foreground">
            {" "}
            · {t("capacityPlan.ratio.memory", { ratio: memory })}
          </span>
        )}
      </p>
    </div>
  );
}

/** "만약" vCPU 비율 고르기 — 거르기 줄 안(서버가 비율의 출처를 알릴 때만, 계획 86) */
function RatioPicker({ asked, onAsk }: { asked: number | undefined; onAsk(ratio: string): void }) {
  const { t } = useTranslation();
  return (
    <InlineField id="forecast-ratio" label={t("capacityPlan.ratio.pick")}>
      <NativeSelect
        id="forecast-ratio"
        value={asked === undefined ? "" : String(asked)}
        onChange={(e) => onAsk(e.target.value)}
      >
        <NativeSelectOption value="">{t("capacityPlan.ratio.own")}</NativeSelectOption>
        {WHAT_IF_RATIOS.map((r) => (
          <NativeSelectOption key={r} value={String(r)}>
            ×{r.toFixed(1)}
          </NativeSelectOption>
        ))}
      </NativeSelect>
    </InlineField>
  );
}

/** 답하지 않은 노드·옛 노드·기록을 모르는 풀 */
function Partial({ forecast }: { forecast: ForecastResponse }) {
  const { t } = useTranslation();
  const { unreachable, unsupported, unknown_pools } = forecast.partial;
  const notes = [
    unreachable.length > 0 &&
      t("capacityPlan.partial.unreachable", { nodes: unreachable.join(", ") }),
    unsupported.length > 0 &&
      t("capacityPlan.partial.unsupported", { nodes: unsupported.join(", ") }),
    unknown_pools.length > 0 &&
      t("capacityPlan.partial.unknownPools", { pools: unknown_pools.join(", ") }),
  ].filter(Boolean);
  if (notes.length === 0) return null;
  return (
    <div role="status">
      <ul className="flex flex-col gap-1 text-sm text-warning-fg">
        {notes.map((n) => (
          <li key={n as string}>{n}</li>
        ))}
      </ul>
    </div>
  );
}

/**
 * 예측 탭(계획 81 설계 §4): 범위(클러스터·노드·풀)와 창 고르기, 자원마다 차트, 그 아래 표. 범위·창은 주소(`?scope=`·`?window=`)에
 * 둔다. 클러스터는 VM 수요의 합이라 노드를 더하고 빼도 계단이 없다 — 노드 단위는 VM 옮기기 계단이 있을 수 있어 결정은 클러스터·
 * 풀 기준으로 안내한다.
 */
export function ForecastTab() {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const window = (WINDOWS.find((w) => String(w) === params.get("window")) ??
    DEFAULT_WINDOW) as ForecastWindow;
  // "만약" vCPU 비율(`?ratio=`): 없으면 서버가 설정 값(계획 86 — 노드마다 실효 비율)을 쓴다
  const ratio = WHAT_IF_RATIOS.find((r) => String(r) === params.get("ratio"));
  const forecast = useForecast(window, true, ratio);
  const tableId = useId();
  const set = (key: string, value: string) =>
    setParams(
      (p) => {
        if (value === "") p.delete(key);
        else p.set(key, value);
        return p;
      },
      { replace: true },
    );
  if (!forecast.data) {
    return <Pending error={forecast.error} />;
  }
  const f = forecast.data;
  const scopeValue = params.get("scope") ?? "cluster";
  const scope = scopeOf(scopeValue, f);
  const named: [string, Trend][] = trendsOf(scope, f).map(([res, trend]) => [
    t(`capacityPlan.res.${res}`),
    trend,
  ]);
  return (
    <div className="flex flex-col gap-5">
      {/* 거르기 줄(한 줄·이름은 칸 안): 범위 · 창 · "만약" 비율 · 오른쪽 끝에 계산한 시각 */}
      <div
        role="group"
        aria-label={t("capacityPlan.filters")}
        className="flex flex-wrap items-center gap-2"
      >
        <InlineField id="forecast-scope" label={t("capacityPlan.scope")}>
          <NativeSelect
            id="forecast-scope"
            value={scope.kind === "cluster" ? "cluster" : scopeValue}
            onChange={(e) => set("scope", e.target.value)}
          >
            <NativeSelectOption value="cluster">
              {t("capacityPlan.scopeCluster")}
            </NativeSelectOption>
            {f.nodes.length > 0 && (
              <NativeSelectOptGroup label={t("capacityPlan.scopeNodes")}>
                {f.nodes.map((n) => (
                  <NativeSelectOption key={n.id} value={`node:${n.id}`}>
                    {n.node}
                  </NativeSelectOption>
                ))}
              </NativeSelectOptGroup>
            )}
            {f.pools.length > 0 && (
              <NativeSelectOptGroup label={t("capacityPlan.scopePools")}>
                {f.pools.map((p) => (
                  <NativeSelectOption key={poolScope(p)} value={poolScope(p)}>
                    {poolName(p)}
                  </NativeSelectOption>
                ))}
              </NativeSelectOptGroup>
            )}
          </NativeSelect>
        </InlineField>
        <InlineField id="forecast-window" label={t("capacityPlan.window")}>
          <NativeSelect
            id="forecast-window"
            value={String(window)}
            onChange={(e) => set("window", e.target.value)}
          >
            {WINDOWS.map((w) => (
              <NativeSelectOption key={w} value={String(w)}>
                {t("capacityPlan.windowDays", { count: w })}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </InlineField>
        {f.ratio_source && <RatioPicker asked={ratio} onAsk={(r) => set("ratio", r)} />}
        {/* 창을 바꾸는 동안은 앞 답을 그대로 두고 이 한 줄만 바꾼다(고르기 초점이 남는다) */}
        {forecast.isPlaceholderData ? (
          <p role="status" className="text-xs text-muted-foreground sm:ml-auto">
            {t("capacityPlan.refreshing")}
          </p>
        ) : (
          <p className="text-xs text-muted-foreground sm:ml-auto">
            {t("capacityPlan.generatedAt", {
              time: formatStamp(new Date(f.generated_at)),
            })}
          </p>
        )}
      </div>
      <p className="text-sm text-muted-foreground">{t(`capacityPlan.scopeHint.${scope.kind}`)}</p>
      <DiskNote scope={scope} />
      <RatioLine forecast={f} />
      <Partial forecast={f} />
      <div className="grid grid-cols-1 gap-4 xl:grid-cols-2">
        {trendsOf(scope, f).map(([res, trend]) => (
          <TrendChart
            key={res}
            name={t(`capacityPlan.res.${res}`)}
            resource={res}
            trend={trend}
            generatedAt={f.generated_at}
            windowDays={f.window_days}
          />
        ))}
      </div>
      <section className="flex flex-col gap-2">
        <h2 id={tableId} className="font-medium">
          {t("capacityPlan.tableTitle")}
        </h2>
        <TrendTable rows={named} generatedAt={f.generated_at} labelledBy={tableId} />
        <p className="text-xs text-muted-foreground">{t("capacityPlan.method")}</p>
      </section>
      {scope.kind === "cluster" && <GpuRoom />}
    </div>
  );
}
