// 다른 화면 안의 용량 조각(계획 81): 노드 상세의 "이 노드가 죽으면" 칸과 유지보수(비우기) 대화상자의 미리 보기. 문구와 함께
// 그릴 때 받는다(노드 화면 조각을 키우지 않게).
import { lazy } from "react";

import { loadCapacityStrings } from "@/capacity/strings";

export const NodeFailurePanel = lazy(() =>
  Promise.all([import("@/capacity/NodePanels"), loadCapacityStrings()]).then(([m]) => ({
    default: m.NodeFailurePanel,
  })),
);

export const DrainPreview = lazy(() =>
  Promise.all([import("@/capacity/NodePanels"), loadCapacityStrings()]).then(([m]) => ({
    default: m.DrainPreview,
  })),
);
