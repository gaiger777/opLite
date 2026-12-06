// 원격 들어가기(계획 90-4 — 설계 §7.4) 표: 이 클러스터의 화면 가운데 중계 위에서 그대로 그리는 것. 표에 없는 화면(설정·사용자·
// 감사·폴더 권한·SDN 편집·흐름·선언형·AI 도우미·마법사 …)은 "원격 웹에서 열기"로 넘긴다. `App.tsx`가 이 표로
// `/fleet/c/:remote` 아래 경로를 만들고, 범위 안의 링크는 `fleet/paths.ts`의 `scopedPath`로 범위 주소가 된다. 상세 화면의
// 탭 몫은 그 화면 곁에 있다(`REMOTE_VM_TABS` — `vms/detail/tabs.ts`, `REMOTE_NODE_TABS` — `nodes/NodeDetailPage.tsx`).
// 이 표는 첫 화면 묶음(`App.tsx`)만 읽는다 — 늦게 받는 조각이 가져오면 묶음이 갈라진다.
/** 들어가기로 그리는 화면(`App.tsx` 경로 표의 `path`, `""`은 홈) */
export const REMOTE_ROUTES = [
  "",
  "vms",
  "vms/:name",
  "vms/:name/console",
  "nodes",
  "nodes/:name",
  "storage-pools",
  "networks",
  "tasks",
  "alerts",
] as const;
