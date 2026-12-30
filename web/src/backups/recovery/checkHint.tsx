import type { CheckState } from "@/backups/recovery/points";
import { stateHint } from "@/stateHints/stateHint";

/** 통과하지 못했거나 할 일이 남은 복구 테스트의 까닭 */
export function checkHint(state: CheckState) {
  return (
    (state === "pending" || state === "failed" || state === "cancelled" || state === "kept") &&
    stateHint(`recovery.${state}`)
  );
}
