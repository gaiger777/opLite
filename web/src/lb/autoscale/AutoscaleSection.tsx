import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { useRows } from "@/components/Pager";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { eventText } from "@/lb/autoscale/autoscale";
import { AutoscaleDialog } from "@/lb/autoscale/AutoscaleDialog";
import { type LoadBalancer, refreshLbs } from "@/lb/lb";
import { formatStamp } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

const PHASE_TONE: Record<string, StatusTone> = {
  "in-service": "success",
  held: "warning",
};
/** 서버의 판단과 같은 창(60초)과 다시 읽는 주기 */
const SAMPLES = 12;
const REFRESH_MS = 10_000;

/** 멤버 VM들의 지금 평균 CPU(%) — 서버의 판단처럼 최근 60초 */
function useAverageCpu(lb: LoadBalancer) {
  const api = useApi();
  const vms = [...new Set(lb.members.flatMap((m) => (m.vm ? [m.vm] : [])))].sort();
  const read = useQuery({
    queryKey: ["lb-autoscale-cpu", lb.id, vms],
    queryFn: () =>
      call(api.GET("/metrics/vms", { params: { query: { vms: vms.join(","), limit: 100 } } })),
    enabled: vms.length > 0,
    refetchInterval: REFRESH_MS,
  });
  const averages = (read.data?.vms ?? []).flatMap((v) => {
    const cpu = v.samples.slice(-SAMPLES).flatMap((s) => (s.cpu == null ? [] : [s.cpu]));
    return cpu.length > 0 ? [cpu.reduce((a, b) => a + b, 0) / cpu.length] : [];
  });
  return averages.length > 0 ? averages.reduce((a, b) => a + b, 0) / averages.length : undefined;
}

/** 부하 분산기 서랍의 "자동 확장" 칸(계획 156): 조건과 지금 평균, 복제 VM, 최근 일, 설정·끄기 */
export function AutoscaleSection({ lb, writes }: { lb: LoadBalancer; writes: boolean }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const [editing, setEditing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const opener = useOpener();
  const cfg = lb.spec.autoscale;
  const clones = lb.status.autoscale?.clones ?? [];
  return (
    <Section
      title={t("lbAutoscale.title")}
      description={t("lbAutoscale.intro")}
      actions={
        writes && (
          <>
            {cfg && (
              <Button
                variant="outline"
                size="sm"
                onClick={(e) => opener.from(e.currentTarget, () => setRemoving(true))}
              >
                {t("lbAutoscale.remove")}
              </Button>
            )}
            <Button
              variant="outline"
              size="sm"
              onClick={(e) => opener.from(e.currentTarget, () => setEditing(true))}
            >
              {t(cfg ? "lbAutoscale.settings" : "lbAutoscale.turnOn")}
            </Button>
          </>
        )
      }
    >
      {cfg && <AutoscaleState lb={lb} />}
      {editing && (
        <AutoscaleDialog lb={lb} returnFocus={opener.ref} onClose={() => setEditing(false)} />
      )}
      <ConfirmDialog
        open={removing}
        onOpenChange={setRemoving}
        returnFocus={opener.ref}
        title={t("lbAutoscale.removeTitle", { name: lb.name })}
        description={t("lbAutoscale.removeDescription", { n: clones.length })}
        confirmLabel={t("lbAutoscale.remove")}
        onConfirm={async () => {
          await call(
            api.PATCH("/load-balancers/{key}", {
              params: { path: { key: lb.id } },
              body: { autoscale: null },
            }),
          );
          await refreshLbs(queryClient);
          toast.success(t("lbAutoscale.removed", { name: lb.name }));
        }}
      />
    </Section>
  );
}

function AutoscaleState({ lb }: { lb: LoadBalancer }) {
  const { t } = useTranslation();
  const cpu = useAverageCpu(lb);
  const cfg = lb.spec.autoscale!;
  const state = lb.status.autoscale;
  const clones = state?.clones ?? [];
  const events = [...(state?.events ?? [])].reverse();
  const source = lb.members.find((m) => m.vm === cfg.source)?.vm_name;
  const { cpu_percent, memory_percent, minutes } = cfg.scale_out!;
  const metrics = [
    ...(cpu_percent === undefined ? [] : [t("lbAutoscale.cpuAt", { n: cpu_percent })]),
    ...(memory_percent === undefined ? [] : [t("lbAutoscale.memoryAt", { n: memory_percent })]),
  ].join(t("lbAutoscale.or"));
  const at = (secs: number) => new Date(secs * 1000);
  const { rows, pager } = useRows("autoscale-clones", clones);
  return (
    <div className="flex flex-col gap-4">
      <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
        <dt className="text-muted-foreground">{t("lbAutoscale.state")}</dt>
        <dd>
          <StatusChip
            tone={cfg.enabled ? "success" : "neutral"}
            hint={!cfg.enabled && stateHint("lb.autoscalePaused")}
          >
            {t(cfg.enabled ? "lbAutoscale.on" : "lbAutoscale.paused")}
          </StatusChip>
        </dd>
        <dt className="text-muted-foreground">{t("lbAutoscale.source")}</dt>
        <dd>
          {source ? (
            <Link to={`/vms/${encodeURIComponent(source)}`} className="underline">
              {source}
            </Link>
          ) : (
            t("lbAutoscale.hiddenVm")
          )}
        </dd>
        <dt className="text-muted-foreground">{t("lbAutoscale.count")}</dt>
        <dd>{t("lbAutoscale.countValue", { n: clones.length, max: cfg.max_clones })}</dd>
        <dt className="text-muted-foreground">{t("lbAutoscale.rule")}</dt>
        <dd>
          <p>{t("lbAutoscale.outRule", { metrics, minutes })}</p>
          <p>
            {t("lbAutoscale.inRule", {
              percent: cfg.scale_in!.percent,
              minutes: cfg.scale_in!.minutes,
            })}
          </p>
        </dd>
        <dt className="text-muted-foreground">{t("lbAutoscale.now")}</dt>
        <dd className="tabular-nums">{cpu === undefined ? "—" : `${Math.round(cpu)}%`}</dd>
      </dl>
      {state?.last_error && (
        <p role="status" className="text-sm text-warning-fg">
          {state.failures > 0
            ? t("lbAutoscale.retry", {
                time: formatStamp(at(state.retry_at)),
                error: state.last_error,
              })
            : t("lbAutoscale.lastError", { error: state.last_error })}
        </p>
      )}
      {clones.length > 0 && (
        <Table aria-label={t("lbAutoscale.clones")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("lbAutoscale.name")}</TableHead>
              <TableHead>{t("lbAutoscale.state")}</TableHead>
              <TableHead>{t("lbAutoscale.since")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((c) => (
              <TableRow key={c.name}>
                <TableCell>
                  {c.vm ? (
                    <Link to={`/vms/${encodeURIComponent(c.name)}`} className="underline">
                      {c.name}
                    </Link>
                  ) : (
                    c.name
                  )}
                </TableCell>
                <TableCell className="whitespace-normal">
                  <StatusChip tone={PHASE_TONE[c.phase] ?? "neutral"}>
                    {t(`lbAutoscale.phase.${c.phase}`)}
                  </StatusChip>
                  {c.reason && (
                    <p className="mt-1 text-xs text-warning-fg">
                      {t("lbAutoscale.heldHint", { reason: c.reason })}
                    </p>
                  )}
                </TableCell>
                <TableCell>
                  <Stamp time={at(c.since)} />
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      {pager}
      {events.length > 0 && (
        <Section level={3} title={t("lbAutoscale.events")}>
          <ul className="flex flex-col gap-1 text-sm">
            {events.map((e, i) => (
              <li key={i} className="flex flex-wrap gap-x-3">
                <Stamp time={at(e.at)} className="text-muted-foreground" />
                <span>{eventText(t, e)}</span>
              </li>
            ))}
          </ul>
        </Section>
      )}
    </div>
  );
}
