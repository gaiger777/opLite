import { useQuery, useQueryClient } from "@tanstack/react-query";
import { MoreHorizontal } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useParams } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import type { Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { ListPending } from "@/components/ListPending";
import { ReasonMenuItem } from "@/components/Reason";
import { ResourceHeader } from "@/components/ResourceHeader";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { errorMessage } from "@/i18n/errors";
import { formatMib } from "@/lib/format";
import { REMOTE_ACTIONS, remoteVmAction, remoteVms, type RemoteVmAction } from "@/remotes/remotes";
import { unreachableHint } from "@/remotes/unreachableHint";
import { availability } from "@/vms/actions";
import { vcpus } from "@/vms/vcpus";
import { VmPhaseBadge } from "@/vms/VmPhaseBadge";

/** 원격 상태와 VM 목록을 다시 읽는 간격 */
const REFRESH_MS = 10_000;

/**
 * 원격 클러스터 하나의 VM 목록. 이 클러스터의 중계로 10초마다 읽는다. admin은 시작·종료·강제 정지를
 * 요청한다(원격 쪽에서는 토큰 주인의 역할이 한 번 더 정한다).
 */
export function RemotePage() {
  const { t } = useTranslation();
  const { name = "" } = useParams();
  const perms = usePermissions();
  const admin = perms.can("write", "remote");
  const queryClient = useQueryClient();
  const remote = useQuery({
    queryKey: ["remotes", name],
    queryFn: () => call(api.GET("/remotes/{key}", { params: { path: { key: name } } })),
    refetchInterval: REFRESH_MS,
  });
  const vms = useQuery({
    queryKey: ["remotes", name, "vms"],
    queryFn: ({ signal }) => remoteVms(name, signal),
    select: (items) => [...items].sort((a, b) => a.name.localeCompare(b.name)),
    refetchInterval: REFRESH_MS,
    enabled: remote.isSuccess,
  });
  const [forceStopping, setForceStopping] = useState<Vm | null>(null);
  const state = useTableState("remote-vms");

  async function run(vm: Vm, action: RemoteVmAction) {
    try {
      await remoteVmAction(name, vm, action);
      toast.success(
        t("remotes.actionRequested", {
          action: t(`vms.action.${action}`),
          name: vm.name,
          remote: name,
        }),
      );
      await queryClient.invalidateQueries({ queryKey: ["remotes", name, "vms"] });
    } catch (err) {
      toast.error(t("vms.actionFailed", { name: vm.name, error: errorMessage(t, err) }));
    }
  }

  if (!remote.data) {
    return <ListPending error={remote.error} />;
  }
  const { status } = remote.data;
  const list = vms.data ?? [];
  return (
    <div className="flex flex-col gap-4">
      <ResourceHeader
        name={name}
        status={
          <StatusChip tone={status.reachable ? "success" : "danger"} hint={unreachableHint(status)}>
            {t(status.reachable ? "remotes.reachable" : "remotes.unreachable")}
          </StatusChip>
        }
        meta={
          <span className="font-mono text-xs">
            {status.cluster_name ? `${status.cluster_name} · ` : ""}
            {remote.data.url}
          </span>
        }
        summary={[
          { label: t("remotes.version"), value: status.version ?? "—" },
          {
            label: t("remotes.nodes"),
            value: status.nodes ? t("remotes.nodesValue", status.nodes) : "—",
          },
          { label: t("remotes.vms"), value: status.vms ? t("remotes.vmsValue", status.vms) : "—" },
        ]}
      />
      <h2 id="remote-vms-title" className="font-medium">
        {t("remotes.vmsTitle", { name })}
      </h2>
      {/* 다시 읽지 못하면 마지막으로 읽은 목록을 그대로 보이고 이유를 알린다. */}
      {vms.isError && vms.data && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, vms.error)}
        </p>
      )}
      <DataTable
        id="remote-vms"
        labelledBy="remote-vms-title"
        rows={list}
        rowId={(vm) => vm.id}
        rowName={(vm) => vm.name}
        query={vms}
        state={state}
        search={(vm) => vm.name}
        pageSize="fit"
        empty={t("vms.empty")}
        columns={[
          {
            id: "name",
            header: t("common.name"),
            value: (vm) => vm.name,
            className: "font-medium",
            cell: (vm) => vm.name,
          },
          { id: "state", header: t("common.state"), cell: (vm) => <VmPhaseBadge vm={vm} /> },
          {
            id: "vcpus",
            header: t("vms.vcpus"),
            value: (vm) => vcpus(vm),
            cell: (vm) => vcpus(vm),
          },
          {
            id: "memory",
            header: t("vms.memory"),
            value: (vm) => vm.spec.memory_mib,
            cell: (vm) => formatMib(vm.spec.memory_mib),
          },
          ...(admin
            ? [
                {
                  id: "actions",
                  header: t("vms.actions"),
                  actions: true,
                  cell: (vm: Vm) => (
                    <RemoteVmMenu
                      vm={vm}
                      onRun={(action) =>
                        action === "force-stop" ? setForceStopping(vm) : void run(vm, action)
                      }
                    />
                  ),
                } satisfies Column<Vm>,
              ]
            : []),
        ]}
      />
      <ConfirmDialog
        open={forceStopping !== null}
        onOpenChange={(open) => !open && setForceStopping(null)}
        title={t("vms.forceStopTitle", { name: forceStopping?.name })}
        description={t("vms.forceStopDescription")}
        confirmLabel={t("vms.action.force-stop")}
        onConfirm={() => run(forceStopping!, "force-stop")}
      />
    </div>
  );
}

/** 원격 VM의 동작 메뉴. 상태로 할 수 없는 동작은 이유와 함께 막는다(원격의 Task는 모른다). */
function RemoteVmMenu({ vm, onRun }: { vm: Vm; onRun(action: RemoteVmAction): void }) {
  const { t } = useTranslation();
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="icon-sm" aria-label={t("vms.actionsFor", { name: vm.name })}>
          <MoreHorizontal />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        {REMOTE_ACTIONS.map((action) => {
          const able = availability(vm, action, []);
          return (
            <ReasonMenuItem
              key={action}
              reason={able.ok ? null : able.reason}
              onSelect={() => onRun(action)}
            >
              {t(`vms.action.${action}`)}
            </ReasonMenuItem>
          );
        })}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
