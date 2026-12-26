// VM 만들기·고치기의 단계 목록과 프리셋(설계 §5.6). 화면 없이 시험하는 순수 함수다.
import type { components } from "@/api/schema";
import type { Vm } from "@/api/types";
import { windows11, type VmFormValues } from "@/vms/form";

/** 폼의 구획 순서(편집 화면의 구획 탭). 검토 구획은 없다 — 저장 막대의 "바뀐 것 n개"가 대신한다(계획 85-2). */
export const FORM_STEPS = [
  "general",
  "disks",
  "nics",
  "cdroms",
  "boot",
  "security",
  "agent",
  "cloudInit",
  "schedule",
  "replication",
] as const;
export type FormStep = (typeof FORM_STEPS)[number];

/** 이 VM을 고치는 구획. 컨테이너(계획 175)에는 부팅·펌웨어·CD·cloud-init이 없고 루트 볼륨은 바꾸지 않는다. */
export function formSteps(vm: Vm): readonly FormStep[] {
  return vm.spec.container ? ["general", "nics", "schedule"] : FORM_STEPS;
}

/** 입력 오류 키(`validate()`)가 있는 단계. 모르는 키는 일반이다. */
export function stepOf(key: string): FormStep {
  if (key.endsWith(".bootOrder")) {
    return "boot";
  }
  const head = key.split(".")[0];
  switch (head) {
    case "disks":
    case "nics":
    case "cdroms":
    case "replication":
      return head;
    case "ci":
      return "cloudInit";
    case "schedule":
      return "schedule";
    case "tpm":
    case "secureBoot":
    case "hardened":
    case "confidential":
      return "security";
    default:
      return "general";
  }
}

/** 단계마다 입력 오류 수 */
export function errorCounts(errors: Record<string, string>): Partial<Record<FormStep, number>> {
  const counts: Partial<Record<FormStep, number>> = {};
  for (const key of Object.keys(errors)) {
    const step = stepOf(key);
    counts[step] = (counts[step] ?? 0) + 1;
  }
  return counts;
}

/** VM 만들기의 첫 단계 "프리셋 고르기". 템플릿에서는 폼 대신 템플릿 배포로 간다. */
export const PRESETS = ["blank", "linux", "windows", "template"] as const;
export type Preset = (typeof PRESETS)[number];

/**
 * 프리셋을 폼 값에 얹는다. 프리셋이 정하는 값만 바꾸고 나머지 입력은 그대로 둔다.
 * Windows 11은 계획 59의 미리 채우기(`windows11`)이고, Linux 서버는 게스트 에이전트와 cloud-init을 켠다.
 * 빈 VM과 템플릿은 값을 바꾸지 않는다. `applied`(앞서 얹은 프리셋)가 Windows였으면
 * 그 프리셋이 바꾼 디스크 버스(SATA)와 NIC 모델(e1000e), 게스트 OS를 처음 값으로 돌린다. Windows는 `windows`의 머신(x86_64
 * `q35`·Arm `virt`)과 Secure Boot(Arm만 — 노드 펌웨어가 있을 때)로 얹는다.
 */
export function applyPreset(
  preset: Preset,
  applied: Preset,
  current: VmFormValues,
  windows: { machine: components["schemas"]["MachineType"]; secureBoot: boolean } = {
    machine: "q35",
    secureBoot: true,
  },
): VmFormValues {
  if (preset === "template" || preset === applied) {
    return current;
  }
  const base: VmFormValues =
    applied === "windows"
      ? {
          ...current,
          disks: current.disks.map((d) => (d.bus === "sata" ? { ...d, bus: "virtio-blk" } : d)),
          nics: current.nics.map((n) => (n.model === "e1000e" ? { ...n, model: "virtio" } : n)),
          guestOs: "",
        }
      : current;
  switch (preset) {
    case "windows":
      return windows11(base, windows.machine, windows.secureBoot);
    case "linux":
      return {
        ...base,
        cores: "2",
        memory: "2048",
        guestAgent: true,
        cloudInit: { ...base.cloudInit, enabled: true },
      };
    default:
      return base;
  }
}
