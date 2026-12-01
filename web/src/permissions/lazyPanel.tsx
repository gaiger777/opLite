import { lazy } from "react";

/** 권한 탭은 열 때 내려받는다(설계 §9 묶음 크기). 문구(계획 83 — 권한 주기·사용자로 확인)도 함께. */
export const PermissionsPanel = lazy(async () => {
  const [m, strings] = await Promise.all([
    import("@/permissions/PermissionsPanel"),
    import("@/inventory/strings"),
  ]);
  await strings.loadInventoryStrings();
  return { default: m.PermissionsPanel };
});
