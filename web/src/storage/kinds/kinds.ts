// 스토리지 종류 안내(계획 116 — 설계 §3): 종류마다 할 수 있는 것(비교 표)과 세 질문(노드 수 · 공유 저장 장치 · HA)으로 고르는
// 추천. 값은 스토리지 안내서(docs/guide/storage.md)와 같다. 그리기와 떨어져 있어 시험이 바로 부른다.
import type { PoolKind } from "@/storage/create/pool";

/** 비교 표의 줄 */
export const CAPABILITIES = ["shared", "ha", "snapshot", "format", "needs"] as const;
export type Capability = (typeof CAPABILITIES)[number];

/** 칸 값: 예 / 아니오 / 조건부(글 키 `poolKinds.cell.<kind>.<capability>`) / 글만 */
export type Cell = "yes" | "no" | "some" | "text";

export const TABLE: Record<PoolKind, Record<Capability, Cell>> = {
  dir: { shared: "some", ha: "some", snapshot: "yes", format: "text", needs: "text" },
  nfs: { shared: "yes", ha: "yes", snapshot: "yes", format: "text", needs: "text" },
  "lvm-thin": { shared: "no", ha: "no", snapshot: "yes", format: "text", needs: "text" },
  zfs: { shared: "no", ha: "no", snapshot: "yes", format: "text", needs: "text" },
  rbd: { shared: "yes", ha: "yes", snapshot: "yes", format: "text", needs: "text" },
  "lvm-shared": { shared: "yes", ha: "yes", snapshot: "some", format: "text", needs: "text" },
};

/** 모든 노드가 함께 보는 종류인지(그림 — 디렉터리는 공유 마운트일 때만) */
export const SHARED_KINDS: readonly PoolKind[] = ["nfs", "rbd", "lvm-shared"];

export interface Answers {
  /** 노드 수: 하나 / 둘 / 셋 이상 */
  nodes: "one" | "two" | "more";
  /** 공유 저장 장치: 없음 / NAS(NFS) / SAN(iSCSI) */
  device: "none" | "nas" | "san";
  ha: boolean;
}

export interface Advice {
  kind: PoolKind;
  /** 함께 볼 만한 다른 종류 */
  also: PoolKind[];
  /** 까닭(번역 키 `poolKinds.why.<reason>`) */
  reason: string;
}

/** 세 질문의 답 → 추천 종류와 까닭 */
export function recommend(a: Answers): Advice {
  if (a.device === "nas") return { kind: "nfs", also: [], reason: "nas" };
  if (a.device === "san") return { kind: "lvm-shared", also: [], reason: "san" };
  if (a.nodes === "one") return { kind: "lvm-thin", also: ["zfs", "dir"], reason: "single" };
  if (!a.ha) return { kind: "lvm-thin", also: ["zfs", "dir"], reason: "localOk" };
  // HA인데 공유 장치가 없다: 노드 셋 이상이면 노드 디스크로 Ceph, 둘이면 공유 장치가 있어야 한다
  return a.nodes === "more"
    ? { kind: "rbd", also: [], reason: "ceph" }
    : { kind: "nfs", also: [], reason: "needDevice" };
}
