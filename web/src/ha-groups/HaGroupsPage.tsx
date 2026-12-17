import { Plus } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { HaGroup } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { byPriority, groupVms } from "@/ha-groups/groups";
import { type CreateParams, useCreateParam } from "@/lib/createParam";

// 만들기·고치기 작성기(만들기 개편 CX-6 — 작성기 조각과 문구는 처음 열 때)
const GroupCreate = lazy(() => import("@/backups/create/load").then((m) => m.loadGroupCreate()));

/** HA 그룹: 목록과 만들기·바꾸기·지우기. 누구나 읽고 admin만 바꾼다. */
export function HaGroupsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const groups = useList("ha-group");
  const nodes = useList("node");
  const vms = useList("vm");
  // 만들기는 `group`이 null(비슷하게·초안은 `start`), 바꾸기는 그 그룹
  const [editing, setEditing] = useState<{ group: HaGroup | null; start?: CreateParams }>();
  const [deleting, setDeleting] = useState<HaGroup | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useOpener();
  const state = useTableState("ha-groups");
  const write = perms.can("write", "ha-group");
  const list = [...(groups.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  useCreateParam(
    (start) => setEditing({ group: null, start }),
    write,
    nodes.isSuccess && groups.isSuccess,
  );

  const columns: Column<HaGroup>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (group) => group.name,
      className: "font-medium",
      cell: (group) => group.name,
    },
    {
      id: "nodes",
      header: t("haGroups.nodes"),
      cell: (group) =>
        byPriority(group.spec.nodes)
          .map((n) => t("haGroups.nodePriority", { node: n.node, n: n.priority ?? 0 }))
          .join(", "),
    },
    {
      id: "options",
      header: t("haGroups.options"),
      cell: (group) => (
        <div className="flex flex-wrap gap-1">
          {group.spec.restricted && <Badge variant="outline">{t("haGroups.restricted")}</Badge>}
          {group.spec.nofailback && <Badge variant="outline">{t("haGroups.nofailback")}</Badge>}
          {!group.spec.restricted && !group.spec.nofailback && "—"}
        </div>
      ),
    },
    {
      id: "vms",
      header: t("haGroups.vms"),
      // VM 목록을 다 읽기 전에는 모른다.
      cell: (group) => (vms.isSuccess ? groupVms(group, vms.data ?? []).join(", ") || "—" : "—"),
    },
    ...(write
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (group: HaGroup) => (
              <ConfigRowActions
                target={{ kind: "ha-group", id: group.id, name: group.name }}
                primary={{
                  id: "edit",
                  label: t("table.edit"),
                  onSelect: (el) => opener.from(el, () => setEditing({ group })),
                }}
                items={[
                  {
                    id: "similar",
                    label: t("rowActions.similar"),
                    onSelect: (el) =>
                      opener.from(el, () => setEditing({ group: null, start: { from: group.id } })),
                  },
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: (el) =>
                      opener.from(el, () => {
                        setDeleting(group);
                        setDeleteOpen(true);
                      }),
                  },
                ]}
              />
            ),
          } satisfies Column<HaGroup>,
        ]
      : []),
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="ha-groups-title"
        nav="/ha-groups"
        help="haGroups"
        intro={t("haGroups.pageHint")}
        actions={
          write && (
            <div className="flex flex-wrap items-center gap-2 text-sm">
              {/* 노드 목록을 읽어야 그룹 노드를 고른다. */}
              {!nodes.isSuccess && <ListPending error={nodes.error} />}
              {/* 목록이 비었으면 만들기 단추는 빈 화면 가운데 하나만 둔다 */}
              {!groups.isPending && !(groups.isSuccess && list.length === 0) && (
                <Button
                  disabled={!nodes.isSuccess || !groups.isSuccess}
                  onClick={(e) => opener.from(e.currentTarget, () => setEditing({ group: null }))}
                >
                  <Plus />
                  {t("haGroups.createTitle")}
                </Button>
              )}
            </div>
          )
        }
      />
      {groups.isSuccess && list.length === 0 ? (
        <EmptyState
          title={t("haGroups.empty")}
          description={t("help.haGroups.empty")}
          diagram="haFencing"
          help="haGroups.page"
          action={
            write && (
              <Button
                disabled={!nodes.isSuccess}
                onClick={(e) => opener.from(e.currentTarget, () => setEditing({ group: null }))}
              >
                <Plus />
                {t("haGroups.createTitle")}
              </Button>
            )
          }
        />
      ) : (
        <DataTable
          id="ha-groups"
          labelledBy="ha-groups-title"
          rows={list}
          columns={columns}
          rowId={(group) => group.id}
          rowName={(group) => group.name}
          query={groups}
          state={state}
          search={(group) => `${group.name} ${group.spec.nodes.map((n) => n.node).join(" ")}`}
          pageSize="fit"
          empty={t("haGroups.empty")}
        />
      )}
      {editing && (
        <Suspense fallback={null}>
          <GroupCreate
            group={editing.group}
            start={editing.start}
            onClose={() => {
              setEditing(undefined);
              opener.back();
            }}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("haGroups.deleteTitle", { name: deleting?.name })}
        description={t("haGroups.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const group = deleting!;
          await call(api.DELETE("/ha-groups/{key}", { params: { path: { key: group.id } } }));
          toast.success(t("haGroups.deleted", { name: group.name }));
        }}
      />
    </div>
  );
}
