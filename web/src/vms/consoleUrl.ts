import type { Vm } from "@/api/types";

/**
 * 콘솔 WebSocket 주소. 원격 범위(계획 90-4)면 이 클러스터의 콘솔 중계다(`api/client.ts`의 `wsUrl`과 같은 꼴 — 콘솔 조각이
 * API 클라이언트 모듈을 가져오지 않게 여기서 짓는다).
 */
export function consoleUrl(vm: Vm, remote: string | null = null) {
  const scheme = window.location.protocol === "https:" ? "wss" : "ws";
  const base = remote ? `/api/v1/remotes/${encodeURIComponent(remote)}/api` : "/api/v1";
  return `${scheme}://${window.location.host}${base}/vms/${encodeURIComponent(vm.id)}/console`;
}
