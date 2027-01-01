import { Suspense, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { TimeChart } from "@/charts/lazyTimeChart";
import { CHART_HEIGHT, ChartSkeleton, MetricChart } from "@/charts/MetricChart";
import { formatValue, type Range } from "@/charts/metrics";
import { RangePicker } from "@/charts/RangePicker";
import type { ChartLine } from "@/charts/TimeChart";
import { useRows } from "@/components/Pager";
import { Section } from "@/components/Section";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import type { LoadBalancer } from "@/lb/lb";
import {
  type LbMemberTraffic,
  type LbMetrics,
  pending,
  scaleMarks,
  shares,
  useLbMetrics,
} from "@/lb/monitor/monitor";
import { formatStamp } from "@/lib/format";
import { useNow } from "@/lib/useNow";

const NEW = { id: "new", unit: "opsRate" as const, fields: ["lb_new"] };
const OPEN = { id: "open", unit: "count" as const, fields: ["lb_open"] };
const TRAFFIC = { id: "traffic", unit: "bytesRate" as const, fields: ["lb_in", "lb_out"] };
const REQUESTS = { id: "requests", unit: "opsRate" as const, fields: ["lb_requests"] };
const CODES = {
  id: "codes",
  unit: "opsRate" as const,
  fields: ["lb_2xx", "lb_3xx", "lb_4xx", "lb_5xx"],
};
const TIME = { id: "time", unit: "ms" as const, fields: ["lb_response_ms"] };
const TLS = { id: "tls", unit: "opsRate" as const, fields: ["lb_tls_failed"] };
const MEMBERS = { id: "members", unit: "count" as const, fields: ["lb_members"] };

/** 부하 분산기 서랍의 "모니터" 탭(계획 178): 연결·통신량, 프록시의 요청·응답, 자동 확장의 사용률과 있은 일, 대상마다의 몫 */
export function MonitorTab({ lb }: { lb: LoadBalancer }) {
  const { t } = useTranslation();
  const [range, setRange] = useState<Range>("hour");
  const query = useLbMetrics(lb.id, range);
  const data = query.data;
  // 프록시만 요청과 TLS를 안다.
  const http = !!lb.spec.proxy && lb.spec.listeners.some((l) => l.http);
  const tls = !!lb.spec.proxy && lb.spec.listeners.some((l) => l.tls);
  const chart = (
    spec:
      | typeof NEW
      | typeof OPEN
      | typeof TRAFFIC
      | typeof REQUESTS
      | typeof CODES
      | typeof TIME
      | typeof TLS,
  ) => (
    <MetricChart
      spec={spec}
      series={data}
      range={range}
      query={query}
      title={t(`lbMonitor.chart.${spec.id}`)}
      fieldLabel={(f) => t(`lbMonitor.field.${f}`)}
    />
  );
  return (
    <div className="flex flex-col gap-6">
      <RangePicker value={range} onChange={setRange} />
      {!!data?.unreachable.length && (
        <p role="status" className="text-sm text-warning-fg">
          {t("lbMonitor.missing", { nodes: data.unreachable.join(", ") })}
        </p>
      )}
      {!!data?.unsupported.length && (
        <p role="status" className="text-sm text-warning-fg">
          {t("lbMonitor.old", { nodes: data.unsupported.join(", ") })}
        </p>
      )}
      <div className="grid gap-6 lg:grid-cols-2">
        {http && chart(REQUESTS)}
        {http && chart(CODES)}
        {http && chart(TIME)}
        {tls && chart(TLS)}
        {chart(NEW)}
        {chart(OPEN)}
        {chart(TRAFFIC)}
      </div>
      {data?.autoscale && lb.spec.autoscale && (
        <ScaleCharts lb={lb} data={data} range={range} query={query} />
      )}
      {data && <MemberTraffic members={data.members} requests={http} />}
      <p className="text-xs text-muted-foreground">{t("lbMonitor.note")}</p>
      {http && <p className="text-xs text-muted-foreground">{t("lbMonitor.proxyNote")}</p>}
    </div>
  );
}

function ScaleCharts({
  lb,
  data,
  range,
  query,
}: {
  lb: LoadBalancer;
  data: LbMetrics;
  range: Range;
  query: { isError: boolean; error: unknown };
}) {
  const { t } = useTranslation();
  const now = useNow(30_000);
  const cfg = lb.spec.autoscale!;
  const autoscale = data.autoscale!;
  const series = useMemo(
    () => ({ start: data.start, step_ms: data.step_ms, columns: autoscale }),
    [data, autoscale],
  );
  const { marks, counts } = useMemo(() => scaleMarks({ ...data, autoscale }), [data, autoscale]);
  const { cpu_percent: cpu, memory_percent: memory } = cfg.scale_out!;
  const { times, lines } = useMemo(() => {
    const n = autoscale.lb_members?.avg.length ?? 0;
    const flat = (label: string, at: number, tone?: "warning"): ChartLine => ({
      label,
      color: 2,
      ...(tone && { tone }),
      dash: [6, 4],
      values: Array<number>(n).fill(at),
    });
    const lines: ChartLine[] = [
      { label: t("lbMonitor.field.lb_cpu"), color: 0, values: autoscale.lb_cpu?.avg ?? [] },
      ...(memory === undefined
        ? []
        : [
            {
              label: t("lbMonitor.field.lb_memory"),
              color: 1,
              values: autoscale.lb_memory?.avg ?? [],
            },
          ]),
      ...(cpu === undefined ? [] : [flat(t("lbMonitor.cpuLine", { n: cpu }), cpu, "warning")]),
      ...(memory === undefined
        ? []
        : [flat(t("lbMonitor.memoryLine", { n: memory }), memory, "warning")]),
      flat(t("lbMonitor.inLine", { n: cfg.scale_in!.percent }), cfg.scale_in!.percent),
    ];
    return { times: Array.from({ length: n }, (_, i) => data.start + i * data.step_ms), lines };
  }, [autoscale, data, cfg, cpu, memory, t]);
  const [out, into, failed] = counts;
  const events =
    marks.length > 0
      ? t("lbMonitor.events", { out, in: into, failed })
      : t(data.unreachable.length > 0 ? "lbMonitor.eventsUnknown" : "lbMonitor.noEvents");
  const until = (lb.status.autoscale?.cooldown_until ?? 0) * 1000;
  // 이어진 시간은 지금까지의 칸이 있는 1시간 보기에서만 셈한다.
  const clones = (lb.status.autoscale?.clones ?? []).filter((c) => c.phase === "in-service").length;
  const next =
    cfg.enabled && range === "hour" ? pending(cfg, { ...data, autoscale }, clones) : undefined;
  const title = t("lbMonitor.chart.scale");
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <section aria-label={title} className="flex min-w-0 flex-col gap-2">
        <h3 className="flex min-h-7 items-center text-sm font-medium">{title}</h3>
        <p className="text-xs text-muted-foreground">{events}</p>
        <div role="img" aria-label={`${title}. ${events}`}>
          <Suspense fallback={<ChartSkeleton />}>
            <TimeChart
              times={times}
              lines={lines}
              unit="percent"
              height={CHART_HEIGHT}
              marks={marks}
            />
          </Suspense>
        </div>
        <ul className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          {lines.map((l) => (
            <li key={l.label} className="flex items-center gap-1.5">
              <span
                aria-hidden
                className={l.dash ? "w-3 border-t-2 border-dashed" : "size-2 rounded-full"}
                style={
                  l.dash
                    ? { borderColor: l.tone ? "var(--warning)" : "var(--chart-3)" }
                    : { background: `var(--chart-${l.color + 1})` }
                }
              />
              {l.label}
            </li>
          ))}
        </ul>
        {cfg.enabled && until > now ? (
          <p className="text-sm">
            {t("lbMonitor.cooldown", { time: formatStamp(new Date(until)) })}
          </p>
        ) : (
          next && (
            <p className="text-sm">
              {t(
                `lbMonitor.${next.kind === "above" && lb.status.autoscale?.capped_since ? "capped" : next.kind}`,
                {
                  n: next.minutes,
                  minutes: next.kind === "above" ? cfg.scale_out!.minutes : cfg.scale_in!.minutes,
                },
              )}
            </p>
          )
        )}
      </section>
      <MetricChart
        spec={MEMBERS}
        series={series}
        range={range}
        query={query}
        title={t("lbMonitor.chart.members")}
        fieldLabel={(f) => t(`lbMonitor.field.${f}`)}
      />
    </div>
  );
}

function MemberTraffic({ members, requests }: { members: LbMemberTraffic[]; requests: boolean }) {
  const { t } = useTranslation();
  const share = shares(members);
  const { rows, start, pager } = useRows("lb-member-traffic", members);
  return (
    <Section level={3} title={t("lbMonitor.members")}>
      {members.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("lbMonitor.noMembers")}</p>
      ) : (
        <Table aria-label={t("lbMonitor.members")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("lbMonitor.listener")}</TableHead>
              <TableHead>{t("lbMonitor.member")}</TableHead>
              <TableHead>{t("lbMonitor.share")}</TableHead>
              <TableHead>
                {t(requests ? "lbMonitor.requestsPerSec" : "lbMonitor.newPerSec")}
              </TableHead>
              <TableHead>{t("lbMonitor.open")}</TableHead>
              <TableHead>{t("lbMonitor.in")}</TableHead>
              <TableHead>{t("lbMonitor.out")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((m, i) => (
              <TableRow key={i} className="tabular-nums">
                <TableCell className="font-mono text-xs">
                  {m.listener}
                  {m.rule !== undefined && (
                    <span className="block font-sans text-muted-foreground">
                      {t("lbMonitor.rule", { n: m.rule })}
                    </span>
                  )}
                </TableCell>
                <TableCell>
                  {m.vm_name ? (
                    <Link to={`/vms/${encodeURIComponent(m.vm_name)}`} className="underline">
                      {m.vm_name}
                    </Link>
                  ) : (
                    <span className="text-muted-foreground">
                      {t(m.vm || !m.ip ? "lbMonitor.hiddenVm" : "lbMonitor.addressMember")}
                    </span>
                  )}
                  <span className="block font-mono text-xs text-muted-foreground">
                    {m.ip ? `${m.ip}:${m.port}` : `:${m.port}`}
                  </span>
                </TableCell>
                <TableCell>
                  <span className="flex items-center gap-2">
                    <span aria-hidden className="h-1.5 w-16 overflow-hidden rounded-full bg-muted">
                      <span
                        className="block h-full bg-primary"
                        style={{ width: `${share[start + i]! * 100}%` }}
                      />
                    </span>
                    {Math.round(share[start + i]! * 100)}%
                  </span>
                </TableCell>
                <TableCell>{+m.new.toFixed(1)}</TableCell>
                <TableCell>{+m.open.toFixed(1)}</TableCell>
                <TableCell>{formatValue(m.bytes_in, "bytesRate")}</TableCell>
                <TableCell>{formatValue(m.bytes_out, "bytesRate")}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      {pager}
    </Section>
  );
}
