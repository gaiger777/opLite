// 노드·VM 상세의 "GPU" 탭(계획 94-8a)은 늦게 읽는 조각이다(문구도 그때 받는다). 탭은 노드가 GPU를 알리거나 VM이 GPU를
// 청할 때만 있다 — GPU가 없는 클러스터의 상세 화면은 이 조각을 받지 않는다.
import { lazy } from "react";

export const NodeGpuTab = lazy(async () => {
  const [m] = await Promise.all([
    import("@/gpu/NodeGpuTab"),
    import("@/gpu/strings").then((s) => s.loadGpuStrings()),
  ]);
  return { default: m.NodeGpuTab };
});

export const VmGpuTab = lazy(async () => {
  const [m] = await Promise.all([
    import("@/gpu/VmGpuTab"),
    import("@/gpu/strings").then((s) => s.loadGpuStrings()),
  ]);
  return { default: m.VmGpuTab };
});
