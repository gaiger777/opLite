import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { stateHint } from "@/stateHints/stateHint";

type Phase = Vm["status"]["phase"];

export const PHASE_TONE: Record<Phase, StatusTone> = {
  stopped: "neutral",
  starting: "info",
  running: "success",
  stopping: "info",
  failed: "danger",
  migrating: "info",
  // 다른 클러스터에서 옮겨 오는 중(계획 90) — 확정 전에는 이 클러스터 것이 아니다
  incoming: "info",
};

/** 바뀌는 중인 단계 */
const BUSY: ReadonlySet<Phase> = new Set(["starting", "stopping", "migrating", "incoming"]);

export function VmPhaseBadge({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const phase = vm.status.phase;
  return (
    <StatusChip
      tone={PHASE_TONE[phase]}
      busy={BUSY.has(phase)}
      data-testid="vm-phase"
      hint={
        phase === "failed" &&
        (vm.status.last_error
          ? stateHint("vm.failedWhy", { error: vm.status.last_error })
          : stateHint("vm.failed"))
      }
    >
      {t(`vms.phase.${phase}`)}
    </StatusChip>
  );
}
