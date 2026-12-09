import type { Vm } from "@/api/types";

/** VM의 vCPU 수(소켓 × 코어). VM 목록 화면 밖(홈 위젯·노드 화면)도 쓰므로 화면 조각과 떼어 둔다. */
export function vcpus(vm: Vm): number {
  return (vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores;
}
