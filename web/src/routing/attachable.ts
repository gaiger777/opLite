import { useList } from "@/api/live";
import type { Network } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { isOverlay, isProvider, type Router, routedOf, useRouted } from "@/routing/routing";

/**
 * 라우터에 붙일 수 있는 네트워크(서버 `check_router`와 권한): 인터페이스는 오버레이 SDN, 서브넷이 있음, 다른 라우터의
 * 인터페이스가 아님, 그 네트워크의 `network.config`(라우터는 그 네트워크 모든 VM의 기본 경로를 바꾼다 — 리뷰 1 #1).
 * 외부는 서브넷이 있는 공급자 네트워크와 `network.assign`(리뷰 1 웹 M3).
 */
export function useAttachable(self?: Router) {
  const perms = usePermissions();
  const networks = useList("network");
  // 다른 라우터의 인터페이스인지는 서버의 `routed`로 본다 — 읽을 수 없는 라우터도(리뷰 2 웹 I1).
  const routed = useRouted();
  const all = networks.data ?? [];
  const assigns = (n: Network) => perms.has("network.assign", objectTarget("network", n));
  const configures = (n: Network) => perms.has("network.config", objectTarget("network", n));
  const hasSubnet = (n: Network) => (n.spec.subnets ?? []).length > 0;
  return {
    interfaces: all.filter((n) => {
      const mine = self?.spec.interfaces?.some((i) => i.network === n.name) ?? false;
      return (
        isOverlay(n) &&
        hasSubnet(n) &&
        configures(n) &&
        (mine || routedOf(routed.data, n.name) === undefined)
      );
    }),
    externals: all.filter((n) => isProvider(n) && hasSubnet(n) && assigns(n)),
  };
}
