// 홈이 늦게 읽는 위젯 묶음(계획 80-5 — 첫 화면 묶음 예산): 자원 줄·노드별 현황·VM별 사용량·화면 구성 서랍·용량 여유(계획 81).
// 읽을 때 운영자 대시보드 문구(`physical.*`)도 함께 받는다 — 용량 문구(`capacityPlan.*`)는 용량 여유 위젯을 그릴 때만
// (`DashboardPage`).
export { ForecastWidget } from "@/capacity/ForecastWidget";
export { ClusterChartsWidget } from "@/dashboard/ClusterChartsWidget";
export { CustomizeDrawer } from "@/dashboard/CustomizeDrawer";
export { LinkAlertsCard } from "@/dashboard/LinkAlertsCard";
export { NodesOverview } from "@/dashboard/NodesOverview";
export { ResourcesWidget } from "@/dashboard/ResourcesWidget";
export { VmUsageWidget } from "@/dashboard/VmUsageWidget";
