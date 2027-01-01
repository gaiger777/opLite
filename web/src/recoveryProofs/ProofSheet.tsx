import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useZoned } from "@/backups/BackupGuard";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { RowActions, useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { formatDuration } from "@/dr/model";
import {
  type CoveredVm,
  type RecoveryProof,
  type ReportSummary,
  RESULT_TONE,
  runProgress,
  useCoverage,
  useReports,
} from "@/recoveryProofs/proofs";
import { ReportDialog } from "@/recoveryProofs/ReportDialog";

const stamp = (secs: number | undefined) =>
  secs === undefined ? "—" : <Stamp time={new Date(secs * 1000)} />;

/** VM 하나의 상태 칩: 마지막 결과와, 기한이 지났으면 그것도. 까닭과 할 일은 칩의 설명에 */
function VmState({ vm }: { vm: CoveredVm }) {
  const { t } = useTranslation();
  const result = vm.last?.result;
  return (
    <span className="flex flex-wrap items-center gap-1.5">
      <StatusChip
        tone={result ? RESULT_TONE[result] : "neutral"}
        hint={result !== "proven" && t(`recoveryProofs.hint.${result ?? "waiting"}`)}
      >
        {t(`recoveryProofs.result.${result ?? "waiting"}`)}
      </StatusChip>
      {vm.overdue && (
        <StatusChip tone="warning" hint={t("recoveryProofs.hint.overdue")}>
          {t("recoveryProofs.overdue")}
        </StatusChip>
      )}
    </span>
  );
}

/** 일정 하나(계획 202): 지금 회차의 진행, VM마다의 마지막 결과, 서명한 보고서 */
export function ProofSheet({
  proof,
  write,
  onRun,
  onClose,
}: {
  proof: RecoveryProof;
  write: boolean;
  onRun(vms: string[]): Promise<void>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const time = useZoned();
  const coverage = useCoverage(proof.id);
  const reports = useReports(proof.id);
  const [shown, setShown] = useState<number>();
  const opener = useOpener();
  const run = proof.status.run;
  const progress = run && runProgress(run);
  const blocked = run
    ? t("recoveryProofs.runningReason")
    : !proof.spec.enabled
      ? t("recoveryProofs.offReason")
      : null;

  const vmColumns: Column<CoveredVm>[] = [
    {
      id: "vm",
      header: t("recoveryProofs.col.vm"),
      value: (v) => v.name,
      className: "font-medium",
      cell: (v) => (
        <Link to={`/vms/${v.vm}`} className="underline-offset-4 hover:underline">
          {v.name}
        </Link>
      ),
    },
    {
      id: "result",
      header: t("recoveryProofs.col.result"),
      value: (v) => (v.overdue ? 0 : 1),
      className: "whitespace-normal [overflow-wrap:anywhere]",
      cell: (v) => (
        <span className="flex flex-col gap-1">
          <VmState vm={v} />
          {v.last && v.last.result !== "proven" && (
            <span className="text-xs text-muted-foreground">{v.last.detail}</span>
          )}
        </span>
      ),
    },
    {
      id: "proven",
      header: t("recoveryProofs.col.proven"),
      value: (v) => v.proven?.at ?? 0,
      cell: (v) =>
        v.proven ? (
          <span className="flex flex-col">
            {stamp(v.proven.at)}
            <span className="text-xs text-muted-foreground tabular-nums">
              {t(`recoveryProofs.level.${v.proven.level}`)} · {formatDuration(v.proven.secs)}
              {v.last?.slow && ` (${t("recoveryProofs.slow")})`}
            </span>
          </span>
        ) : (
          "—"
        ),
    },
    {
      id: "point",
      header: t("recoveryProofs.col.point"),
      priority: 2,
      value: (v) => v.proven?.point_at ?? 0,
      cell: (v) => stamp(v.proven?.point_at),
    },
    ...(write
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (v: CoveredVm) => (
              <RowActions
                name={v.name}
                primary={{
                  id: "run",
                  label: t("recoveryProofs.runNow"),
                  reason: blocked,
                  onSelect: () => void onRun([v.vm]),
                }}
              />
            ),
          } satisfies Column<CoveredVm>,
        ]
      : []),
  ];
  const reportColumns: Column<ReportSummary>[] = [
    {
      id: "number",
      header: t("recoveryProofs.report.number"),
      value: (r) => r.number,
      className: "font-medium",
      cell: (r) => (
        <button
          type="button"
          className="underline-offset-4 hover:underline"
          aria-label={t("recoveryProofs.report.openNamed", { number: r.number })}
          onClick={(e) => opener.from(e.currentTarget, () => setShown(r.number))}
        >
          #{r.number}
        </button>
      ),
    },
    {
      id: "finished",
      header: t("recoveryProofs.report.finished"),
      value: (r) => r.finished_at,
      cell: (r) => stamp(r.finished_at),
    },
    ...(["proven", "failed", "no_point", "skipped"] as const).map((k): Column<ReportSummary> => ({
      id: k,
      header: t(`recoveryProofs.result.${k === "no_point" ? "no-point" : k}`),
      numeric: true,
      value: (r) => r[k],
      cell: (r) => r[k],
    })),
  ];

  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="gap-0 overflow-y-auto">
        <SheetHeader>
          <SheetTitle className="text-lg">{proof.name}</SheetTitle>
          <SheetDescription>
            {coverage.data
              ? t("recoveryProofs.summary", {
                  proven: coverage.data.proven,
                  all: coverage.data.vms.length,
                  overdue: coverage.data.overdue,
                  days: proof.spec.max_age_days,
                })
              : t("common.loading")}
          </SheetDescription>
        </SheetHeader>
        <div className="flex flex-col gap-3 px-4 pb-4 text-sm">
          {progress && (
            <p role="status" className="rounded-md border border-info bg-info-soft px-3 py-2">
              {t("recoveryProofs.progress", {
                number: run.number,
                done: progress.done,
                total: progress.total,
                vm: progress.current ?? "—",
              })}
            </p>
          )}
          {!progress && proof.spec.enabled && proof.status.next_run !== undefined && (
            <p className="text-muted-foreground">
              {t("recoveryProofs.nextAt", { time: time(proof.status.next_run) })}
            </p>
          )}
          {(coverage.data?.missing.length ?? 0) > 0 && (
            <p role="status" className="text-warning-fg">
              {t("recoveryProofs.missing", { names: coverage.data!.missing.join(", ") })}
            </p>
          )}
          <Tabs defaultValue="vms">
            <TabsList>
              <TabsTrigger value="vms">{t("recoveryProofs.vms")}</TabsTrigger>
              <TabsTrigger value="reports">{t("recoveryProofs.report.tab")}</TabsTrigger>
            </TabsList>
            <TabsContent value="vms">
              <DataTable
                id="recovery-proof-vms"
                pageSize={10}
                label={t("recoveryProofs.vms")}
                rows={coverage.data?.vms ?? []}
                columns={vmColumns}
                rowId={(v) => v.vm}
                rowName={(v) => v.name}
                query={coverage}
                search={(v) => v.name}
                empty={t("recoveryProofs.noVms")}
              />
            </TabsContent>
            <TabsContent value="reports" className="flex flex-col gap-3">
              <p className="text-muted-foreground">{t("recoveryProofs.report.hint")}</p>
              <code className="w-fit max-w-full rounded-md bg-muted px-2 py-1 font-mono text-xs break-all">
                orbivisorctl recovery-proof verify {proof.name}-*.json
              </code>
              <DataTable
                id="recovery-proof-reports"
                pageSize={10}
                label={t("recoveryProofs.report.tab")}
                rows={reports.data ?? []}
                columns={reportColumns}
                rowId={(r) => String(r.number)}
                rowName={(r) => `#${r.number}`}
                query={reports}
                empty={t("recoveryProofs.report.empty")}
              />
            </TabsContent>
          </Tabs>
        </div>
        {shown !== undefined && (
          <ReportDialog
            proof={proof}
            number={shown}
            returnFocus={opener.ref}
            onClose={() => setShown(undefined)}
          />
        )}
      </SheetContent>
    </Sheet>
  );
}
