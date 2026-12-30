import { useQueryClient } from "@tanstack/react-query";
import { PackageOpen } from "lucide-react";
import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";
import { toast } from "sonner";

import { api, ApiError, call } from "@/api/client";
import { useList } from "@/api/live";
import { objectTarget, ROOT } from "@/auth/permissions";
import { usePermissions, usePermissionsReady } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { RowActions } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { PageHeader } from "@/components/PageHeader";
import { ChipSlot, StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  downloadExport,
  exportReason,
  refreshExports,
  useExports,
  type VmExport,
} from "@/exports/exports";
import { codeMessage, errorMessage } from "@/i18n/errors";
import { formatBytes, uuidTime } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";
import { trackTask } from "@/tasks/tasks";

// 내보내기 빠른 카드(만들기 개편 CX-9)는 처음 열 때 받는다.
const ExportCard = lazy(() => import("@/exports/create/load").then((m) => m.loadExportCard()));

const TONE = {
  pending: "neutral",
  writing: "warning",
  ready: "success",
  failed: "danger",
} as const;

/**
 * 가상 머신 › 가져오기 › 내보내기(계획 72 §12·§13): OVA/OVF 내보내기 목록, 내려받기(10분 링크 — 브라우저가 받는다)·지우기.
 * 내보내기는 VM 상세 ⋯ 메뉴에서 시작한다. 권한은 내보낸 VM의 `vm.export`(VM을 지웠으면 루트)다. 늦게 읽는 조각이다.
 */
export function ExportsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const permsReady = usePermissionsReady();
  const queryClient = useQueryClient();
  const exports = useExports();
  const vms = useList("vm");
  const [deleting, setDeleting] = useState<VmExport | null>(null);
  // VM 메뉴의 "OVA로 내보내기…"는 `?export=<VM 이름>`으로 이 보기를 열고 목록 위에 빠른 카드를 펼친다.
  const [params, setParams] = useSearchParams();
  const exporting = params.get("export");
  const named = exporting ? vms.data?.find((v) => v.name === exporting) : undefined;
  // 메뉴와 같은 조건(`vm.export`, 꺼져 있음)일 때만 연다 — 저장한 링크나 뒤로 가기로 켠 VM이 올 수 있다. 권한은 받은
  // 뒤에 본다(그 전은 전역 역할로 본 값이다).
  const refused =
    !named || !permsReady
      ? null
      : !perms.has("vm.export", objectTarget("vm", named))
        ? "errors.forbidden"
        : exportReason(named);
  const exportVm = refused || !permsReady ? undefined : named;
  const closeExport = () =>
    setParams(
      (p) => {
        p.delete("export");
        return p;
      },
      { replace: true },
    );
  useEffect(() => {
    if (refused) {
      toast.error(t(refused));
      setParams(
        (p) => {
          p.delete("export");
          return p;
        },
        { replace: true },
      );
    }
  }, [refused, t, setParams]);
  const items = [...(exports.data ?? [])].sort((a, b) => b.id.localeCompare(a.id));
  const state = useTableState("vm-exports", ["export"]);
  const vmOf = (exp: VmExport) => vms.data?.find((v) => v.id === exp.spec.vm);
  const allowed = (exp: VmExport) => {
    const vm = vmOf(exp);
    return perms.has("vm.export", vm ? objectTarget("vm", vm) : ROOT);
  };
  const text = (err: unknown) =>
    err instanceof ApiError
      ? codeMessage(t, err.code, err.message, "vmExports.errors")
      : errorMessage(t, err);

  async function download(exp: VmExport) {
    try {
      await downloadExport(exp);
      toast.success(t("vmExports.downloadStarted", { name: exp.name }));
    } catch (err) {
      toast.error(text(err));
    }
  }

  const phases = Object.keys(TONE).map((p) => t(`vmExports.phase.${p}`));
  const columns: Column<VmExport>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (exp) => exp.name,
      className: "font-medium",
      cell: (exp) => exp.name,
    },
    {
      id: "state",
      header: t("common.state"),
      value: (exp) => exp.status.phase,
      cell: (exp) => (
        <span className="flex flex-col items-start gap-0.5">
          <ChipSlot labels={phases}>
            <StatusChip
              tone={TONE[exp.status.phase]}
              busy={exp.status.phase === "writing"}
              hint={
                exp.status.phase === "failed"
                  ? stateHint("export.failed")
                  : exp.status.phase === "pending" && stateHint("export.pending")
              }
            >
              {t(`vmExports.phase.${exp.status.phase}`)}
            </StatusChip>
          </ChipSlot>
          {exp.status.error && (
            <span className="max-w-xs text-xs whitespace-normal break-words text-destructive">
              {exp.status.error}
            </span>
          )}
          {(exp.status.warnings?.length ?? 0) > 0 && (
            <details className="text-xs">
              <summary className="cursor-pointer text-muted-foreground">
                {t("vmExports.warnings", { count: exp.status.warnings!.length })}
              </summary>
              <ul className="list-disc pl-5">
                {exp.status.warnings!.map((w) => (
                  <li key={w} className="break-words whitespace-normal">
                    {w}
                  </li>
                ))}
              </ul>
            </details>
          )}
        </span>
      ),
    },
    {
      id: "vm",
      header: t("vmExports.vm"),
      value: (exp) => vmOf(exp)?.name ?? "",
      cell: (exp) => {
        const vm = vmOf(exp);
        return vm ? (
          <Link
            to={`/vms/${encodeURIComponent(vm.name)}`}
            className="underline-offset-4 hover:underline"
          >
            {vm.name}
          </Link>
        ) : (
          <span className="text-muted-foreground">{t("vmExports.vmGone")}</span>
        );
      },
    },
    {
      id: "pool",
      header: t("vmExports.pool"),
      priority: 2,
      value: (exp) => exp.spec.pool,
      cell: (exp) => exp.spec.pool,
    },
    {
      id: "size",
      header: t("vmExports.size"),
      numeric: true,
      value: (exp) => exp.status.ova_bytes ?? -1,
      cell: (exp) => (exp.status.phase === "ready" ? formatBytes(exp.status.ova_bytes ?? 0) : "—"),
    },
    {
      id: "created",
      header: t("vmExports.created"),
      priority: 2,
      value: (exp) => uuidTime(exp.id).getTime(),
      cell: (exp) => <Stamp time={uuidTime(exp.id)} />,
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (exp) => {
        const can = allowed(exp);
        const phase = exp.status.phase;
        return (
          <RowActions
            name={exp.name}
            primary={
              can &&
              phase === "ready" && {
                id: "download",
                label: t("vmExports.download"),
                onSelect: () => void download(exp),
              }
            }
            // 쓰는 동안 지우면 서버가 409 `export_busy` — 내려받기처럼 끝난 것만
            items={[
              can && {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                reason: phase === "ready" || phase === "failed" ? null : t("vmExports.busyReason"),
                onSelect: () => setDeleting(exp),
              },
            ]}
          />
        );
      },
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="vm-exports-title"
        nav="/vm-exports"
        help="vmExports"
        intro={t("vmExports.help.intro")}
        actions={
          // 내보내기는 VM에서 만든다 — 그리로 가는 길
          <Button variant="outline" asChild>
            <Link to="/vms">{t("vmExports.help.openVms")}</Link>
          </Button>
        }
      />
      {exportVm && (
        <Suspense fallback={null}>
          <ExportCard vm={exportVm} onClose={closeExport} />
        </Suspense>
      )}
      <DataTable
        id="vm-exports"
        labelledBy="vm-exports-title"
        rows={items}
        columns={columns}
        rowId={(exp) => exp.id}
        rowName={(exp) => exp.name}
        query={exports}
        state={state}
        search={(exp) => `${exp.name} ${vmOf(exp)?.name ?? ""}`}
        pageSize="fit"
        empty={t("vmExports.empty")}
        emptyState={
          <EmptyState
            icon={PackageOpen}
            title={t("vmExports.empty")}
            description={t("vmExports.help.emptyHint")}
            help="vmExports.page"
          />
        }
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t("vmExports.deleteTitle", { name: deleting?.name })}
        description={t("vmExports.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const exp = deleting!;
          let task;
          try {
            task = await call(
              api.DELETE("/vm-exports/{key}", { params: { path: { key: exp.id } } }),
            );
          } catch (err) {
            throw new Error(text(err), { cause: err });
          }
          trackTask(task, t("tasks.op.vm-export-delete", { target: exp.name }));
          await refreshExports(queryClient);
        }}
      />
    </div>
  );
}
