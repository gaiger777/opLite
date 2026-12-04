import { useQueryClient } from "@tanstack/react-query";
import { Download, List } from "lucide-react";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { RowActions, useOpener } from "@/components/RowActions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Button } from "@/components/ui/button";
import { trackTask, waitForTask } from "@/tasks/tasks";
import { DeployDialog } from "@/templates/DeployDialog";
import { cloneOwners, revertReason, type TemplateRow, templateRows } from "@/templates/templates";

/**
 * 템플릿: 템플릿 VM마다 디스크·풀·연결 복제 수, 배포·VM으로 되돌리기·삭제. 연결 복제가 남은 템플릿은 되돌리거나 지울 수
 * 없다(서버의 409 `template_in_use`) — 복제를 지우거나 평탄화한다. 삭제는 되돌리기 Task를 기다린 뒤 VM을 지운다(디스크
 * 볼륨은 남는다, VM 삭제와 같다).
 */
export function TemplatesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const vms = useList("vm");
  const volumes = useList("volume");
  const [deploying, setDeploying] = useState<Vm | null>(null);
  const [reverting, setReverting] = useState<Vm | null>(null);
  const [deleting, setDeleting] = useState<Vm | null>(null);
  const state = useTableState("templates");
  const opener = useOpener();
  // 템플릿마다 폴더가 다르다(계획 62). 어딘가에 권한이 있으면 열을 두고 행마다 서버가 막는다.
  const write = perms.anywhere("vm.config");
  // 배포는 원본의 vm.clone과 새 VM을 둘 곳의 vm.create다.
  const deploy = perms.anywhere("vm.clone") && perms.anywhere("vm.create");
  const rows = useMemo(
    () => templateRows(vms.data ?? [], volumes.data ?? []),
    [vms.data, volumes.data],
  );
  const columns: Column<TemplateRow>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (r) => r.vm.name,
      className: "font-medium",
      cell: ({ vm }) => (
        <Link
          to={`/vms/${encodeURIComponent(vm.name)}`}
          className="underline-offset-4 hover:underline"
        >
          {vm.name}
        </Link>
      ),
    },
    {
      id: "disks",
      header: t("templates.disks"),
      priority: 2,
      cell: (r) => (r.disks.length > 0 ? r.disks.join(", ") : "—"),
    },
    {
      id: "pool",
      header: t("volumes.pool"),
      cell: (r) => (r.pools.length > 0 ? r.pools.join(", ") : "—"),
    },
    {
      id: "clones",
      header: t("templates.clones"),
      numeric: true,
      value: (r) => r.clones.length,
      cell: (r) => (
        <span title={cloneOwners(r.clones, vms.data ?? []).join(", ")}>{r.clones.length}</span>
      ),
    },
  ];
  if (write || deploy) {
    columns.push({
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: ({ vm }) => {
        // 연결 복제가 남은 템플릿은 되돌리거나 지울 수 없다
        const blocked = revertReason(vm, volumes.data);
        const reason = blocked && t(blocked);
        return (
          <RowActions
            name={vm.name}
            primary={
              deploy && {
                id: "deploy",
                label: t("templates.deploy"),
                onSelect: (el) => opener.from(el, () => setDeploying(vm)),
              }
            }
            items={[
              write && {
                id: "revert",
                label: t("templates.revert"),
                reason,
                onSelect: (el) => opener.from(el, () => setReverting(vm)),
              },
              write && {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                reason,
                onSelect: (el) => opener.from(el, () => setDeleting(vm)),
              },
            ]}
          />
        );
      },
    });
  }

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="templates-title"
        nav="/templates"
        help="templates"
        intro={t("help.templates.intro")}
      />
      <DataTable
        id="templates"
        labelledBy="templates-title"
        rows={rows}
        columns={columns}
        rowId={(r) => r.vm.id}
        rowName={(r) => r.vm.name}
        rowHref={(r) => `/vms/${encodeURIComponent(r.vm.name)}`}
        query={vms}
        state={state}
        search={(r) => `${r.vm.name} ${r.disks.join(" ")} ${r.pools.join(" ")}`}
        pageSize="fit"
        empty={t("templates.empty")}
        emptyState={
          <EmptyState
            title={t("templates.emptyTitle")}
            description={t("help.templates.empty")}
            help="templates.page"
            action={
              (perms.anywhere("vm.create") || write) && (
                <div className="flex flex-wrap justify-center gap-2">
                  {perms.anywhere("vm.create") && (
                    <Button asChild>
                      <Link to="/images">
                        <Download />
                        {t("templates.fromImage")}
                      </Link>
                    </Button>
                  )}
                  {write && (
                    <Button asChild variant="outline">
                      <Link to="/vms">
                        <List />
                        {t("templates.fromVm")}
                      </Link>
                    </Button>
                  )}
                </div>
              )
            }
          />
        }
      />
      {deploying && (
        <DeployDialog
          template={deploying}
          onClose={() => {
            setDeploying(null);
            opener.back();
          }}
        />
      )}
      <ConfirmDialog
        open={reverting !== null}
        onOpenChange={(open) => !open && setReverting(null)}
        returnFocus={opener.ref}
        title={t("templates.revertTitle", { name: reverting?.name })}
        description={t("templates.revertDescription")}
        confirmLabel={t("templates.revert")}
        onConfirm={async () => {
          const vm = reverting!;
          const task = await call(
            api.DELETE("/vms/{key}/template", { params: { path: { key: vm.id } } }),
          );
          trackTask(task, t("tasks.op.vm-untemplate", { target: vm.name }));
        }}
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("templates.deleteTitle", { name: deleting?.name })}
        description={t("templates.deleteDescription")}
        confirmLabel={t("common.delete")}
        typeToConfirm={deleting?.name}
        onConfirm={async () => {
          const vm = deleting!;
          // 되돌리기 Task가 끝나야 VM을 지울 수 있다(템플릿은 지우지 않는다).
          const task = await call(
            api.DELETE("/vms/{key}/template", { params: { path: { key: vm.id } } }),
          );
          await waitForTask(queryClient, task.id);
          await call(api.DELETE("/vms/{key}", { params: { path: { key: vm.id } } }));
          toast.success(t("vms.deleted", { name: vm.name }));
        }}
      />
    </div>
  );
}
