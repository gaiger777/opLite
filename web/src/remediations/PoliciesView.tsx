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
import { useDisclosure } from "@/remediations/PolicyForm";
import { type Policy, REMEDIATION_KEY, track, useRemediations } from "@/remediations/remediations";

/** 정책 목록(이름순 — 경보 하나에 여럿이 맞으면 활성화된 것 가운데 첫째가 맡는다) */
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
  const remediations = useRemediations();
  const [confirming, setConfirming] = useState<{ policy: Policy; what: "enable" | "delete" }>();
  const [open, setOpen] = useState(false);
  const opener = useOpener();
  const disclosure = useDisclosure();
  const state = useTableState("remediation-policies");
  const refresh = () => queryClient.invalidateQueries({ queryKey: REMEDIATION_KEY });
  const ask = (policy: Policy, what: "enable" | "delete") => (el: HTMLElement) =>
    opener.from(el, () => {
      setConfirming({ policy, what });
      setOpen(true);
    });

  async function setEnabled(p: Policy, enabled: boolean) {
    await call(
      api.PUT("/remediation-policies/{key}", {
        params: { path: { key: p.id }, header: { "If-Match": p.revision } },
        body: { spec: { ...p.spec, enabled }, labels: p.labels },
      }),
    );
    toast.success(t(enabled ? "remediation.turnedOn" : "remediation.turnedOff", { name: p.name }));
    await refresh();
  }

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
          <StatusChip tone="success">{t("remediation.on")}</StatusChip>
        ) : (
          <StatusChip tone="neutral" hint={t("remediation.offHint")}>
            {t("remediation.off")}
          </StatusChip>
        ),
    },
    {
      id: "alerts",
      header: t("remediation.form.what"),
      className: "whitespace-normal [overflow-wrap:anywhere]",
      cell: (p) =>
        t("remediation.covers", {
          rules: (p.spec.rules ?? []).join(", ") || t("remediation.form.allRules"),
          severity: t(`remediation.form.severities.${p.spec.min_severity ?? "warning"}`),
        }),
    },
    {
      id: "actions-allowed",
      header: t("remediation.form.actions"),
      priority: 2,
      className: "whitespace-normal",
      cell: (p) => (p.spec.actions ?? []).map((a) => t(`remediation.action.${a}`)).join(", "),
    },
    {
      id: "track",
      header: t("remediation.track.header"),
      priority: 2,
      className: "whitespace-normal",
      cell: (p) =>
        t("remediation.track.text", track(p, remediations.data ?? [], Date.now() / 1000)),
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
                  p.spec.enabled
                    ? {
                        id: "toggle",
                        label: t("remediation.turnOff"),
                        onSelect: () =>
                          void setEnabled(p, false).catch((err: unknown) => {
                            toast.error(errorMessage(t, err));
                          }),
                      }
                    : {
                        id: "toggle",
                        label: t("remediation.turnOn"),
                        onSelect: ask(p, "enable"),
                      },
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: ask(p, "delete"),
                  },
                ]}
              />
            ),
          } satisfies Column<Policy>,
        ]
      : []),
  ];
  const name = confirming?.policy.name;
  const enabling = confirming?.what === "enable";
  return (
    <>
      <DataTable
        id="remediation-policies"
        label={t("remediation.view.policies")}
        rows={policies.data ?? []}
        columns={columns}
        rowId={(p) => p.id}
        rowName={(p) => p.name}
        query={policies}
        state={state}
        search={(p) => p.name}
        empty={t("remediation.noPolicies")}
        emptyState={
          <EmptyState
            title={t("remediation.noPolicies")}
            description={t("remediation.noPoliciesHint")}
            help="remediations.page"
          />
        }
      />
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        returnFocus={opener.ref}
        title={t(enabling ? "remediation.enableTitle" : "remediation.deleteTitle", { name })}
        description={enabling ? disclosure.text : t("remediation.deleteDescription")}
        confirmLabel={t(enabling ? "remediation.turnOn" : "common.delete")}
        onConfirm={async () => {
          const { policy } = confirming!;
          if (enabling) {
            await setEnabled(policy, true);
            return;
          }
          await call(
            api.DELETE("/remediation-policies/{key}", { params: { path: { key: policy.id } } }),
          );
          await refresh();
          toast.success(t("remediation.deleted", { name: policy.name }));
        }}
      />
    </>
  );
}
