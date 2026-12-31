import { useCallback } from "react";

import { usePermissions } from "@/auth/usePermissions";
import { hitVisible, navOf } from "@/layout/nav";

/**
 * 이 주소의 화면을 지금 사용자가 열 수 있는지(관리자만 여는 화면으로 가는 링크를 다른 역할에 두지 않게 — 사용자 2026-12-31). 메뉴 표에
 * 없는 주소는 열 수 있다.
 */
export function useCanOpen(): (to: string) => boolean {
  const perms = usePermissions();
  return useCallback(
    (to) => {
      const hit = navOf(to.split(/[?#]/)[0]!);
      return hit === null || hitVisible(hit, perms);
    },
    [perms],
  );
}
