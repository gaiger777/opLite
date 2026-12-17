import { Plus } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { PlacementRule } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { ListPending } from "@/components/ListPending";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { type CreateParams, useCreateParam } from "@/lib/createParam";
import { DEFAULT_WEIGHT, isHard } from "@/placement/rules";

// 만들기·고치기 작성기는 늦게 받는다(작성기 조각·문구 — 만들기 개편 CX-7)
const PlacementCreate = lazy(() =>
  import("@/placement/create/load").then((m) => m.loadPlacementCreate()),
);

/** 배치 규칙: 목록과 만들기·바꾸기·지우기. 누구나 읽고 admin만 바꾼다. */
export function PlacementRulesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const rules = useList("placement-rule");
  const nodes = useList("node");
  // 만들기(시작 값 — 프리셋·비슷하게), 바꾸기는 그 규칙
  const [creating, setCreating] = useState<CreateParams | null>(null);
  const [editing, setEditing] = useState<PlacementRule | null>(null);
  const [deleting, setDeleting] = useState<PlacementRule | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useOpener();
  const state = useTableState("placement-rules");
  const write = perms.can("write", "placement-rule");
  const list = [...(rules.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  // `?create=1`(만들기 판), `&from=<id·이름>`(비슷하게 만들기), `&preset=`
  useCreateParam(setCreating, write, nodes.isSuccess && rules.isSuccess);

  const columns: Column<PlacementRule>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (rule) => rule.name,
      className: "font-medium",
      cell: (rule) => rule.name,
    },
    {
      id: "kind",
      header: t("placementRules.kind"),
      value: (rule) => rule.spec.kind,
      cell: (rule) => t(`placementRules.kinds.${rule.spec.kind}`),
    },
    {
      id: "vms",
      header: t("placementRules.vms"),
      cell: (rule) =>
        rule.spec.vm_tag != null ? (
          <span className="font-mono text-xs">{rule.spec.vm_tag}</span>
        ) : (
          (rule.spec.vms ?? []).join(", ")
        ),
    },
    {
      id: "nodes",
      header: t("placementRules.nodes"),
      cell: (rule) =>
        rule.spec.node_tag != null ? (
          <span className="font-mono text-xs">{rule.spec.node_tag}</span>
        ) : (
          (rule.spec.nodes ?? []).join(", ") || "—"
        ),
    },
    {
      id: "weight",
      header: t("placementRules.weight"),
      priority: 2,
      cell: (rule) => (isHard(rule.spec.kind) ? "—" : (rule.spec.weight ?? DEFAULT_WEIGHT)),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (rule) => (rule.spec.enabled ? 1 : 0),
      cell: (rule) => (
        <div className="flex flex-wrap gap-1">
          <StatusChip tone={rule.spec.enabled ? "success" : "neutral"}>
            {t(
              rule.spec.enabled ? "placementRules.state.enabled" : "placementRules.state.disabled",
            )}
          </StatusChip>
          {rule.spec.ha_may_violate && (
            <Badge variant="outline">{t("placementRules.haMayViolateShort")}</Badge>
          )}
        </div>
      ),
    },
    ...(write
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (rule: PlacementRule) => (
              <ConfigRowActions
                target={{ kind: "placement-rule", id: rule.id, name: rule.name }}
                primary={{
                  id: "edit",
                  label: t("table.edit"),
                  onSelect: (el) => opener.from(el, () => setEditing(rule)),
                }}
                items={[
                  {
                    id: "similar",
                    label: t("rowActions.similar"),
                    onSelect: (el) => opener.from(el, () => setCreating({ from: rule.id })),
                  },
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: (el) =>
                      opener.from(el, () => {
                        setDeleting(rule);
                        setDeleteOpen(true);
                      }),
                  },
                ]}
              />
            ),
          } satisfies Column<PlacementRule>,
        ]
      : []),
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="placement-rules-title"
        nav="/placement-rules"
        help="placementRules"
        intro={t("help.placementRules.intro")}
        actions={
          write && (
            <div className="flex flex-wrap items-center gap-2 text-sm">
              {/* 노드 목록을 읽어야 규칙의 노드를 고른다. */}
              {!nodes.isSuccess && <ListPending error={nodes.error} />}
              {/* 목록이 비었으면 만들기 단추는 빈 화면 가운데 하나만 둔다 */}
              {!rules.isPending && !(rules.isSuccess && list.length === 0) && (
                <Button
                  disabled={!nodes.isSuccess || !rules.isSuccess}
                  onClick={(e) => opener.from(e.currentTarget, () => setCreating({}))}
                >
                  <Plus />
                  {t("placementRules.createTitle")}
                </Button>
              )}
            </div>
          )
        }
      />
      {rules.isSuccess && list.length === 0 ? (
        <EmptyState
          title={t("placementRules.empty")}
          description={t("help.placementRules.empty")}
          diagram="placement"
          help="placementRules.page"
          action={
            write && (
              <Button
                disabled={!nodes.isSuccess}
                onClick={(e) => opener.from(e.currentTarget, () => setCreating({}))}
              >
                <Plus />
                {t("placementRules.createTitle")}
              </Button>
            )
          }
        />
      ) : (
        <DataTable
          id="placement-rules"
          labelledBy="placement-rules-title"
          rows={list}
          columns={columns}
          rowId={(rule) => rule.id}
          rowName={(rule) => rule.name}
          query={rules}
          state={state}
          search={(rule) =>
            `${rule.name} ${(rule.spec.vms ?? []).join(" ")} ${(rule.spec.nodes ?? []).join(" ")}`
          }
          pageSize="fit"
          empty={t("placementRules.empty")}
        />
      )}
      {(creating || editing) && (
        <Suspense fallback={null}>
          <PlacementCreate
            rule={editing}
            start={creating ?? {}}
            rules={rules.data ?? []}
            onClose={() => {
              setCreating(null);
              setEditing(null);
            }}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("placementRules.deleteTitle", { name: deleting?.name })}
        description={t("placementRules.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const rule = deleting!;
          await call(api.DELETE("/placement-rules/{key}", { params: { path: { key: rule.id } } }));
          toast.success(t("placementRules.deleted", { name: rule.name }));
        }}
      />
    </div>
  );
}
