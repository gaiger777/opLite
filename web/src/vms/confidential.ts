// 기밀 VM(계획 106 — AMD SEV-SNP·Intel TDX): 기능 이름, 기술 이름, 기술이 `ready`인 노드, 함께 쓸 수 없는 칸(서버
// `VmSpec::confidential_conflicts`와 같은 이름·차례)과 그 칸을 맞추는 폼 값. VM 만들기의 고급 서랍·VM 고치기 보안 카드·
// 칩·상세 카드가 함께 쓴다.
import type { components } from "@/api/schema";
import type { Node, Vm } from "@/api/types";
import type { VmFormValues } from "@/vms/form";

export type CvmTech = components["schemas"]["CvmTech"];

/** 서버 `node::CONFIDENTIAL_VM` — 모든 노드가 알 때만 `confidential`을 받는다(409 `cluster_upgrading`) */
export const CONFIDENTIAL_VM = "confidential-vm";

export const CVM_TECHS: readonly CvmTech[] = ["sev-snp", "tdx"];

/** 사람이 읽는 기술 이름(서버 `CvmTech::label`) */
export function techLabel(tech: CvmTech): string {
  return tech === "sev-snp" ? "SEV-SNP" : "TDX";
}

/** 노드의 한 기술 능력(`sev_snp`·`tdx`) */
export function techSupport(node: Node, tech: CvmTech) {
  const c = node.status.confidential;
  return c ? (tech === "sev-snp" ? c.sev_snp : c.tdx) : undefined;
}

/** 그 기술이 `ready`인 노드(위트니스 제외)가 있는 기술(서버의 409 `confidential_unavailable`과 같은 셈) */
export function readyTechs(nodes: readonly Node[] | null | undefined): CvmTech[] {
  return CVM_TECHS.filter((tech) =>
    (nodes ?? []).some((n) => !n.spec.witness && techSupport(n, tech)?.state === "ready"),
  );
}

/** 기밀 VM이다(스펙이 기밀이거나 기밀로 켜진 채다 — 서버 `cold_only`) */
export function isConfidential(vm: Vm): boolean {
  return vm.spec.confidential != null || vm.status.confidential != null;
}

/** 서버 `details.conflicts`의 칸 이름(차례 고정) */
export const CONFLICT_FIELDS = [
  "machine",
  "firmware",
  "secure_boot",
  "tpm",
  "gpus",
  "hugepages",
  "max_memory_mib",
  "max_vcpus",
  "cpu",
  "numa_memory",
] as const;
export type ConflictField = (typeof CONFLICT_FIELDS)[number];

/** 폼 값에서 기밀 VM과 함께 쓸 수 없는 칸(`gpus`는 GPU를 청했는지). 자동 머신(`""`)은 서버가 고르므로 세지 않는다. */
export function confidentialConflicts(v: VmFormValues, gpus = false): ConflictField[] {
  const vcpus = v.sockets * Number(v.cores);
  const bad: Record<ConflictField, boolean> = {
    machine: v.machine !== "" && v.machine !== "q35",
    firmware: v.firmware !== "uefi",
    secure_boot: v.secureBoot,
    tpm: v.tpm,
    gpus,
    hugepages: v.numa.hugepages !== "",
    max_memory_mib: v.maxMemory !== "" && Number(v.maxMemory) !== Number(v.memory),
    max_vcpus: v.maxVcpus !== "" && Number(v.maxVcpus) !== vcpus,
    cpu: v.model !== "host" || v.cpuFlags.length > 0,
    numa_memory: v.numa.memory !== "",
  };
  return CONFLICT_FIELDS.filter((f) => bad[f]);
}

/**
 * 기밀 VM을 켤 때 맞추는 칸: q35·UEFI·`host` 모델(플래그 없음), Secure Boot·TPM·핫플러그 상한·hugepages·NUMA 메모리 묶기를
 * 끈다(GPU는 부르는 쪽이 뺀다). vNUMA 모양·전용 vCPU는 그대로 둔다.
 */
export function confidentialFields(v: VmFormValues, tech: CvmTech): Partial<VmFormValues> {
  return {
    confidential: tech,
    machine: "q35",
    firmware: "uefi",
    secureBoot: false,
    tpm: false,
    maxVcpus: "",
    maxMemory: "",
    model: "host",
    cpuFlags: [],
    numa: { ...v.numa, hugepages: "", memory: "" },
  };
}

/** 긴 hex의 앞뒤 8자(`0123abcd…89abcdef`). 짧으면 그대로 */
export function shortHex(hex: string): string {
  return hex.length > 20 ? `${hex.slice(0, 8)}…${hex.slice(-8)}` : hex;
}
