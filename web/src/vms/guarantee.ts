import type { Vm } from "@/api/types";
import { runningMemory } from "@/vms/hotplug";

/**
 * 보장 메모리(MiB, 계획 188 — 서버 `orbivisor-types/src/reclaim.rs`와 같은 셈). `null`은 회수하지 않는 VM이다: 컨테이너, GPU, Huge
 * Page, 기밀, 무중단 이중화, 전용 CPU, 메모리 전체를 보장.
 */
export function guaranteedMib(vm: Vm): number | null {
  const { spec } = vm;
  const hw = vm.status.hardware;
  const memory = Math.max(spec.memory_mib, hw ? runningMemory(hw).now : 0);
  const huge = hw ? hw.numa?.page != null : spec.hugepages != null;
  const guarantee = spec.memory_guarantee_mib ?? Math.ceil(memory / 2);
  const never =
    spec.container != null ||
    (spec.gpus ?? []).length > 0 ||
    (hw?.pending ?? []).some((p) => p.field === "gpus") ||
    huge ||
    spec.confidential != null ||
    spec.ft != null ||
    (hw ?? spec).cpu.policy === "dedicated" ||
    guarantee >= memory;
  return never ? null : guarantee;
}
