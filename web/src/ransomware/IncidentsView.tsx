import { useState } from "react";
import { useTranslation } from "react-i18next";

import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { useOpenParam } from "@/lib/createParam";
import { IncidentSheet } from "@/ransomware/IncidentSheet";
import {
  type Incident,
  type IncidentState,
  isOpen,
  LEVEL_TONE,
  reasonText,
  STATE_TONE,
  stateOf,
  useIncidents,
} from "@/ransomware/ransomware";

/** 인시던트의 상태 칩. 까닭과 할 일은 설명에 */
export function StateChip({ incident }: { incident: Incident }) {
  const { t } = useTranslation();
  const state: IncidentState = stateOf(incident);
  return (
    <StatusChip
      tone={STATE_TONE[state]}
      busy={state === "containing"}
      hint={state !== "closed" && t(`ransomware.stateHint.${state}`)}
    >
      {t(`ransomware.state.${state}`)}
    </StatusChip>
  );
}

/** 인시던트 목록(최신부터). 이름을 누르면 기록과 복구 순서를 연다. */
export function IncidentsView({ noPolicies }: { noPolicies: boolean }) {
  const { t } = useTranslation();
  const incidents = useIncidents();
  const [openId, setOpenId] = useState<string>();
  useOpenParam(setOpenId);
  const opener = useOpener();
  const state = useTableState("ransomware-incidents");
  const rows = incidents.data ?? [];
  const opened = rows.find((i) => i.id === openId);
  const columns: Column<Incident>[] = [
    {
      id: "vm",
      header: t("ransomware.col.vm"),
      value: (i) => i.spec.vm_name,
      className: "font-medium",
      cell: (i) => (
        <button
          type="button"
          className="text-left underline-offset-4 hover:underline"
          aria-label={t("ransomware.openNamed", { name: i.spec.vm_name })}
          onClick={(e) => opener.from(e.currentTarget, () => setOpenId(i.id))}
        >
          {i.spec.vm_name}
        </button>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (i) => (isOpen(i) ? 0 : 1),
      cell: (i) => <StateChip incident={i} />,
    },
    {
      id: "level",
      header: t("ransomware.col.level"),
      value: (i) => (i.status.level === "attack" ? 0 : 1),
      cell: (i) => (
        <StatusChip
          tone={isOpen(i) ? LEVEL_TONE[i.status.level] : "neutral"}
          hint={t(`ransomware.levelHint.${i.status.level}`)}
        >
          {t(`ransomware.level.${i.status.level}`)}
        </StatusChip>
      ),
    },
    {
      id: "reason",
      header: t("ransomware.col.reason"),
      priority: 2,
      className: "whitespace-normal [overflow-wrap:anywhere]",
      cell: (i) => reasonText(t, i.status.reason),
    },
    {
      id: "opened",
      header: t("ransomware.col.opened"),
      value: (i) => i.spec.opened_at,
      cell: (i) => <Stamp time={new Date(i.spec.opened_at * 1000)} />,
    },
  ];
  const empty = t(noPolicies ? "ransomware.noPolicies" : "ransomware.noIncidents");
  return (
    <>
      <DataTable
        id="ransomware-incidents"
        label={t("ransomware.view.incidents")}
        rows={rows}
        columns={columns}
        rowId={(i) => i.id}
        rowName={(i) => i.spec.vm_name}
        query={incidents}
        state={state}
        search={(i) => i.spec.vm_name}
        empty={empty}
        emptyState={
          <EmptyState
            title={empty}
            description={t(noPolicies ? "ransomware.noPoliciesHint" : "ransomware.noIncidentsHint")}
            help="ransomwareResponse.page"
          />
        }
      />
      {opened && (
        <IncidentSheet
          incident={opened}
          onClose={() => {
            setOpenId(undefined);
            opener.back();
          }}
        />
      )}
    </>
  );
}
