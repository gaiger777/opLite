// 폼에서 바뀐 것(계획 85-2): 보낼 spec을 처음 값의 spec과 견줘 바뀐 필드를 고르고, 실행 중인 VM이면 저장하자마자 적용되는지
// 다음 재시작에 적용되는지 어림한다(하드웨어 서랍의 칩, 편집 화면 저장 막대의 "바뀐 것 n개"). 마지막 판단은 서버가 한다 —
// 적용하지 못한 것은 VM 화면의 "다음 재시작 때 적용할 변경"에 남는다.
import type { Vm, VmSpec } from "@/api/types";
import { isStopped } from "@/vms/actions";
import { toSpec, type VmFormValues } from "@/vms/form";
import type { FormStep } from "@/vms/form/steps";
import { deviceMode } from "@/vms/hotplug";

/**
 * 변경이 언제 적용되는지: `now` 저장하자마자, `restart` 다음 재시작(전원 껐다 켜기) 때, `boot` 멈춘 VM — 저장되고 다음에 켤 때.
 */
export type Apply = "now" | "restart" | "boot";

export interface FormChange {
  /** spec의 필드(`memory_mib`) — 이름은 `vms.change.<field>` */
  field: string;
  step: FormStep;
  apply: Apply;
}

/** spec 필드 → 그것을 고치는 구획 */
const STEP_OF: Record<string, FormStep> = {
  cpu: "general",
  memory_mib: "general",
  max_memory_mib: "general",
  memory_guarantee_mib: "general",
  numa: "general",
  hugepages: "general",
  firmware: "general",
  machine: "general",
  node: "general",
  restart: "general",
  ha: "general",
  placement: "general",
  container: "general",
  disks: "disks",
  nics: "nics",
  cdroms: "cdroms",
  boot: "boot",
  tpm: "security",
  secure_boot: "security",
  hardened: "security",
  confidential: "security",
  guest_agent: "agent",
  cloud_init: "cloudInit",
  snapshot_schedule: "schedule",
  replication: "replication",
};

/** 켜진 채로 곧바로 적용되는 설정(하드웨어가 아닌 것) */
const SETTINGS = [
  "node",
  "restart",
  "ha",
  "placement",
  "memory_guarantee_mib",
  "snapshot_schedule",
  "replication",
];

const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

/** 부팅 순서만 뺀 장치 목록(순서는 "부팅 순서"로 따로 센다) */
function devices<T extends { boot_order?: number | null }>(list: readonly T[] | undefined) {
  return (list ?? []).map((d) => ({ ...d, boot_order: undefined }));
}
function orders(spec: VmSpec) {
  // 순서가 있는 장치만(디스크는 볼륨 이름, CD는 드라이브 번호로) — 장치를 더한 것이 순서 변경으로 세이지 않게
  return [
    (spec.disks ?? []).flatMap((d) => (d.boot_order == null ? [] : [[d.volume, d.boot_order]])),
    (spec.cdroms ?? []).flatMap((c, i) => (c.boot_order == null ? [] : [[i, c.boot_order]])),
  ];
}

/**
 * 이 필드의 변경이 언제 적용되는지. 실행 중인 VM의 vCPU·메모리는 서버의 판단(`orbivisor-types/src/hotplug.rs`의
 * `cpu_changes`·`memory_changes`)을 그대로 따른다 — 노드가 핫플러그를 못 하는 것(caps)만은 여기서 모른다(그때는 서버가 보류로
 * 남긴다).
 */
function applies(vm: Vm, field: string, before: VmSpec, after: VmSpec): Apply {
  if (SETTINGS.includes(field)) {
    return "now";
  }
  if (isStopped(vm)) {
    return "boot";
  }
  const hw = vm.status.hardware;
  const layout = hw?.layout;
  const live = deviceMode(vm) === "live";
  switch (field) {
    case "cpu": {
      // 토폴로지·모델·플래그는 켤 때만 정해진다. vCPU 수는 켤 때 수 ≤ 새 수 ≤ 켤 때 정한 상한이고 상한을 함께 바꾸지 않을 때만 곧바로.
      if (!hw || !layout) return "restart";
      const restA = { ...before.cpu, cores: undefined, max_vcpus: undefined };
      const restB = { ...after.cpu, cores: undefined, max_vcpus: undefined };
      const boot = (hw.cpu.sockets ?? 1) * hw.cpu.cores;
      const max = hw.cpu.max_vcpus ?? boot;
      const want = (after.cpu.sockets ?? 1) * after.cpu.cores;
      const wantedMax = after.cpu.max_vcpus ?? want;
      const maxChanged = wantedMax !== max && (after.cpu.max_vcpus != null || max > boot);
      return same(restA, restB) && want >= boot && want <= max && !maxChanged ? "now" : "restart";
    }
    case "memory_mib": {
      // virtio-mem이 있고(상한 > 켤 때 메모리) 켤 때 메모리 ≤ 새 값 ≤ 상한, 2 MiB 단위, 상한을 함께 바꾸지 않을 때만 곧바로.
      if (!hw || !layout) return "restart";
      const max = layout.max_memory_mib ?? hw.memory_mib;
      const want = after.memory_mib;
      const wantedMax = after.max_memory_mib ?? want;
      const virtio = max > hw.memory_mib;
      const maxChanged = wantedMax !== max && (after.max_memory_mib != null || virtio);
      return virtio &&
        want >= hw.memory_mib &&
        want <= max &&
        (want - hw.memory_mib) % 2 === 0 &&
        !maxChanged
        ? "now"
        : "restart";
    }
    case "disks":
    case "nics":
      return live ? "now" : "restart";
    case "cdroms":
      // 매체 바꾸기는 켠 채로, 드라이브를 더하거나 빼면 재시작
      return (before.cdroms ?? []).length === (after.cdroms ?? []).length ? "now" : "restart";
    case "guest_agent":
      // 채널이나 Orbivisor 에이전트 포트(자동 설치·`orbivisor` 종류 — 계획 96)를 붙이거나 떼는 것만 재시작
      return (before.guest_agent == null) === (after.guest_agent == null) &&
        agentPort(before.guest_agent) === agentPort(after.guest_agent)
        ? "now"
        : "restart";
    default:
      return "restart";
  }
}

/** `base`(읽은 값)에서 `values`(지금 폼)로 바뀐 필드. 구획 차례로 준다. */
export function formChanges(
  vm: Vm,
  base: VmFormValues,
  values: VmFormValues,
  sdn: readonly boolean[] = [],
): FormChange[] {
  const power = vm.spec.power ?? "stopped";
  const before = toSpec(base, power, sdn);
  const after = toSpec(values, power, sdn);
  const a = { ...before, disks: devices(before.disks), cdroms: devices(before.cdroms) };
  const b = { ...after, disks: devices(after.disks), cdroms: devices(after.cdroms) };
  const fields = Object.keys(STEP_OF).filter((field) =>
    field === "boot"
      ? !same(orders(before), orders(after))
      : !same(a[field as keyof typeof a], b[field as keyof typeof b]),
  );
  return fields.map((field) => ({
    field,
    step: STEP_OF[field]!,
    apply: applies(vm, field, before, after),
  }));
}

/** Orbivisor 에이전트 포트를 다는 에이전트 설정인지(서버 `GuestAgentSpec::orbivisor_port`) */
function agentPort(agent: VmSpec["guest_agent"]): boolean {
  return agent != null && (agent.install === true || agent.kind === "orbivisor");
}
