// VM 상세 모니터 탭의 "흐름" 보기(계획 89-8): 부품과 문구를 그 보기를 열 때 받는다(VM 상세 조각을 키우지 않게 — 사용량
// `usage/lazy.ts`와 같은 방식). 흐름 화면 조각(`flows/pages`)에서 꺼낸다 — 조각을 따로 두면 첫 화면의 조각 이름 목록이 는다.
import { lazy } from "react";

export const VmFlowsView = lazy(async () => {
  const m = await import("@/flows/pages");
  await m.loadFlowStrings();
  return { default: m.VmFlowsView };
});
