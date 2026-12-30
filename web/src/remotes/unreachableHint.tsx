import type { RemoteView } from "@/remotes/remotes";
import { stateHint } from "@/stateHints/stateHint";

/** 원격에 연결되지 않은 까닭: 실패한 사유, 아직 한 번도 확인하지 않았으면 그렇다고 */
export function unreachableHint({ reachable, error, checked_at }: RemoteView["status"]) {
  if (reachable) {
    return null;
  }
  return error || checked_at
    ? stateHint("remote.unreachable", { error: error ?? "—" })
    : stateHint("remote.waiting");
}
