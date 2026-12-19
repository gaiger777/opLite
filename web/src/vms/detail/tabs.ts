// VM 상세의 탭(계획 85-2 틀 T2): 개요 → 모니터 → 구성 → 기록 → 권한, 여덟 개(계획 138-2 로그 — 게스트 다음). 옛 `?tab=` 값은 새 탭으로 넘긴다 — 저장해 둔
// 링크·작업 알림의 주소가 그대로 열린다.

export const VM_TABS = [
  "overview",
  "monitor",
  "hardware",
  "recovery",
  "guest",
  "logs",
  "history",
  "permissions",
] as const;
export type VmTab = (typeof VM_TABS)[number];

/** 원격 들어가기(계획 90-4 — `fleet/remoteRoutes.ts`)의 탭: 권한 탭은 원격의 grant라 원격 웹으로 */
export const REMOTE_VM_TABS: readonly VmTab[] = [
  "overview",
  "monitor",
  "hardware",
  "recovery",
  "guest",
  "logs",
  "history",
];

/** VM이 GPU를 청하거나 쓸 때만 있는 탭(계획 94-8a — `VmDetailPage`가 하드웨어 뒤에 둔다). 옛 주소로 보지 않는다. */
export const GPU_TAB = "gpu";

/** 원본(JSON) 서랍을 여는 쿼리 */
export const RAW_PARAM = "raw";
/** "스냅샷·백업" 탭에서 백업 표로 내려가는 해시 */
export const BACKUPS_HASH = "#backups";

/** 주소의 탭. 없거나 모르는 값이면 개요 */
export function tabOf(params: URLSearchParams): VmTab {
  return VM_TABS.find((id) => id === params.get("tab")) ?? "overview";
}

/** 옛 탭 값 → 새 탭 */
const MOVED: Record<string, VmTab> = {
  summary: "overview",
  metrics: "monitor",
  snapshots: "recovery",
  backups: "recovery",
  tasks: "history",
  json: "overview",
};

/**
 * 옛 `?tab=` 주소가 갈 곳(`/vms/web?tab=recovery#backups`). 넘길 것이 없으면 `null`. 다른 쿼리(`range`·`task` …)는 그대로 둔다.
 * `console`은 콘솔 화면으로(머리 단추·개요 축소판이 탭을 대신한다), `json`은 개요 위에 원본 서랍을 연다. 모르는 값은 지운다.
 */
export function legacyTarget(name: string, search: string): string | null {
  const params = new URLSearchParams(search);
  const tab = params.get("tab");
  if (tab === null || tab === GPU_TAB || VM_TABS.some((id) => id === tab && id !== "overview")) {
    return null;
  }
  const base = `/vms/${encodeURIComponent(name)}`;
  params.delete("tab");
  if (tab === "console") {
    return `${base}/console`;
  }
  const to = MOVED[tab] ?? "overview";
  if (to !== "overview") {
    params.set("tab", to);
  }
  if (tab === "json") {
    params.set(RAW_PARAM, "1");
  }
  const query = params.toString();
  return `${base}${query ? `?${query}` : ""}${tab === "backups" ? BACKUPS_HASH : ""}`;
}
