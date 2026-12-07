// 홈이 늦게 읽는 위젯 묶음(계획 80-5 — 첫 화면 묶음 예산): 자원 줄·노드별 현황·VM별 사용량·용량 여유(계획 81).
// 읽을 때 운영자 대시보드 문구(`physical.*`)도 함께 받는다 — 용량 문구(`capacityPlan.*`)는 용량 여유 위젯을 그릴 때만
// (`DashboardPage`).
export { ForecastWidget } from "@/capacity/ForecastWidget";
export { ClusterChartsWidget } from "@/dashboard/ClusterChartsWidget";
export { EnergyWidget } from "@/dashboard/EnergyWidget";
export { LinkAlertsCard } from "@/dashboard/LinkAlertsCard";
export { NodesOverview } from "@/dashboard/NodesOverview";
export { ResourcesWidget } from "@/dashboard/ResourcesWidget";
export { VmUsageWidget } from "@/dashboard/VmUsageWidget";
/**
 * 대시보드 편집 모드(`?edit`): 편집에 들어갈 때 받는 조각과 편집·끌기 틀 문구. 첫 화면 묶음에 새 늦은 읽기를 더하지 않게
 * 위젯 묶음에서 연다(`DashboardPage`).
 */
export const loadEditMode = () =>
  Promise.all([
    import("@/dashboard/edit/EditMode"),
    import("@/dashboard/edit/strings").then((s) => s.loadEditStrings()),
    import("@/dnd/strings").then((s) => s.loadDndStrings()),
  ]).then(([m]) => m);
