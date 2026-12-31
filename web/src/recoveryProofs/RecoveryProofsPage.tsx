// 보호 › 백업 › 정기 복구 테스트(계획 202): 클러스터가 정한 시각마다 백업을 격리된 네트워크에서 켜 보고 서명한 보고서를 남기는 일정.
import { useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { browserOffset, offsetName, shiftSchedule } from "@/backups/jobs";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { RowActions, useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { useClusterFeature } from "@/flows/feature";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam, useOpenParam } from "@/lib/createParam";
import { ProofForm } from "@/recoveryProofs/ProofForm";
import { ProofSheet } from "@/recoveryProofs/ProofSheet";
import {
  PROOFS_KEY,
  RECOVERY_PROOF,
  type RecoveryProof,
  runProgress,
  useCoverage,
  useProofs,
} from "@/recoveryProofs/proofs";

/** "38 / 42" + 기한이 지난 수 */
function CoverageCell({ proof }: { proof: RecoveryProof }) {
  const { t } = useTranslation();
  const { data } = useCoverage(proof.id);
  if (!data) {
    return "—";
  }
  return (
    <span className="flex items-center gap-2 whitespace-nowrap tabular-nums">
      {data.proven} / {data.vms.length}
      {data.overdue > 0 && (
        <StatusChip tone="warning" hint={t("recoveryProofs.hint.overdue")}>
          {t("recoveryProofs.overdueCount", { count: data.overdue })}
        </StatusChip>
      )}
    </span>
  );
}

export function RecoveryProofsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const proofs = useProofs(perms.reads("recovery-proof"));
  const feature = useClusterFeature(RECOVERY_PROOF);
  const write = perms.can("write", "recovery-proof") && feature !== "no";
  const [editing, setEditing] = useState<{ proof?: RecoveryProof }>();
  const [openId, setOpenId] = useState<string>();
  const [deleting, setDeleting] = useState<RecoveryProof>();
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useOpener();
  const state = useTableState("recovery-proofs");
  useCreateParam(() => setEditing({}), write, proofs.isSuccess);
  useOpenParam(setOpenId);
  const rows = proofs.data ?? [];
  const opened = rows.find((p) => p.id === openId);
  const offset = browserOffset();
  const refresh = () => queryClient.invalidateQueries({ queryKey: PROOFS_KEY });

  async function act(what: () => Promise<unknown>, done: string) {
    try {
      await what();
      toast.success(done);
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
    await refresh();
  }
  const run = (p: RecoveryProof, vms: string[]) =>
    act(
      () =>
        call(
          api.POST("/recovery-proofs/{key}/actions/run", {
            params: { path: { key: p.id } },
            body: { vms },
          }),
        ),
      t("recoveryProofs.started", { name: p.name }),
    );
  const setEnabled = (p: RecoveryProof, enabled: boolean) =>
    act(
      () =>
        call(
          api.PUT("/recovery-proofs/{key}", {
            params: { path: { key: p.id }, header: { "If-Match": p.revision } },
            body: { spec: { ...p.spec, enabled }, labels: p.labels },
          }),
        ),
      t(enabled ? "recoveryProofs.turnedOn" : "recoveryProofs.turnedOff", { name: p.name }),
    );

  const columns: Column<RecoveryProof>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (p) => p.name,
      className: "font-medium",
      cell: (p) => (
        <button
          type="button"
          className="text-left underline-offset-4 hover:underline"
          aria-label={t("recoveryProofs.openNamed", { name: p.name })}
          onClick={(e) => opener.from(e.currentTarget, () => setOpenId(p.id))}
        >
          {p.name}
        </button>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (p) => (p.status.run ? 0 : p.spec.enabled ? 1 : 2),
      cell: (p) => {
        if (p.status.run) {
          const { done, total } = runProgress(p.status.run);
          return (
            <StatusChip tone="info" busy>
              {t("recoveryProofs.state.running", { done, total })}
            </StatusChip>
          );
        }
        return p.spec.enabled ? (
          <StatusChip tone="success">{t("recoveryProofs.state.on")}</StatusChip>
        ) : (
          <StatusChip tone="neutral" hint={t("recoveryProofs.hint.off")}>
            {t("recoveryProofs.state.off")}
          </StatusChip>
        );
      },
    },
    {
      id: "coverage",
      header: t("recoveryProofs.col.coverage"),
      cell: (p) => <CoverageCell proof={p} />,
    },
    {
      id: "schedule",
      header: t("backupJobs.scheduleIn", { zone: offsetName(offset) }),
      priority: 2,
      cell: (p) => {
        const { at, days } = shiftSchedule(p.spec.schedule.at, p.spec.schedule.days ?? [], offset);
        const on = days.map((d) => t(`backupJobs.day.${d}`)).join(", ");
        return `${on || t("backupJobs.everyDay")} ${at}`;
      },
    },
    {
      id: "next",
      header: t("backupJobs.nextRun"),
      priority: 2,
      value: (p) => p.status.next_run ?? 0,
      cell: (p) =>
        p.spec.enabled && p.status.next_run !== undefined ? (
          <Stamp time={new Date(p.status.next_run * 1000)} />
        ) : (
          "—"
        ),
    },
    {
      id: "reports",
      header: t("recoveryProofs.report.tab"),
      numeric: true,
      priority: 3,
      value: (p) => p.status.runs,
      cell: (p) => p.status.runs,
    },
    ...(write
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (p: RecoveryProof) => (
              <RowActions
                name={p.name}
                primary={{
                  id: "run",
                  label: t("recoveryProofs.runNow"),
                  reason: p.status.run
                    ? t("recoveryProofs.runningReason")
                    : !p.spec.enabled
                      ? t("recoveryProofs.offReason")
                      : null,
                  onSelect: () => void run(p, []),
                }}
                items={[
                  {
                    id: "edit",
                    label: t("table.edit"),
                    onSelect: (el) => opener.from(el, () => setEditing({ proof: p })),
                  },
                  {
                    id: "toggle",
                    label: t(p.spec.enabled ? "recoveryProofs.turnOff" : "recoveryProofs.turnOn"),
                    onSelect: () => void setEnabled(p, !p.spec.enabled),
                  },
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: (el) =>
                      opener.from(el, () => {
                        setDeleting(p);
                        setDeleteOpen(true);
                      }),
                  },
                ]}
              />
            ),
          } satisfies Column<RecoveryProof>,
        ]
      : []),
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="recovery-proofs-title"
        nav="/recovery-proofs"
        intro={t("help.recoveryProofs.intro")}
        actions={
          write && (
            <Button
              disabled={!proofs.isSuccess}
              onClick={(e) => opener.from(e.currentTarget, () => setEditing({}))}
            >
              <Plus />
              {t("recoveryProofs.add")}
            </Button>
          )
        }
      />
      {feature === "no" && (
        <p
          role="status"
          className="rounded-md border border-warning bg-warning-soft px-3 py-2 text-sm"
        >
          {t("recoveryProofs.oldNodes")}
        </p>
      )}
      <DataTable
        id="recovery-proofs"
        labelledBy="recovery-proofs-title"
        rows={rows}
        columns={columns}
        rowId={(p) => p.id}
        rowName={(p) => p.name}
        query={proofs}
        state={state}
        search={(p) => p.name}
        empty={t("recoveryProofs.empty")}
        emptyState={
          <EmptyState
            title={t("recoveryProofs.empty")}
            description={t("recoveryProofs.emptyHint")}
            help="recoveryProofs.page"
          />
        }
      />
      {editing && (
        <ProofForm
          proof={editing.proof}
          taken={rows.map((p) => p.name)}
          returnFocus={opener.ref}
          onClose={() => setEditing(undefined)}
        />
      )}
      {opened && (
        <ProofSheet
          proof={opened}
          write={write}
          onRun={(vms) => run(opened, vms)}
          onClose={() => {
            setOpenId(undefined);
            opener.back();
          }}
        />
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("recoveryProofs.deleteTitle", { name: deleting?.name })}
        description={t("recoveryProofs.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const { id, name } = deleting!;
          await call(api.DELETE("/recovery-proofs/{key}", { params: { path: { key: id } } }));
          await refresh();
          toast.success(t("recoveryProofs.deleted", { name }));
        }}
      />
    </div>
  );
}
