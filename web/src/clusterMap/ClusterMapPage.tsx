import InfraMap from "@/clusterMap/InfraMap";

/**
 * 큰 인프라 지도(계획 70)의 `page` 모양을 화면 머리와 함께 홀로 그린다 — 도구 띠·범례·서랍. 앱에서는 홈의 넓은 서랍
 * (`MapDrawer`, `/?map=1`)이 같은 모양을 머리 없이 쓰고, 지도 시험이 이 홀로 선 모양을 쓴다.
 */
export function ClusterMapPage() {
  return <InfraMap variant="page" />;
}
