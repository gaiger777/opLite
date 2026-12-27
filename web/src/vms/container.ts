import type { Vm } from "@/api/types";

type HasContainer = { spec: Pick<Vm["spec"], "container"> };

/** 노드의 커널을 함께 쓰는 컨테이너인지(격리 "일반"). 강한 격리(계획 176)는 자기 커널로 돈다. */
export function sharesKernel(vm: HasContainer): boolean {
  return vm.spec.container != null && vm.spec.container.isolation !== "vm";
}

/** 강한 격리 컨테이너인지 */
export function strongContainer(vm: HasContainer): boolean {
  return vm.spec.container?.isolation === "vm";
}
