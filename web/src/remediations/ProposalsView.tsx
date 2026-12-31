import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useCardTitle } from "@/assistant/ProposalCard";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { useOpenParam } from "@/lib/createParam";
import {
  asProposal,
  BUSY,
  reasonText,
  type Remediation,
  STATE_TONE,
  useRemediations,
} from "@/remediations/remediations";
import { RemediationSheet } from "@/remediations/RemediationSheet";

/** 상태 칩. 까닭과 할 일은 설명에 */
export function StateChip({ remediation: r }: { remediation: Remediation }) {
  const { t } = useTranslation();
  const { state, detail } = r.status;
  const hint = t(`remediation.stateHint.${state}`);
  return (
    <StatusChip
      tone={STATE_TONE[state]}
      busy={BUSY.has(state)}
      hint={detail ? `${reasonText(t, detail)} ${hint}` : hint}
    >
      {t(`remediation.state.${state}`)}
    </StatusChip>
  );
}

/** 조치 제안 목록(최신부터). 이름을 누르면 AI의 요약과 미리 보기, 승인을 연다. */
export function ProposalsView({ noPolicies }: { noPolicies: boolean }) {
  const { t } = useTranslation();
  const title = useCardTitle();
  const remediations = useRemediations();
  const [openId, setOpenId] = useState<string>();
  useOpenParam(setOpenId);
  const opener = useOpener();
  const state = useTableState("remediations");
  const rows = remediations.data ?? [];
  const opened = rows.find((r) => r.id === openId || r.name === openId);
  const columns: Column<Remediation>[] = [
    {
      id: "target",
      header: t("remediation.col.target"),
      value: (r) => r.spec.alert.subject.name,
      className: "font-medium",
      cell: (r) => (
        <button
          type="button"
          className="text-left underline-offset-4 hover:underline"
          aria-label={t("remediation.openNamed", { name: r.spec.alert.subject.name })}
          onClick={(e) => opener.from(e.currentTarget, () => setOpenId(r.id))}
        >
          {r.spec.alert.subject.name}
        </button>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (r) => (r.status.state === "proposed" ? 0 : r.status.closed_at ? 2 : 1),
      cell: (r) => <StateChip remediation={r} />,
    },
    {
      id: "action",
      header: t("remediation.col.action"),
      className: "whitespace-normal [overflow-wrap:anywhere]",
      cell: (r) => (r.status.proposal ? title(asProposal(r)) : "—"),
    },
    {
      id: "alert",
      header: t("remediation.col.alert"),
      priority: 2,
      className: "whitespace-normal [overflow-wrap:anywhere]",
      cell: (r) =>
        r.spec.related_total
          ? t("remediation.alertAndMore", {
              name: r.spec.alert.rule_name,
              count: r.spec.related_total,
            })
          : r.spec.alert.rule_name,
    },
    {
      id: "opened",
      header: t("remediation.col.opened"),
      value: (r) => r.spec.opened,
      cell: (r) => <Stamp time={new Date(r.spec.opened * 1000)} />,
    },
  ];
  const empty = t(noPolicies ? "remediation.noPolicies" : "remediation.none");
  return (
    <>
      <DataTable
        id="remediations"
        label={t("remediation.view.proposals")}
        rows={rows}
        columns={columns}
        rowId={(r) => r.id}
        rowName={(r) => r.spec.alert.subject.name}
        query={remediations}
        state={state}
        search={(r) => `${r.spec.alert.subject.name} ${r.spec.alert.rule_name}`}
        empty={empty}
        emptyState={
          <EmptyState
            title={empty}
            description={t(noPolicies ? "remediation.noPoliciesHint" : "remediation.noneHint")}
            help="remediations.page"
          />
        }
      />
      {opened && (
        <RemediationSheet
          remediation={opened}
          onClose={() => {
            setOpenId(undefined);
            opener.back();
          }}
        />
      )}
    </>
  );
}
