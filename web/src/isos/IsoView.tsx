import { Disc, Download, Upload } from "lucide-react";
import { Fragment, lazy, Suspense, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import type { Volume } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { ChipSlot, StatusChip } from "@/components/StatusChip";
import { RowActions, useOpener } from "@/components/RowActions";
import { SplitButton } from "@/components/SplitButton";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Button } from "@/components/ui/button";
import { isoVolumes, usedBy } from "@/isos/isos";
import { useCreateParam } from "@/lib/createParam";
import { formatBytes } from "@/lib/format";
import { isShared } from "@/storage/pools";
import { describeProgress, trackTask } from "@/tasks/tasks";

/** 올리기·받기 빠른 카드(늦게 받는 조각 — 문구와 함께) */
const ImageCard = lazy(() => import("@/storage/create/load").then((m) => m.loadImageCard()));

/** 볼륨 상태(칩 자리 폭) */
const PHASES = ["pending", "ready"] as const;

/**
 * 이미지 화면의 ISO 탭(계획 116 — 옛 `/isos`): 풀별 ISO 볼륨, 크기, 노드(노드 로컬 풀), 넣은 VM. 올리기·URL에서 받기·지우기(넣은
 * VM이 있으면 서버가 지우지 않는다). 머리(`header`)는 이미지 화면이 그린다.
 */
export function IsoView({ header }: { header(actions: React.ReactNode): React.ReactNode }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const volumes = useList("volume");
  const vms = useList("vm");
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const tasksByTarget = useTaskIndex();
  // 올리기·받기 한 카드(목록 위 제자리): null은 아직 연 적 없음 — 접어도 값은 카드에 남는다
  const [adding, setAdding] = useState<boolean | null>(null);
  const add = () => setAdding(true);
  const [deleting, setDeleting] = useState<Volume | null>(null);
  const write = perms.anywhere("storage.allocate");
  useCreateParam(add, write);
  const state = useTableState("isos");
  const opener = useOpener();
  // 풀 이름, 이름 순
  const isos = useMemo(
    () =>
      isoVolumes(volumes.data ?? []).sort(
        (a, b) => a.spec.pool.localeCompare(b.spec.pool) || a.name.localeCompare(b.name),
      ),
    [volumes.data],
  );
  const poolsByName = new Map(pools.data?.map((p) => [p.name, p]));
  // 목록이 비었으면 올리기 단추는 빈 화면 가운데에만 둔다
  const headerActions = write &&
    !volumes.isPending &&
    !(volumes.isSuccess && isos.length === 0) && (
      <SplitButton
        icon={<Upload />}
        label={t("isos.upload")}
        onClick={add}
        items={[
          {
            id: "download",
            icon: <Download />,
            label: t("downloads.open"),
            onSelect: add,
          },
        ]}
      />
    );

  const columns: Column<Volume>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (iso) => iso.name,
      className: "font-medium",
      cell: (iso) => iso.name,
    },
    {
      id: "pool",
      header: t("volumes.pool"),
      value: (iso) => iso.spec.pool,
      cell: (iso) => iso.spec.pool,
    },
    {
      id: "size",
      header: t("volumes.size"),
      numeric: true,
      value: (iso) => iso.spec.size_bytes,
      cell: (iso) => (iso.spec.size_bytes > 0 ? formatBytes(iso.spec.size_bytes) : "—"),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (iso) => iso.status.phase,
      cell: (iso) => {
        const ready = iso.status.phase === "ready";
        const download = (tasksByTarget.get(iso.id) ?? []).find(
          (task) => task.spec.op.kind === "volume-download",
        );
        const progress = download?.status.progress;
        return (
          <div className="flex flex-col gap-1">
            <ChipSlot labels={PHASES.map((p) => t(`volumes.phase.${p}`))}>
              <StatusChip tone={ready ? "success" : "info"} busy={!ready}>
                {t(`volumes.phase.${iso.status.phase}`)}
              </StatusChip>
            </ChipSlot>
            {download && progress && (
              <>
                {progress.total_bytes > 0 && (
                  <progress
                    className="h-1.5 w-32"
                    aria-label={t("isos.progressFor", { name: iso.name })}
                    max={progress.total_bytes}
                    value={Math.min(progress.done_bytes, progress.total_bytes)}
                  />
                )}
                <span className="text-xs text-muted-foreground">
                  {describeProgress(download, t)}
                </span>
              </>
            )}
          </div>
        );
      },
    },
    {
      id: "node",
      header: t("common.node"),
      priority: 3,
      cell: (iso) => {
        const pool = poolsByName.get(iso.spec.pool);
        // 노드 로컬 풀의 ISO는 그 노드의 VM만 쓴다.
        return pool && !isShared(pool) && iso.status.node
          ? (nodes.data?.find((n) => n.id === iso.status.node)?.name ?? iso.status.node.slice(-8))
          : "—";
      },
    },
    {
      id: "usedBy",
      header: t("isos.usedBy"),
      priority: 2,
      className: "whitespace-normal",
      cell: (iso) => {
        const users = usedBy(vms.data ?? [], iso.name);
        return users.length === 0
          ? "—"
          : users.map((name, i) => (
              <Fragment key={name}>
                {i > 0 && ", "}
                <Link
                  to={`/vms/${encodeURIComponent(name)}`}
                  className="underline-offset-4 hover:underline"
                >
                  {name}
                </Link>
              </Fragment>
            ));
      },
    },
  ];
  if (write) {
    columns.push({
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (iso) => {
        const users = usedBy(vms.data ?? [], iso.name);
        const deleteReason =
          iso.status.phase !== "ready"
            ? "volumes.reason.notReady"
            : !vms.isSuccess
              ? "volumes.reason.vmsUnknown"
              : users.length > 0
                ? "isos.reason.inUse"
                : null;
        return (
          <RowActions
            name={iso.name}
            items={[
              {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                reason: deleteReason && t(deleteReason),
                onSelect: (el) => opener.from(el, () => setDeleting(iso)),
              },
            ]}
          />
        );
      },
    });
  }

  return (
    <div className="flex flex-col gap-4">
      {header(headerActions && <div id="isos-add">{headerActions}</div>)}
      {adding !== null && (
        <Suspense fallback={null}>
          <ImageCard
            content="iso"
            open={adding}
            onOpenChange={(o) => {
              setAdding(o);
              // 접으면 머리의 단추로
              if (!o) {
                setTimeout(() => document.querySelector<HTMLElement>("#isos-add button")?.focus());
              }
            }}
          />
        </Suspense>
      )}
      <DataTable
        id="isos"
        labelledBy="images-title"
        rows={isos}
        columns={columns}
        rowId={(iso) => iso.id}
        rowName={(iso) => iso.name}
        query={volumes}
        state={state}
        search={(iso) => `${iso.name} ${iso.spec.pool}`}
        pageSize="fit"
        empty={t("isos.empty")}
        emptyState={
          <EmptyState
            icon={Disc}
            title={t("isos.empty")}
            description={t("help.isos.empty")}
            help="isos.page"
            action={
              write && (
                <div className="flex flex-wrap justify-center gap-2">
                  <Button variant="outline" onClick={add}>
                    <Download />
                    {t("downloads.open")}
                  </Button>
                  <Button onClick={add}>
                    <Upload />
                    {t("isos.upload")}
                  </Button>
                </div>
              )
            }
          />
        }
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("isos.deleteTitle", { name: deleting?.name })}
        description={t("isos.deleteDescription")}
        confirmLabel={t("common.delete")}
        typeToConfirm={deleting?.name}
        onConfirm={async () => {
          const iso = deleting!;
          const task = await call(
            api.DELETE("/volumes/{key}", { params: { path: { key: iso.id } } }),
          );
          trackTask(task, t("tasks.op.volume-delete", { target: iso.name }));
        }}
      />
    </div>
  );
}
