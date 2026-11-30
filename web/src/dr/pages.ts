// DR 화면(계획 76)의 늦게 읽는 조각 하나: 목록·계획·새 계획·실행은 서로 많은 것을 같이 쓰므로 한 조각으로 받는다(VMware 이전
// `migrate/pages.ts`와 같은 방식).
export { NewPlanPage, PlanPage } from "@/dr/PlanPage";
export { PlansPage } from "@/dr/PlansPage";
export { RunPage } from "@/dr/RunPage";
export { loadDrStrings } from "@/dr/strings";
