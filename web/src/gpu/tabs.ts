// 노드·VM 상세의 "GPU" 탭(계획 94-8a). 탭 코드는 상세 화면 조각(이미 늦은 조각)에 함께 들고, 문구만 탭을 열 때 받는다 — 탭을 따로
// 늦은 조각으로 두면 `charts/metrics`·`useTimeRange` 같은 공용 모듈이 첫 화면 묶음에서 따로 조각으로 떨어져 나가 첫 화면이 커진다
// (94-8 합침에서 잼). 탭은 노드가 GPU를 알리거나 VM이 GPU를 청할 때만 있다 — GPU가 없는 클러스터는 문구를 받지 않는다.
import { lazy } from "react";

import { NodeGpuTab as NodeGpuTabView } from "@/gpu/NodeGpuTab";
import { VmGpuTab as VmGpuTabView } from "@/gpu/VmGpuTab";

const strings = () => import("@/gpu/strings").then((s) => s.loadGpuStrings());

export const NodeGpuTab = lazy(async () => {
  await strings();
  return { default: NodeGpuTabView };
});

export const VmGpuTab = lazy(async () => {
  await strings();
  return { default: VmGpuTabView };
});
