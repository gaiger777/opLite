import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Snapshot, Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { ConsistencyBadge } from "@/components/ConsistencyBadge";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { RowActions, useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { Badge } from "@/components/ui/badge";
import { formatBytes } from "@/lib/format";
import { isBusy } from "@/vms/actions";
import { SnapshotConfirm } from "@/vms/SnapshotConfirm";
import { zfsNotLatest } from "@/vms/snapshots";

/** 스냅샷과 그 VM(볼 수 없는 VM이면 없음) */
interface Row {
  snapshot: Snapshot;
  vm: Vm | undefined;
}

/** 볼 수 있는 모든 VM의 스냅샷. 새것이 위다. */
export function SnapshotTable() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const snapshots = useList("snapshot");
  const vms = useList("vm");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const state = useTableState("snapshots", ["by"]);
  const opener = useOpener();
  const [confirm, setConfirm] = useState<(Row & { vm: Vm; action: "revert" | "delete" }) | null>(
    null,
  );
  const [open, setOpen] = useState(false);
  const rows = useMemo(() => {
    const byId = new Map(vms.data?.map((vm) => [vm.id, vm]));
    return (snapshots.data ?? []).map((snapshot): Row => ({
      snapshot,
      vm: byId.get(snapshot.spec.vm),
    }));
  }, [snapshots.data, vms.data]);
  const operates = ({ vm }: Row): boolean =>
    vm !== undefined && perms.has("vm.snapshot", objectTarget("vm", vm));

  const actions = (row: Row) => {
    const { snapshot, vm } = row;
    if (!vm || !operates(row)) {
      return null;
    }
    const ask = (action: "revert" | "delete") => (el: HTMLElement) =>
      opener.from(el, () => {
        setConfirm({ snapshot, vm, action });
        setOpen(true);
      });
    const blocked = isBusy(vm)
      ? t("snapshots.busy")
      : snapshot.status.phase !== "ready"
        ? t("snapshots.pending")
        : null;
    const mine = () => rows.filter((r) => r.vm === vm).map((r) => r.snapshot);
    const latest =
      volumes.data && pools.data && zfsNotLatest(snapshot, mine(), volumes.data, pools.data)
        ? t("snapshots.zfsLatest")
        : null;
    return (
      <RowActions
        name={snapshot.spec.name}
        primary={{
          id: "revert",
          label: t("snapshots.revert"),
          reason: blocked ?? latest,
          onSelect: ask("revert"),
        }}
        items={[
          {
            id: "delete",
            label: t("common.delete"),
            destructive: true,
            reason: blocked,
            onSelect: ask("delete"),
          },
        ]}
      />
    );
  };

  const columns: Column<Row>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: ({ snapshot }) => snapshot.spec.name,
      className: "font-medium",
      cell: ({ snapshot, vm }) => (
        <span className="flex flex-wrap items-center gap-1">
          {snapshot.spec.name}
          {snapshot.spec.scheduled && <Badge variant="outline">{t("snapshots.scheduled")}</Badge>}
          {vm?.status.snapshot === snapshot.id && <Badge>{t("snapshots.current")}</Badge>}
        </span>
      ),
    },
    {
      id: "vm",
      header: t("snapshotPage.vm"),
      value: ({ vm }) => vm?.name ?? "",
      cell: ({ vm }) =>
        vm ? (
          <Link
            to={`/vms/${encodeURIComponent(vm.name)}?tab=snapshots`}
            className="underline-offset-4 hover:underline"
          >
            {vm.name}
          </Link>
        ) : (
          "—"
        ),
    },
    {
      id: "created",
      header: t("snapshots.created"),
      // 만드는 중인 것은 가장 새것이다
      value: ({ snapshot }) => snapshot.status.created_at ?? Number.MAX_SAFE_INTEGER,
      cell: ({ snapshot }) =>
        snapshot.status.phase !== "ready" ? (
          <Badge variant="secondary">{t("snapshots.pending")}</Badge>
        ) : snapshot.status.created_at !== null ? (
          <>
            <Stamp time={new Date(snapshot.status.created_at * 1000)} />
            <ConsistencyBadge value={snapshot.status.consistency} />
          </>
        ) : (
          "—"
        ),
    },
    {
      id: "memory",
      header: t("snapshots.memory"),
      priority: 2,
      value: ({ snapshot }) => (snapshot.spec.memory ? (snapshot.status.vmstate_bytes ?? 1) : 0),
      cell: ({ snapshot }) =>
        !snapshot.spec.memory
          ? t("snapshots.memoryNo")
          : snapshot.status.vmstate_bytes !== null
            ? t("snapshots.memorySize", { size: formatBytes(snapshot.status.vmstate_bytes) })
            : t("snapshots.memoryYes"),
    },
    {
      id: "description",
      header: t("snapshots.description"),
      priority: 3,
      className: "whitespace-normal break-words",
      cell: ({ snapshot }) => snapshot.spec.description || "—",
    },
    ...(rows.some(operates)
      ? [{ id: "actions", header: t("vms.actions"), actions: true, cell: actions }]
      : []),
  ];

  return (
    <>
      <DataTable
        id="snapshots"
        labelledBy="snapshots-title"
        rows={rows}
        columns={columns}
        rowId={({ snapshot }) => snapshot.id}
        rowName={({ snapshot }) => snapshot.spec.name}
        query={snapshots}
        state={state}
        search={({ snapshot, vm }) =>
          `${snapshot.spec.name} ${vm?.name ?? ""} ${snapshot.spec.description}`
        }
        searchLabel={t("snapshotPage.search")}
        filters={[
          {
            id: "by",
            label: t("snapshotPage.by.label"),
            options: (["schedule", "manual"] as const).map((value) => ({
              value,
              label: t(`snapshotPage.by.${value}`),
            })),
            test: ({ snapshot }, value) => snapshot.spec.scheduled === (value === "schedule"),
          },
        ]}
        defaultSort={{ id: "created", desc: true }}
        empty={t("snapshots.empty")}
        emptyState={
          <EmptyState title={t("snapshots.empty")} description={t("snapshotPage.emptyHint")} />
        }
      />
      {confirm && (
        <SnapshotConfirm
          vm={confirm.vm}
          snapshot={confirm.snapshot}
          action={confirm.action}
          open={open}
          onOpenChange={setOpen}
          returnFocus={opener.ref}
        />
      )}
    </>
  );
}
