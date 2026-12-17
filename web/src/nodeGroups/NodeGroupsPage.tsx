import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { AlertTriangle, Plus, Server } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { ApiError, api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { RowActions, useOpener } from "@/components/RowActions";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { isPhysical } from "@/gpu/model";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { errorMessage } from "@/i18n/errors";
import { NODE_GROUPS_KEY, type NodeGroup, useNodeGroups } from "@/nodeGroups/api";
import { NodeGroupDialog } from "@/nodeGroups/NodeGroupDialog";

/** 멤버 노드에서 도는 VM 수(VM 상태의 노드는 id, 멤버는 이름) */
export function groupVms(group: NodeGroup, nodes: readonly Node[], vms: readonly Vm[]): number {
  const members = new Set(group.status.members ?? []);
  const ids = new Set(nodes.filter((n) => members.has(n.name)).map((n) => n.id));
  return vms.filter((vm) => vm.status.node && ids.has(vm.status.node)).length;
}

/** 멤버 노드의 GPU 수(VF·노드 설정에서 뺀 장치 빼고) */
export function groupGpus(group: NodeGroup, nodes: readonly Node[]): number {
  const members = new Set(group.status.members ?? []);
  return nodes
    .filter((n) => members.has(n.name))
    .reduce((sum, n) => {
      const exclude = new Set(n.spec.gpu?.exclude ?? []);
      return (
        sum +
        (n.status.gpus?.devices ?? []).filter((d) => isPhysical(d) && !exclude.has(d.address))
          .length
      );
    }, 0);
}

/**
 * 409 `node_group_in_use`의 `details.users`(`vm/web`·`placement_rule/x`·`ha_group/y`·`gpu_pool/z`)를 종류 이름과 함께 글로.
 */
export function inUseText(t: TFunction, error: unknown): string {
  if (error instanceof ApiError && error.code === "node_group_in_use") {
    const raw = (error.details as { users?: unknown } | undefined)?.users;
    const users = Array.isArray(raw) ? raw.filter((u): u is string => typeof u === "string") : [];
    if (users.length > 0) {
      const named = users.map((u) => {
        const [kind = "", ...rest] = u.split("/");
        const name = rest.join("/");
        return ["vm", "placement_rule", "ha_group", "gpu_pool"].includes(kind)
          ? t(`nodeGroups.user.${kind}`, { name })
          : u;
      });
      return t("nodeGroups.inUse", { users: named.join(", ") });
    }
  }
  return errorMessage(t, error);
}

/**
 * 노드 그룹(인프라 › 노드와 클러스터의 탭 — 설계 §8): 목록(멤버·셀렉터·GPU 자동·아끼기·VM 수·GPU 합)과 만들기·고치기·지우기.
 * 누구나(`cluster.read`) 보고 `cluster.admin`만 바꾼다.
 */
export function NodeGroupsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const groups = useNodeGroups();
  const paths = useFolderPaths();
  const nodes = useList("node");
  const vms = useList("vm");
  const queryClient = useQueryClient();
  const opener = useOpener();
  const state = useTableState("node-groups");
  const [editing, setEditing] = useState<{ group: NodeGroup | null }>();
  const [deleting, setDeleting] = useState<NodeGroup | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const list = [...(groups.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  const nodeList = nodes.data ?? [];

  const create = (el: HTMLElement) => opener.from(el, () => setEditing({ group: null }));

  const columns: Column<NodeGroup>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (g) => g.name,
      className: "font-medium",
      cell: (g) => (
        <span className="flex min-w-0 flex-col">
          <span>{g.name}</span>
          {g.spec.description && (
            <span className="text-xs font-normal break-words text-muted-foreground">
              {g.spec.description}
            </span>
          )}
          {/* 다른 공간 전용 그룹과 멤버가 겹침(계획 101 §3.3) — 겹친 노드는 두 예약에 모두 걸려 어느 쪽도 못 쓴다 */}
          {(g.status.overlaps ?? []).length > 0 && (
            <span className="flex items-center gap-1 text-xs font-normal text-warning-fg">
              <AlertTriangle className="size-3.5 shrink-0" aria-hidden />
              {t("nodeGroups.overlaps", { groups: (g.status.overlaps ?? []).join(", ") })}
            </span>
          )}
        </span>
      ),
    },
    {
      id: "members",
      header: t("nodeGroups.members"),
      value: (g) => (g.status.members ?? []).length,
      cell: (g) => (g.status.members ?? []).join(", ") || "—",
    },
    {
      id: "rule",
      header: t("nodeGroups.rule"),
      cell: (g) => (
        <span className="flex flex-wrap gap-1">
          {g.spec.selector && <Badge variant="outline">{g.spec.selector}</Badge>}
          {g.spec.auto_gpu && (
            <Badge variant="outline">
              {g.spec.auto_gpu.pool
                ? t("nodeGroups.autoGpuPool", { pool: g.spec.auto_gpu.pool })
                : t("nodeGroups.autoGpu")}
            </Badge>
          )}
          {g.spec.nodes?.length ? (
            <Badge variant="outline">
              {t("nodeGroups.byHand", { count: g.spec.nodes.length })}
            </Badge>
          ) : null}
        </span>
      ),
    },
    {
      id: "reserve",
      header: t("nodeGroups.reserve"),
      priority: 3,
      cell: (g) => {
        const r = g.spec.reserve;
        if (!r) {
          return "—";
        }
        if (r.for === "folder") {
          return g.spec.folder
            ? t("nodeGroups.dedicatedTo", { path: paths(g.spec.folder) })
            : t("nodeGroups.dedicated");
        }
        const target = r.for === "gpu" ? t("nodeGroups.reserveFor.gpu") : r.for.labels;
        return r.mode === "hard"
          ? t("nodeGroups.reserveHard", { target })
          : t("nodeGroups.reserveSoft", { target, weight: r.weight });
      },
    },
    {
      id: "vms",
      header: t("nodeGroups.vms"),
      numeric: true,
      value: (g) => groupVms(g, nodeList, vms.data ?? []),
      cell: (g) => (vms.isSuccess ? groupVms(g, nodeList, vms.data ?? []) : "—"),
    },
    {
      id: "gpus",
      header: t("nodeGroups.gpus"),
      numeric: true,
      value: (g) => groupGpus(g, nodeList),
      cell: (g) => (nodes.isSuccess ? groupGpus(g, nodeList) : "—"),
    },
    ...(admin
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (g: NodeGroup) => (
              <RowActions
                name={g.name}
                primary={{
                  id: "edit",
                  label: t("table.edit"),
                  onSelect: (el) => opener.from(el, () => setEditing({ group: g })),
                }}
                items={[
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: (el) =>
                      opener.from(el, () => {
                        setDeleting(g);
                        setDeleteOpen(true);
                      }),
                  },
                ]}
              />
            ),
          } satisfies Column<NodeGroup>,
        ]
      : []),
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="node-groups-title"
        nav="/node-groups"
        intro={t("nodeGroups.pageHint")}
        actions={
          // 목록이 비었으면 만들기 단추는 빈 화면 가운데 하나만 둔다
          admin &&
          !groups.isPending &&
          !(groups.isSuccess && list.length === 0) && (
            <Button disabled={!groups.isSuccess} onClick={(e) => create(e.currentTarget)}>
              <Plus />
              {t("nodeGroups.createTitle")}
            </Button>
          )
        }
      />
      <DataTable
        id="node-groups"
        labelledBy="node-groups-title"
        rows={list}
        columns={columns}
        rowId={(g) => g.id}
        rowName={(g) => g.name}
        query={groups}
        state={state}
        search={(g) => `${g.name} ${(g.status.members ?? []).join(" ")} ${g.spec.selector ?? ""}`}
        empty={t("nodeGroups.empty")}
        emptyState={
          <EmptyState
            icon={Server}
            title={t("nodeGroups.empty")}
            description={t("nodeGroups.emptyHint")}
            action={
              admin && (
                <Button onClick={(e) => create(e.currentTarget)}>
                  <Plus />
                  {t("nodeGroups.createTitle")}
                </Button>
              )
            }
          />
        }
      />
      {editing && (
        <NodeGroupDialog
          group={editing.group}
          returnFocus={opener.ref}
          onClose={() => setEditing(undefined)}
        />
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("nodeGroups.deleteTitle", { name: deleting?.name })}
        description={t("nodeGroups.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const group = deleting!;
          try {
            await call(api.DELETE("/node-groups/{key}", { params: { path: { key: group.id } } }));
          } catch (err) {
            throw new Error(inUseText(t, err), { cause: err });
          }
          await queryClient.invalidateQueries({ queryKey: NODE_GROUPS_KEY });
          toast.success(t("nodeGroups.deleted", { name: group.name }));
        }}
      />
    </div>
  );
}
