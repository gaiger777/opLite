import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import type { LoadBalancer } from "@/lb/lb";
import { proxyProblem } from "@/lb/proxy/proxy";
import { formatStamp } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

/** 프록시의 상태와 프록시 VM들(서랍). 바꾸기는 작성기의 "나누는 방식" 칸에서 한다. */
export function ProxySection({ lb }: { lb: LoadBalancer }) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const nodes = useList("node");
  const cfg = lb.spec.proxy;
  const state = lb.status.proxy;
  const mode = !cfg ? "stopping" : state?.serving ? "serving" : "starting";
  const at = (secs: number) => new Date(secs * 1000);
  return (
    <Section title={t("lbProxy.proxy")}>
      <div className="flex flex-col gap-4">
        <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
          <dt className="text-muted-foreground">{t("lbProxy.state")}</dt>
          <dd className="flex flex-col items-start gap-1">
            <StatusChip
              tone={mode === "serving" ? "success" : "neutral"}
              hint={mode === "stopping" && stateHint("lb.proxyStopping")}
            >
              {t(`lbProxy.${mode}`)}
            </StatusChip>
            {mode === "starting" && (
              <p className="text-xs text-muted-foreground">{t("lbProxy.startingHint")}</p>
            )}
          </dd>
          {cfg && (
            <>
              <dt className="text-muted-foreground">{t("lbProxy.size")}</dt>
              <dd>
                {t("lbProxy.summary", {
                  n: cfg.count,
                  vcpus: cfg.vcpus,
                  memory: cfg.memory_mib,
                })}
              </dd>
            </>
          )}
        </dl>
        {state?.last_error && (
          <p role="status" className="text-sm text-warning-fg">
            {state.failures > 0
              ? t("lbProxy.retry", {
                  time: formatStamp(at(state.retry_at)),
                  error: proxyProblem(t, state.last_error),
                })
              : t("lbProxy.lastError", { error: proxyProblem(t, state.last_error) })}
          </p>
        )}
        {(state?.vms ?? []).length > 0 && (
          <Table aria-label={t("lbProxy.vms")}>
            <TableHeader>
              <TableRow>
                <TableHead>{t("lbProxy.name")}</TableHead>
                <TableHead>{t("lbProxy.node")}</TableHead>
                <TableHead>{t("lbProxy.state")}</TableHead>
                <TableHead>{t("lbProxy.since")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {state!.vms.map((p) => {
                const vm = vms.data?.find((v) => v.id === p.vm);
                const node = nodes.data?.find((n) => n.id === vm?.status.node);
                const error = vm?.status.proxy?.error;
                return (
                  <TableRow key={p.vm}>
                    <TableCell>
                      {vm ? (
                        <Link to={`/vms/${encodeURIComponent(vm.name)}`} className="underline">
                          {vm.name}
                        </Link>
                      ) : (
                        <span className="text-muted-foreground">{t("lbProxy.notYet")}</span>
                      )}
                    </TableCell>
                    <TableCell>{node?.name ?? "—"}</TableCell>
                    <TableCell className="whitespace-normal">
                      <StatusChip tone={p.phase === "in-service" ? "success" : "neutral"}>
                        {t(`lbProxy.phase.${p.phase}`)}
                      </StatusChip>
                      {error && <p className="mt-1 text-xs text-warning-fg">{error}</p>}
                    </TableCell>
                    <TableCell>
                      <Stamp time={at(p.since)} />
                    </TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        )}
      </div>
    </Section>
  );
}
