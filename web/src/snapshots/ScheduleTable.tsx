import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { browserOffset, offsetName } from "@/backups/jobs";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { RowActions, useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { codeMessage } from "@/i18n/errors";
import { useNow } from "@/lib/useNow";
import { useSaveSchedule } from "@/snapshots/save";
import { nextRun, type SnapshotSchedule, whenText } from "@/snapshots/schedule";

/** 예약이 있는 VM 한 줄 */
interface Row {
  vm: Vm;
  schedule: SnapshotSchedule;
  /** 마지막 예약 스냅샷을 만든 때(유닉스 초) */
  last: number | null;
  count: number;
}

/** VM마다의 예약 스냅샷: 언제, 몇 개, 마지막과 다음 실행, 실패한 까닭 */
export function ScheduleTable({
  editable,
  onEdit,
}: {
  /** 예약을 바꿀 수 있는 VM id */
  editable: ReadonlySet<string>;
  /** 고른 VM들의 예약 서랍을 연다. */
  onEdit(ids: string[], opener: HTMLElement): void;
}) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const snapshots = useList("snapshot");
  const state = useTableState("snapshot-schedules");
  const save = useSaveSchedule();
  const opener = useOpener();
  const now = Math.floor(useNow(60_000) / 1000);
  const offset = browserOffset();
  const [removing, setRemoving] = useState<Vm[]>([]);
  const [open, setOpen] = useState(false);
  const rows = useMemo(() => {
    const taken = new Map<string, number[]>();
    for (const { spec, status } of snapshots.data ?? []) {
      if (spec.scheduled && status.created_at !== null) {
        taken.set(spec.vm, [...(taken.get(spec.vm) ?? []), status.created_at]);
      }
    }
    return (vms.data ?? []).flatMap((vm): Row[] => {
      const schedule = vm.spec.snapshot_schedule;
      const times = taken.get(vm.id) ?? [];
      return schedule
        ? [{ vm, schedule, last: times.length ? Math.max(...times) : null, count: times.length }]
        : [];
    });
  }, [vms.data, snapshots.data]);

  const remove = (targets: Vm[], el: HTMLElement) =>
    opener.from(el, () => {
      setRemoving(targets);
      setOpen(true);
    });
  const columns: Column<Row>[] = [
    {
      id: "name",
      header: t("snapshotPage.vm"),
      value: ({ vm }) => vm.name,
      className: "font-medium",
      cell: ({ vm }) => (
        <Link
          to={`/vms/${encodeURIComponent(vm.name)}?tab=snapshots`}
          className="underline-offset-4 hover:underline"
        >
          {vm.name}
        </Link>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: ({ vm }) => (vm.status.schedule_error ? 0 : 1),
      cell: ({ vm: { status } }) =>
        status.schedule_error ? (
          <StatusChip
            tone="danger"
            hint={codeMessage(
              t,
              status.schedule_error.code,
              status.schedule_error.message,
              "snapshots.scheduleError",
            )}
          >
            {t("snapshotPage.schedule.failed")}
          </StatusChip>
        ) : (
          <StatusChip tone="success">{t("snapshotPage.schedule.on")}</StatusChip>
        ),
    },
    {
      id: "schedule",
      header: t("backupJobs.scheduleIn", { zone: offsetName(offset) }),
      cell: ({ schedule }) => whenText(t, schedule, offset),
    },
    {
      id: "keep",
      header: t("vmForm.scheduleKeep"),
      numeric: true,
      priority: 2,
      value: ({ schedule }) => schedule.keep,
      cell: ({ schedule, count }) => `${count} / ${schedule.keep}`,
    },
    {
      id: "memory",
      header: t("snapshots.memory"),
      priority: 3,
      value: ({ schedule }) => (schedule.memory ? 1 : 0),
      cell: ({ schedule }) => t(schedule.memory ? "snapshots.memoryYes" : "snapshots.memoryNo"),
    },
    {
      id: "last",
      header: t("snapshotPage.schedule.last"),
      priority: 2,
      value: ({ last }) => last ?? 0,
      cell: ({ last }) => (last === null ? "—" : <Stamp time={new Date(last * 1000)} />),
    },
    {
      id: "next",
      header: t("backupJobs.nextRun"),
      priority: 2,
      value: ({ schedule, last }) => nextRun(schedule, last, now) ?? 0,
      cell: ({ schedule, last }) => {
        const next = nextRun(schedule, last, now);
        return next === null ? (
          t("snapshotPage.schedule.soon")
        ) : (
          <Stamp time={new Date(next * 1000)} />
        );
      },
    },
    ...(rows.some(({ vm }) => editable.has(vm.id))
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: ({ vm }: Row) =>
              editable.has(vm.id) && (
                <RowActions
                  name={vm.name}
                  primary={{
                    id: "edit",
                    label: t("table.edit"),
                    onSelect: (el) => onEdit([vm.id], el),
                  }}
                  items={[
                    {
                      id: "delete",
                      label: t("snapshotPage.schedule.delete"),
                      destructive: true,
                      onSelect: (el) => remove([vm], el),
                    },
                  ]}
                />
              ),
          },
        ]
      : []),
  ];

  return (
    <>
      <DataTable
        id="snapshot-schedules"
        label={t("snapshotPage.tab.schedules")}
        rows={rows}
        columns={columns}
        rowId={({ vm }) => vm.id}
        rowName={({ vm }) => vm.name}
        query={vms}
        state={state}
        search={({ vm }) => vm.name}
        searchLabel={t("snapshotPage.schedule.search")}
        defaultSort={{ id: "name", desc: false }}
        bulk={
          editable.size > 0
            ? (picked) => {
                const mine = picked.map(({ vm }) => vm).filter((vm) => editable.has(vm.id));
                return (
                  <>
                    <Button
                      size="sm"
                      disabled={mine.length === 0}
                      onClick={(e) =>
                        onEdit(
                          mine.map((vm) => vm.id),
                          e.currentTarget,
                        )
                      }
                    >
                      {t("table.edit")}
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={mine.length === 0}
                      onClick={(e) => remove(mine, e.currentTarget)}
                    >
                      {t("snapshotPage.schedule.delete")}
                    </Button>
                  </>
                );
              }
            : undefined
        }
        empty={t("snapshotPage.schedule.empty")}
        emptyState={
          <EmptyState
            title={t("snapshotPage.schedule.empty")}
            description={t("snapshotPage.schedule.emptyHint")}
          />
        }
      />
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        returnFocus={opener.ref}
        title={t("snapshotPage.schedule.deleteTitle", { count: removing.length })}
        description={t("snapshotPage.schedule.deleteHint", {
          names: removing.map((vm) => vm.name).join(", "),
        })}
        confirmLabel={t("snapshotPage.schedule.delete")}
        onConfirm={async () => {
          await save(removing, null);
          toast.success(t("snapshotPage.schedule.deleted", { count: removing.length }));
        }}
      />
    </>
  );
}
