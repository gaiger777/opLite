import { Moon } from "lucide-react";
import { useTranslation } from "react-i18next";

import { StatusChip } from "@/components/StatusChip";
import { moving, PHASE_TONE, type PowerPhase } from "@/energy/model";
import { useEnergyStrings } from "@/energy/strings";
import { stateHint } from "@/stateHints/stateHint";

/**
 * 전원 단계 칩(계획 93-7 — 대기·비우는 중·끄는 중·깨우는 중·깨우기 실패). 대기는 달 모양(오프라인 빨강과 다르게). `active`면
 * 없다. 문구는 늦게 받는다(받기 전에는 그리지 않는다).
 */
export function PhaseChip({ phase }: { phase: PowerPhase | undefined }) {
  const { t } = useTranslation();
  const ready = useEnergyStrings(!!phase && phase !== "active");
  if (!phase || phase === "active" || !ready) return null;
  return (
    <StatusChip
      tone={PHASE_TONE[phase]}
      busy={moving(phase)}
      icon={phase === "standby" ? Moon : undefined}
      data-power-phase={phase}
      hint={stateHint(`energy.${phase}`)}
    >
      {t(`energy.phase.${phase}`)}
    </StatusChip>
  );
}
