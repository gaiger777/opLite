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

/** 공간의 구성원 탭과 공용의 관리자 칸(계획 102-4)도 열 때 */
export const MembersPanel = lazy(async () => {
  const [m, strings] = await Promise.all([
    import("@/inventory/MembersPanel"),
    import("@/inventory/strings"),
  ]);
  await strings.loadInventoryStrings();
  return { default: m.MembersPanel };
});

export const SharedPanel = lazy(async () => {
  const [m, strings] = await Promise.all([
    import("@/inventory/MembersPanel"),
    import("@/inventory/strings"),
  ]);
  await strings.loadInventoryStrings();
  return { default: m.SharedPanel };
});
