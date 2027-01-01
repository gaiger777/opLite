import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import {
  reasonText,
  useWatched,
  WATCH_TONE,
  type WatchedVm,
  watchState,
} from "@/ransomware/ransomware";

function WatchChip({ vm }: { vm: WatchedVm }) {
  const { t } = useTranslation();
  const state = watchState(vm);
  const values = vm.gap ? {} : { ...vm.writes };
  return (
    <StatusChip
      tone={WATCH_TONE[state]}
      hint={state !== "watching" && t(`ransomware.watchHint.${state}`, values)}
    >
      {t(`ransomware.watch.${state}`, values)}
    </StatusChip>
  );
}

function DecoyChip({ vm }: { vm: WatchedVm }) {
  const { t } = useTranslation();
  const decoys = vm.decoys;
  if (!decoys) {
    return "—";
  }
  return decoys.state === "placed" ? (
    <StatusChip tone="success">{t("ransomware.decoys", { count: decoys.files })}</StatusChip>
  ) : (
    <StatusChip tone="warning" hint={reasonText(t, decoys.reason)}>
      {t("ransomware.noDecoys")}
    </StatusChip>
  );
}

/** VM마다 지금 지켜보는 상태와, 지켜보지 못하면 그 까닭과 할 일 */
export function WatchView() {
  const { t } = useTranslation();
  const watched = useWatched(true);
  const state = useTableState("ransomware-vms");
  const columns: Column<WatchedVm>[] = [
    {
      id: "vm",
      header: t("ransomware.col.vm"),
      value: (v) => v.name,
      className: "font-medium",
      cell: (v) => (
        <Link to={`/vms/${v.vm}`} className="underline-offset-4 hover:underline">
          {v.name}
        </Link>
      ),
    },
    {
      id: "writes",
      header: t("ransomware.col.writes"),
      value: (v) => watchState(v),
      cell: (v) => <WatchChip vm={v} />,
    },
    {
      id: "decoys",
      header: t("ransomware.col.decoys"),
      value: (v) => v.decoys?.state ?? "",
      cell: (v) => <DecoyChip vm={v} />,
    },
    {
      id: "policy",
      header: t("ransomware.col.policy"),
      priority: 2,
      value: (v) => v.policy ?? "",
      cell: (v) => v.policy ?? "—",
    },
    {
      id: "seen",
      header: t("ransomware.col.seen"),
      priority: 3,
      value: (v) => v.seen_at ?? 0,
      cell: (v) => (v.seen_at === undefined ? "—" : <Stamp time={new Date(v.seen_at * 1000)} />),
    },
  ];
  return (
    <DataTable
      id="ransomware-vms"
      fit={{ rowHeight: 72 }}
      label={t("ransomware.view.vms")}
      rows={watched.data ?? []}
      columns={columns}
      rowId={(v) => v.vm}
      rowName={(v) => v.name}
      query={watched}
      state={state}
      search={(v) => `${v.name} ${v.policy ?? ""}`}
      empty={t("ransomware.noVms")}
    />
  );
}
