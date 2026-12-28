import { cn } from "cn";
import { Suspense, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { TimeChart } from "@/charts/lazyTimeChart";
import {
  fieldStats,
  formatValue,
  pointTimes,
  type ChartSpec,
  type Range,
  type Series,
} from "@/charts/metrics";
import type { ChartLine } from "@/charts/TimeChart";
import { Button } from "@/components/ui/button";
import { useNow } from "@/lib/useNow";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";

export const CHART_HEIGHT = 160;

/** 차트 높이만 한 자리(불러오는 동안) */
export function ChartSkeleton({ height = CHART_HEIGHT }: { height?: number }) {
  return (
    <div aria-hidden className="w-full animate-pulse rounded-md bg-muted" style={{ height }} />
  );
}

/** 시각을 범위에 맞게: 1시간·1일은 날짜 없이, 1시간은 칸이 1분보다 짧으므로 초까지 */
export function timeText(ms: number, range: Range, language: string): string {
  const date = new Date(ms);
  return range === "hour" || range === "day"
    ? date.toLocaleTimeString(language, {
        hour: "2-digit",
        minute: "2-digit",
        ...(range === "hour" && { second: "2-digit" }),
      })
    : date.toLocaleString(language, { dateStyle: "short", timeStyle: "short" });
}

/** "지금"으로 볼 끝 칸 수: 마지막 칸은 아직 차는 중일 수 있어 그 앞 칸까지 본다 */
const NOW_BUCKETS = 2;

/**
 * "지금" 값: 끝 칸(들)에 값이 있을 때만. 그 앞의 값은 지금이 아니다 — 멈춘 VM의 몇 시간 전 값을 "지금"이라 하지 않는다("—").
 * 서버가 열을 지금까지 채워 주지 않을 수도 있으므로(끝난 뒤의 칸이 아예 없다) `at`을 주면 그 칸의 시각도 본다: 칸의 시작이
 * 지금보다 세 칸 넘게 옛것이면(끝 두 칸 + 차는 중인 칸) 지금이 아니다.
 */
export function nowValue(
  values: readonly (number | null)[],
  at?: { start: number; step: number; now: number },
): number | null {
  for (let i = values.length - 1; i >= Math.max(0, values.length - NOW_BUCKETS); i -= 1) {
    const v = values[i];
    if (v !== null && v !== undefined) {
      if (at && at.step > 0 && at.now - (at.start + i * at.step) > (NOW_BUCKETS + 1) * at.step) {
        return null;
      }
      return v;
    }
  }
  return null;
}

/**
 * 지표 차트 하나(계획 85 틀 T4): 머리에 제목 + 통계 한 줄("지금 8 % · 평균 7.8 % · 최대 18.5 %") + "표로 보기", 그 아래 uPlot
 * 차트(AVG 선과 MAX·MIN 띠). "표로 보기"를 눌렀을 때만 요약 표(AVG·MAX·MIN, 있으면 p50·p95 — 근사면 "≈")와 시각별 값 표가 펴진다.
 * 차트에는 화면 읽기 프로그램이 읽을 요약(`aria-label`)을 단다.
 */
export function MetricChart({
  spec,
  series,
  range,
  query,
  height = CHART_HEIGHT,
  title: titleProp,
  extra,
  fieldLabel,
}: {
  /** GPU 차트(계획 94-8)는 `id`가 넷 밖이라 제목(`title`)을 함께 준다 */
  spec: Omit<ChartSpec, "id"> & { id: string };
  series: Series | undefined;
  range: Range;
  query: { isError: boolean; error: unknown };
  height?: number;
  /** 제목(없으면 `metrics.chart.<id>`) */
  title?: string;
  /** 통계 줄 아래 한 줄(VM 네트워크 차트의 "이 기간 받음 … / 보냄 …" — 사용량 장부의 합, 계획 87-6) */
  extra?: React.ReactNode;
  /** 칸 이름(없으면 `metrics.field.<field>` — GPU 차트(계획 94-8)는 늦게 받는 문구로 준다) */
  fieldLabel?: (field: string) => string;
}) {
  const { t, i18n } = useTranslation();
  const label = (field: string) => fieldLabel?.(field) ?? t(`metrics.field.${field}`);
  const id = useId();
  const [table, setTable] = useState(false);
  // "지금" 값이 낡았는지 보는 시각(30초마다)
  const now = useNow(30_000);
  const title = titleProp ?? t(`metrics.chart.${spec.id}`);
  const times = useMemo(() => (series ? pointTimes(series, spec.fields) : []), [series, spec]);
  const lines = useMemo<ChartLine[]>(
    () =>
      spec.fields.map((field, i) => {
        const cf = series?.columns[field];
        return {
          label: fieldLabel?.(field) ?? t(`metrics.field.${field}`),
          color: i,
          values: cf?.avg ?? [],
          ...(cf?.max?.length && cf.min?.length ? { max: cf.max, min: cf.min } : {}),
        };
      }),
    [series, spec, t, fieldLabel],
  );

  let body: React.ReactNode;
  let statLine: React.ReactNode = null;
  let tableButton: React.ReactNode = null;
  if (!series) {
    body = query.isError ? (
      <p className="text-sm text-destructive">{errorMessage(t, query.error)}</p>
    ) : (
      <ChartSkeleton height={height} />
    );
  } else {
    const stats = spec.fields.map((field) => ({ field, stat: fieldStats(series, field) }));
    const pct = spec.fields.map((field) => series.pct?.[field]);
    const hasPct = pct.some((p) => p !== undefined);
    const approx = pct.some((p) => p?.approx);
    const fmt = (v: number | null | undefined) => formatValue(v, spec.unit);
    const summary = t("metrics.summary", {
      title,
      range: t(`metrics.ranges.${range}`),
      values: stats
        .map(({ field, stat }) =>
          t("metrics.summaryField", {
            field: label(field),
            avg: fmt(stat.avg),
            max: fmt(stat.max),
            min: fmt(stat.min),
          }),
        )
        .join("; "),
    });
    const multi = stats.length > 1;
    // 머리의 통계 한 줄(계획 85 틀 T4): 선마다 "지금 · 평균 · 최대"(선이 여럿이면 색 점과 이름을 앞에). 나머지는 "표로 보기".
    statLine = (
      <p
        data-slot="metric-stats"
        className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-0.5 text-xs text-muted-foreground tabular-nums"
      >
        {stats.map(({ field, stat }, i) => (
          // 좁은 칸에서는 "지금 · 평균 · 최대"가 조각마다 다음 줄로(한 덩어리로 칸 밖으로 나갔다)
          <span
            key={field}
            className="inline-flex min-w-0 flex-wrap items-center gap-x-1.5 [&>span]:whitespace-nowrap"
          >
            {multi && (
              <>
                <span
                  aria-hidden
                  className="inline-block size-2 rounded-full"
                  style={{ background: `var(--chart-${(i % 5) + 1})` }}
                />
                <span>{label(field)}</span>
              </>
            )}
            <span>
              {t("metrics.now")}{" "}
              <span className="font-medium text-foreground">
                {fmt(
                  nowValue(lines[i]!.values, { start: series.start, step: series.step_ms, now }),
                )}
              </span>
            </span>
            <span>
              · {t("metrics.avgShort")} {fmt(stat.avg)}
            </span>
            <span>
              · {t("metrics.maxShort")} {fmt(stat.max)}
            </span>
          </span>
        ))}
      </p>
    );
    tableButton = (
      <Button
        variant="ghost"
        size="sm"
        className="ml-auto shrink-0"
        aria-expanded={table}
        aria-label={t(table ? "metrics.hideTableOf" : "metrics.showTableOf", { title })}
        onClick={() => setTable(!table)}
      >
        {t(table ? "metrics.hideTable" : "metrics.showTable")}
      </Button>
    );
    body = (
      <>
        <div role="img" aria-label={summary}>
          <Suspense fallback={<ChartSkeleton height={height} />}>
            <TimeChart times={times} lines={lines} unit={spec.unit} height={height} />
          </Suspense>
        </div>
        {series.covered_from !== undefined && (
          <p className="text-xs text-muted-foreground">
            {t("metrics.coveredFrom", {
              time: timeText(series.covered_from, "week", i18n.language),
            })}
          </p>
        )}
        {table && (
          <>
            <Table aria-label={t("metrics.legendOf", { title })} className="text-xs">
              <TableHeader>
                <TableRow>
                  <TableHead>{t("metrics.series")}</TableHead>
                  <TableHead>{t("metrics.avg")}</TableHead>
                  <TableHead>{t("metrics.max")}</TableHead>
                  <TableHead>{t("metrics.min")}</TableHead>
                  {hasPct && (
                    <>
                      <TableHead>{approx ? `${t("metrics.p50")} ≈` : t("metrics.p50")}</TableHead>
                      <TableHead>{approx ? `${t("metrics.p95")} ≈` : t("metrics.p95")}</TableHead>
                    </>
                  )}
                </TableRow>
              </TableHeader>
              <TableBody>
                {stats.map(({ field, stat }, i) => (
                  <TableRow key={field}>
                    <TableCell>
                      <span
                        aria-hidden
                        className="mr-1.5 inline-block size-2 rounded-full"
                        style={{ background: `var(--chart-${(i % 5) + 1})` }}
                      />
                      {label(field)}
                    </TableCell>
                    <TableCell className="tabular-nums">{fmt(stat.avg)}</TableCell>
                    <TableCell className="tabular-nums">{fmt(stat.max)}</TableCell>
                    <TableCell className="tabular-nums">{fmt(stat.min)}</TableCell>
                    {hasPct && (
                      <>
                        <TableCell className="tabular-nums">{fmt(pct[i]?.p50)}</TableCell>
                        <TableCell className="tabular-nums">{fmt(pct[i]?.p95)}</TableCell>
                      </>
                    )}
                  </TableRow>
                ))}
              </TableBody>
            </Table>
            {approx && <p className="text-xs text-muted-foreground">{t("metrics.approxNote")}</p>}
            <div className="max-h-64 overflow-y-auto">
              <Table aria-label={t("metrics.tableOf", { title })} className="text-xs">
                <TableHeader>
                  <TableRow>
                    <TableHead>{t("metrics.time")}</TableHead>
                    {spec.fields.map((field) => (
                      <TableHead key={field}>{label(field)}</TableHead>
                    ))}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {times.map((time, i) => (
                    <TableRow key={time}>
                      <TableCell>{timeText(time, range, i18n.language)}</TableCell>
                      {lines.map((line) => (
                        <TableCell key={line.label} className="tabular-nums">
                          {fmt(line.values[i])}
                        </TableCell>
                      ))}
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          </>
        )}
      </>
    );
  }

  return (
    <section aria-labelledby={id} className="flex min-w-0 flex-col gap-2">
      {/* 제목 줄(오른쪽 "표로 보기") 아래에 통계 한 줄 — 옆 차트와 머리 높이가 같아 차트가 나란히 선다 */}
      <div className="flex min-w-0 flex-col gap-1">
        <div className="flex min-h-7 items-center gap-3">
          <h3 id={id} className="text-sm font-medium">
            {title}
          </h3>
          {tableButton}
        </div>
        {statLine}
        {extra}
      </div>
      {body}
    </section>
  );
}

/**
 * 차트 넷을 한 묶음으로(두 칸 격자). 바깥 여백은 부르는 쪽이 정한다. `wide`면 아주 넓은 화면(1800px~ — 1920, 단위를 rem으로 써야 `lg:`보다 뒤에 놓인다)에서 세 칸(틀 T4 —
 * 디스크·네트워크가 첫 화면에 들어온다).
 */
export function MetricCharts({
  specs,
  series,
  range,
  query,
  wide = false,
  extras,
}: {
  specs: ChartSpec[];
  series: Series | undefined;
  range: Range;
  query: { isError: boolean; error: unknown };
  wide?: boolean;
  /** 차트마다 머리에 더할 줄(`MetricChart`의 `extra`) */
  extras?: Partial<Record<ChartSpec["id"], React.ReactNode>>;
}) {
  const hasExtra = Object.values(extras ?? {}).some(Boolean);
  return (
    <div
      className={cn("grid grid-cols-1 gap-6 lg:grid-cols-2", wide && "min-[112.5rem]:grid-cols-3")}
    >
      {specs.map((spec) => (
        <MetricChart
          key={spec.id}
          spec={spec}
          series={series}
          range={range}
          query={query}
          // 한 차트에만 머리 줄이 더 있으면 다른 차트에 같은 높이의 빈 줄 — 나란한 차트의 그림이 같은 높이에서 시작한다
          extra={extras?.[spec.id] ?? (hasExtra ? <p aria-hidden className="h-4" /> : undefined)}
        />
      ))}
    </div>
  );
}
