// 행 메뉴의 "vCPU·메모리 변경"(계획 137): 칸마다 지금 바꿀 수 있는 범위와 못 바꾸는 까닭. 실행 중인 VM은 서버의 판단
// (`orbivisor-types/src/hotplug.rs`의 `cpu_changes`·`memory_changes`)과 같은 범위만 연다 — 그 밖의 값은 서버가 보류(다음 재시작
// 때 적용)로 남기는데, 이 대화상자는 "바로 적용"만 하므로 보내지 않고 까닭을 말한다. 꺼진 VM은 스펙만 바꾼다(다음에 켤 때).
import type { Node, Vm, VmSpec } from "@/api/types";
import { isStopped } from "@/vms/actions";
import { MAX_VCPUS, MEMORY_HOTPLUG_ALIGN_MIB, MIN_MEMORY_MIB } from "@/vms/form";
import { runningMemory, runningVcpus } from "@/vms/hotplug";

/** 번역 키와 끼울 값 */
export interface Msg {
  key: string;
  values?: Record<string, string | number>;
}

/**
 * 한 칸의 상태. `live`: 실행 중 — `min`..`max` 안에서 바로 적용. `boot`: 꺼진 VM — 스펙만 바꾼다(`max`는 스펙의 상한, 없으면
 * null). `blocked`: 지금은 바꿀 수 없음(`reason`).
 */
export type ResizeField =
  | { mode: "live" | "boot"; now: number; min: number; max: number | null; step: number }
  | { mode: "blocked"; now: number; reason: Msg };

export interface ResizeLimits {
  vcpus: ResizeField;
  memory: ResizeField;
}

const specVcpus = (spec: VmSpec) => (spec.cpu.sockets ?? 1) * spec.cpu.cores;

/** VM과 그 VM이 도는 노드(모르면 undefined — 노드 기능으로는 까닭을 좁히지 않는다)로 칸마다의 범위를 센다. */
export function resizeLimits(vm: Vm, node: Node | undefined): ResizeLimits {
  const sockets = vm.spec.cpu.sockets ?? 1;
  if (isStopped(vm)) {
    const maxMemory = vm.spec.max_memory_mib ?? null;
    return {
      vcpus: {
        mode: "boot",
        now: specVcpus(vm.spec),
        min: sockets,
        max: vm.spec.cpu.max_vcpus ?? null,
        step: sockets,
      },
      memory: {
        mode: "boot",
        now: vm.spec.memory_mib,
        min: MIN_MEMORY_MIB,
        max: maxMemory,
        // 상한이 있으면 메모리도 128 MiB 배수여야 한다(서버 `VmSpec::validate`).
        step: maxMemory === null ? 1 : MEMORY_HOTPLUG_ALIGN_MIB,
      },
    };
  }
  const hw = vm.status.hardware;
  const running = vm.spec.power === "running" && vm.status.phase === "running";
  if (!running || !hw) {
    const reason = { key: running ? "vms.resize.reason.noHardware" : "vms.reason.busy" };
    return {
      vcpus: { mode: "blocked", now: specVcpus(vm.spec), reason },
      memory: { mode: "blocked", now: vm.spec.memory_mib, reason },
    };
  }
  const pending = new Set((hw.pending ?? []).map((c) => c.field));
  const cpuNow = runningVcpus(hw).now;
  const memNow = runningMemory(hw).now;
  if (!hw.layout) {
    const reason = { key: "vms.resize.reason.noLayout" };
    return {
      vcpus: { mode: "blocked", now: cpuNow, reason },
      memory: { mode: "blocked", now: memNow, reason },
    };
  }
  return {
    vcpus: liveVcpus(hw, node, pending, cpuNow),
    memory: liveMemory(hw, node, pending, memNow),
  };
}

function liveVcpus(
  hw: NonNullable<Vm["status"]["hardware"]>,
  node: Node | undefined,
  pending: Set<string>,
  now: number,
): ResizeField {
  // 토폴로지·모델이나 상한을 바꿔 둔 채면 서버는 vCPU 수를 보지 않고 보류로 남긴다.
  if (pending.has("cpu") || pending.has("cpu.max_vcpus")) {
    return { mode: "blocked", now, reason: { key: "vms.resize.reason.cpuRestart" } };
  }
  const sockets = hw.cpu.sockets ?? 1;
  const boot = sockets * hw.cpu.cores;
  const max = hw.cpu.max_vcpus ?? boot;
  if (max <= boot) {
    // 노드가 CPU 핫플러그를 못 하면 켜도 상한이 없다(서버는 상한 자리를 만들지 않는다).
    const key =
      node?.status.hotplug && !node.status.hotplug.cpu
        ? "vms.resize.reason.noCpuHotplug"
        : "vms.resize.reason.noMaxVcpus";
    return { mode: "blocked", now, reason: { key } };
  }
  return { mode: "live", now, min: boot, max, step: sockets };
}

function liveMemory(
  hw: NonNullable<Vm["status"]["hardware"]>,
  node: Node | undefined,
  pending: Set<string>,
  now: number,
): ResizeField {
  if (pending.has("max_memory_mib")) {
    return { mode: "blocked", now, reason: { key: "vms.resize.reason.memoryRestart" } };
  }
  const max = hw.layout?.max_memory_mib ?? hw.memory_mib;
  if (max <= hw.memory_mib) {
    const key =
      node?.status.hotplug && !node.status.hotplug.memory
        ? "vms.resize.reason.noMemoryHotplug"
        : "vms.resize.reason.noMaxMemory";
    return { mode: "blocked", now, reason: { key } };
  }
  return { mode: "live", now, min: hw.memory_mib, max, step: MEMORY_HOTPLUG_ALIGN_MIB };
}

/** 입력한 값의 오류(번역 키와 값), 없으면 null. 막힌 칸은 보지 않는다. */
export function fieldError(
  field: ResizeField,
  input: string,
  kind: "vcpus" | "memory",
): Msg | null {
  if (field.mode === "blocked") {
    return null;
  }
  const value = Number(input);
  const whole = /^\d+$/.test(input.trim());
  if (field.mode === "live" && (!whole || value < field.min || value > field.max!)) {
    return {
      key: kind === "vcpus" ? "vms.resize.error.vcpusLive" : "vms.resize.error.memoryLive",
      values: { min: field.min, max: field.max! },
    };
  }
  if (!whole || value < field.min) {
    return kind === "vcpus"
      ? { key: "vms.resize.error.vcpusMin", values: { min: field.min } }
      : { key: "vms.resize.error.memoryMin", values: { min: field.min } };
  }
  if (field.max !== null && value > field.max) {
    return {
      key: kind === "vcpus" ? "vms.resize.error.vcpusMax" : "vms.resize.error.memoryMax",
      values: { max: field.max },
    };
  }
  if (kind === "vcpus" && value > MAX_VCPUS) {
    return { key: "vms.resize.error.vcpusHigh", values: { max: MAX_VCPUS } };
  }
  if (value % field.step !== 0) {
    return kind === "vcpus"
      ? { key: "vms.resize.error.vcpusSockets", values: { sockets: field.step } }
      : { key: "vms.resize.error.memoryAlign", values: { step: field.step } };
  }
  return null;
}

/** 새 vCPU 수(소켓 수의 배수 — 손잡이는 `cores`)와 메모리를 넣은 스펙. 다른 값은 받은 그대로다. */
export function resizedSpec(vm: Vm, vcpus: number, memory: number): VmSpec {
  const sockets = vm.spec.cpu.sockets ?? 1;
  return {
    ...vm.spec,
    cpu: { ...vm.spec.cpu, cores: vcpus / sockets },
    memory_mib: memory,
  };
}
