// 홈(첫 화면 묶음)이 부르는 문 하나 — 에너지 모델(`model.ts`)을 첫 화면 묶음에 끌어들이지 않게 따로 둔다.
import type { Node } from "@/api/types";

/** 전력 원천이 있는 노드가 하나라도 있다(대시보드 카드·노드 전력 구획을 보이고 `/energy`를 묻는 문) */
export function hasPower(nodes: readonly Node[] | undefined): boolean {
  return !!nodes?.some((n) => !!n.status.power?.source);
}
