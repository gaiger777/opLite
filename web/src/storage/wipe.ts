// 지울 때 데이터 지우기(계획 127-5): 풀 `wipe_on_delete`. `none`이 아닌 값은 모든 노드가 `volume-wipe`를 알 때만 받는다.
import type { StoragePool } from "@/api/types";

export const VOLUME_WIPE = "volume-wipe";

export type WipeMode = "none" | "zero" | "discard";

export const WIPE_MODES: readonly WipeMode[] = ["none", "zero", "discard"];

/** 풀의 지울 때 지우기(빠지면 `none`) */
export function poolWipe(pool: StoragePool | undefined): WipeMode {
  return pool?.spec.wipe_on_delete ?? "none";
}
