import { type UseQueryResult, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { RowActions, useOpener } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { errorMessage } from "@/i18n/errors";
import { type Policy, RANSOMWARE_KEY } from "@/ransomware/ransomware";

/** 정책 목록(이름순 — VM 하나에 여럿이 맞으면 활성화된 것 가운데 첫째가 맡는다) */
export function PoliciesView({
  policies,
  write,
  onEdit,
}: {
  policies: UseQueryResult<Policy[]>;
  write: boolean;
  onEdit(policy: Policy, opener: HTMLElement): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [deleting, setDeleting] = useState<Policy>();
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useOpener();
  const state = useTableState("ransomware-policies");
  const refresh = () => queryClient.invalidateQueries({ queryKey: RANSOMWARE_KEY });

  async function setEnabled(p: Policy, enabled: boolean) {
    try {
      await call(
        api.PUT("/ransomware-policies/{key}", {
          params: { path: { key: p.id }, header: { "If-Match": p.revision } },
          body: { spec: { ...p.spec, enabled }, labels: p.labels },
        }),
      );
      toast.success(t(enabled ? "ransomware.turnedOn" : "ransomware.turnedOff", { name: p.name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
    await refresh();
  }
  const targetText = ({ vms }: Policy["spec"]) =>
    "all" in vms
      ? t("ransomware.form.targets.all")
      : "names" in vms
        ? vms.names.join(", ")
        : Object.entries(vms.labels)
            .map(([k, v]) => `${k}=${v}`)
            .join(", ");
  const responses = ({ spec }: Policy) =>
    [
      t("ransomware.does.lock"),
      spec.snapshot && t("ransomware.does.snapshot"),
      spec.canary && t("ransomware.does.canary"),
      spec.isolate && t("ransomware.does.isolate"),
      spec.limit_writes && t("ransomware.does.limitWrites"),
    ]
      .filter(Boolean)
      .join(", ");

  const columns: Column<Policy>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (p) => p.name,
      className: "font-medium",
      cell: (p) => p.name,
    },
    {
      id: "state",
      header: t("common.state"),
      value: (p) => (p.spec.enabled ? 0 : 1),
      cell: (p) =>
        p.spec.enabled ? (
          <StatusChip tone="success">{t("ransomware.on")}</StatusChip>
        ) : (
          <StatusChip tone="neutral" hint={t("ransomware.offHint")}>
            {t("ransomware.off")}
          </StatusChip>
        ),
    },
    {
      id: "vms",
      header: t("ransomware.form.target"),
      className: "whitespace-normal [overflow-wrap:anywhere]",
      cell: (p) => targetText(p.spec),
    },
    {
      id: "responses",
      header: t("ransomware.form.how"),
      priority: 2,
      className: "whitespace-normal",
      cell: (p) => responses(p),
    },
    ...(write
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (p: Policy) => (
              <RowActions
                name={p.name}
                primary={{
                  id: "edit",
                  label: t("table.edit"),
                  onSelect: (el) => onEdit(p, el),
                }}
                items={[
                  {
                    id: "toggle",
                    label: t(p.spec.enabled ? "ransomware.turnOff" : "ransomware.turnOn"),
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
          } satisfies Column<Policy>,
        ]
      : []),
  ];
  return (
    <>
      <DataTable
        id="ransomware-policies"
        label={t("ransomware.view.policies")}
        rows={policies.data ?? []}
        columns={columns}
        rowId={(p) => p.id}
        rowName={(p) => p.name}
        query={policies}
        state={state}
        search={(p) => p.name}
        empty={t("ransomware.noPolicies")}
        emptyState={
          <EmptyState
            title={t("ransomware.noPolicies")}
            description={t("ransomware.noPoliciesHint")}
            help="ransomwareResponse.page"
          />
        }
      />
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("ransomware.deleteTitle", { name: deleting?.name })}
        description={t("ransomware.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const { id, name } = deleting!;
          await call(api.DELETE("/ransomware-policies/{key}", { params: { path: { key: id } } }));
          await refresh();
          toast.success(t("ransomware.deleted", { name }));
        }}
      />
    </>
  );
}
