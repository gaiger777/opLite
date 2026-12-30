// VMware 이전 계획의 상태 칩·항목 수 글(계획 72): 이전·가져오기 목록과 계획 화면이 같이 쓴다.
import { useTranslation } from "react-i18next";

import { StatusChip } from "@/components/StatusChip";
import { stateHint } from "@/stateHints/stateHint";
import type { Migration, MigrationPhase } from "@/vmware/api";

const PHASE_TONE = {
  draft: "neutral",
  running: "info",
  paused: "warning",
  finished: "success",
  cancelled: "neutral",
} as const;

/** 계획 상태 칩 */
export function MigrationPhaseChip({ phase }: { phase: MigrationPhase }) {
  const { t } = useTranslation();
  return (
    <StatusChip
      tone={PHASE_TONE[phase]}
      busy={phase === "running"}
      hint={
        phase === "draft"
          ? stateHint("vmware.phaseDraft")
          : phase === "paused"
            ? stateHint("vmware.phasePaused")
            : phase === "cancelled" && stateHint("vmware.phaseCancelled")
      }
    >
      {t(`vmware.phase.${phase}`)}
    </StatusChip>
  );
}

/** 항목 상태별 수를 짧게(`3 syncing · 1 done`) */
export function CountsText({ migration }: { migration: Migration }) {
  const { t } = useTranslation();
  const counts = Object.entries(migration.status.counts ?? {}).filter(([, n]) => n > 0);
  if (counts.length === 0) {
    return <>—</>;
  }
  return (
    <span className="text-xs text-muted-foreground">
      {counts
        .map(([state, n]) => t("vmware.countOf", { count: n, state: t(`vmware.state.${state}`) }))
        .join(" · ")}
    </span>
  );
}
