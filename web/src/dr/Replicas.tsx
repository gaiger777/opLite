import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { InfoButton } from "@/components/InfoButton";
import { ListPending } from "@/components/ListPending";
import { useRows } from "@/components/Pager";
import { type RowAction, RowActions, useOpener } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import {
  drErrorText,
  localized,
  type RecoveryPlan,
  refreshDr,
  useReplicas,
  type VmReplica,
} from "@/dr/api";
import { formatDuration, REPLICA_TONE, replicaState } from "@/dr/model";
import { useNow } from "@/dr/parts";
import { formatBytes, formatTime } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

/** 복제 상태 칩. 정상이 아니면 까닭과 할 일을 풍선으로 */
function ReplicaChip({ replica }: { replica: VmReplica }) {
  const { t } = useTranslation();
  const state = replicaState(replica);
  return (
    <StatusChip
      tone={REPLICA_TONE[state]}
      busy={state === "seeding"}
      hint={state !== "ready" && stateHint(`dr.replica.${state}`)}
    >
      {t(`dr.replica.state.${state}`)}
    </StatusChip>
  );
}

/**
 * 계획의 연속 복제(계획 196): VM마다 상태와 까닭, 최신 복구 지점의 나이, 마지막 동기화, 동작(지금 동기화·일시 중지·재개). 장애 조치한
 * 복제를 다시 돌리려면 되살린 VM을 지우므로 VM 이름을 쳐야 한다.
 */
export function Replicas({ plan, operate }: { plan: RecoveryPlan; operate: boolean }) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const replicas = useReplicas(plan.id);
  const nodes = useList("node");
  const vms = useList("vm");
  const now = useNow(true);
  const opener = useOpener();
  const [points, setPoints] = useState<string | null>(null);
  const [overwrite, setOverwrite] = useState<VmReplica | null>(null);
  const time = (secs: number) => formatTime(new Date(secs * 1000), i18n.language);
  const recovered = (r: VmReplica) =>
    vms.data?.find((vm) => vm.id === r.status.failover?.vm && replicaState(r) === "recovered");

  const shown = replicas.data?.find((r) => r.id === points);
  const list = useRows("dr-replicas", replicas.data ?? []);
  const pointList = useRows("dr-replica-points", [...(shown?.status.points ?? [])].reverse());

  if (!replicas.data) {
    return <ListPending error={replicas.error} />;
  }
  if (replicas.data.length === 0 && !plan.spec.replication) {
    return null;
  }

  async function act(r: VmReplica, action: "sync" | "pause" | "resume", over = false) {
    const params = { path: { key: r.id } };
    try {
      await call(
        action === "resume"
          ? api.POST("/dr-replicas/{key}/actions/resume", {
              params: { ...params, query: over ? { overwrite: true } : {} },
            })
          : api.POST(`/dr-replicas/{key}/actions/${action}`, { params }),
      );
      toast.success(t(`dr.replica.done.${action}`, { vm: r.spec.vm }));
    } finally {
      await refreshDr(queryClient);
    }
  }

  const rowActions = (r: VmReplica): RowAction[] => {
    const run = (action: "sync" | "pause" | "resume") => ({
      id: action,
      label: t(`dr.replica.action.${action}`),
      onSelect: (el: HTMLElement) => {
        if (action === "resume" && recovered(r)) {
          opener.from(el, () => setOverwrite(r));
          return;
        }
        act(r, action).catch((err: unknown) => toast.error(drErrorText(t, err)));
      },
    });
    return r.spec.paused ? [run("resume")] : [run("sync"), run("pause")];
  };

  const old = overwrite && recovered(overwrite);
  return (
    <section aria-labelledby="dr-replication" className="flex flex-col gap-2">
      <h2 id="dr-replication" className="flex items-center gap-1 text-base font-semibold">
        {t("dr.replication.title")}
        <InfoButton topic="dr.replication" label={t("dr.replication.title")} />
      </h2>
      {replicas.data.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("dr.replica.none")}</p>
      ) : (
        <div className="overflow-x-auto">
          <Table aria-labelledby="dr-replication">
            <TableHeader>
              <TableRow>
                <TableHead>{t("dr.report.vm")}</TableHead>
                <TableHead>{t("common.state")}</TableHead>
                <TableHead>{t("dr.replica.newest")}</TableHead>
                <TableHead>{t("dr.replica.points")}</TableHead>
                <TableHead>{t("dr.replica.lastSync")}</TableHead>
                <TableHead>{t("common.node")}</TableHead>
                {operate && (
                  <TableHead>
                    <span className="sr-only">{t("vms.actions")}</span>
                  </TableHead>
                )}
              </TableRow>
            </TableHeader>
            <TableBody>
              {list.rows.map((r) => {
                const list = r.status.points ?? [];
                const newest = list.at(-1);
                const note = r.status.error ?? r.status.warning;
                return (
                  <TableRow key={r.id}>
                    <TableCell className="font-medium">{r.spec.vm}</TableCell>
                    <TableCell>
                      <ReplicaChip replica={r} />
                      {note && (
                        <p className="max-w-md pt-1 text-xs break-words whitespace-normal text-muted-foreground">
                          {note}
                        </p>
                      )}
                    </TableCell>
                    <TableCell className="tabular-nums">
                      {newest
                        ? t("dr.replica.ago", { time: formatDuration(now - newest.at) })
                        : "—"}
                    </TableCell>
                    <TableCell>
                      {list.length > 0 ? (
                        <Button
                          variant="link"
                          size="sm"
                          className="h-auto p-0 tabular-nums"
                          onClick={() => setPoints(r.id)}
                        >
                          {t("dr.replica.count", { count: list.length })}
                        </Button>
                      ) : (
                        "—"
                      )}
                    </TableCell>
                    <TableCell className="tabular-nums">
                      {r.status.last_secs !== undefined && r.status.last_bytes !== undefined
                        ? t("dr.replica.took", {
                            time: formatDuration(r.status.last_secs),
                            size: formatBytes(r.status.last_bytes),
                          })
                        : "—"}
                    </TableCell>
                    <TableCell>
                      {nodes.data?.find((n) => n.id === r.spec.node)?.name ?? "—"}
                    </TableCell>
                    {operate && (
                      <TableCell>
                        <RowActions name={r.spec.vm} items={rowActions(r)} />
                      </TableCell>
                    )}
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        </div>
      )}
      {list.pager}
      <Dialog open={!!shown} onOpenChange={(open) => !open && setPoints(null)}>
        <DialogContent size="lg">
          <DialogHeader>
            <DialogTitle>{t("dr.replica.pointsOf", { vm: shown?.spec.vm })}</DialogTitle>
            <DialogDescription>{t("dr.replica.pointsHint")}</DialogDescription>
          </DialogHeader>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{t("dr.report.pointAt")}</TableHead>
                <TableHead>{t("dr.replica.consistency")}</TableHead>
                <TableHead>{t("dr.replica.changed")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {pointList.rows.map((p) => (
                <TableRow key={p.id}>
                  <TableCell className="tabular-nums">{time(p.at)}</TableCell>
                  <TableCell>{t(`dr.replica.level.${p.consistency ?? "stopped"}`)}</TableCell>
                  <TableCell className="tabular-nums">
                    {formatBytes(p.changed_bytes)}
                    {p.suspicious && (
                      <StatusChip
                        tone="warning"
                        className="ml-2"
                        hint={stateHint("dr.replica.suspicious")}
                      >
                        {t("dr.replica.suspicious")}
                      </StatusChip>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
          {pointList.pager}
        </DialogContent>
      </Dialog>
      <ConfirmDialog
        open={!!old}
        onOpenChange={(open) => !open && setOverwrite(null)}
        returnFocus={opener.ref}
        title={t("dr.replica.overwriteTitle", { vm: overwrite?.spec.vm })}
        description={t("dr.replica.overwriteDescription", { source: plan.spec.source })}
        impact={old ? [t("dr.replica.overwriteImpact", { vm: old.name })] : []}
        confirmLabel={t("dr.replica.overwriteConfirm")}
        typeToConfirm={old?.name}
        onConfirm={async () => {
          try {
            await act(overwrite!, "resume", true);
          } catch (err) {
            throw localized(t, err);
          }
        }}
      />
    </section>
  );
}
