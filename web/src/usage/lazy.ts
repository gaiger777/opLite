// VM 상세 모니터 탭의 "사용량" 보기(계획 87-6): 부품과 문구를 그 보기를 열 때 받는다(VM 상세 조각을 키우지 않게 — 용량
// `capacity/lazy.ts`와 같은 방식).
import { lazy } from "react";

import { loadUsageStrings } from "@/usage/strings";

export const VmUsageView = lazy(() =>
  Promise.all([import("@/usage/VmUsageView"), loadUsageStrings()]).then(([m]) => ({
    default: m.VmUsageView,
  })),
);
