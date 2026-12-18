// 첫 화면 묶음이 부르는 GPU 문(계획 94-8b): 이미 받은 목록(노드·VM)만 보고 GPU 칸을 그릴지와 그 짧은 글을 정한다. 새 요청이
// 없어서 GPU가 없는 클러스터는 계획 94 전과 같은 화면·요청이다. 나머지 GPU 화면 조각은 이 파일을 빼고 늦게 받는다.
import type { Node, Vm } from "@/api/types";

/** GPU를 알린 노드가 하나라도 있다(대시보드 카드·VM 만들기 GPU 칸의 문) */
export function hasGpus(nodes: readonly Node[] | undefined): boolean {
  return !!nodes?.some((n) => (n.status.gpus?.devices?.length ?? 0) > 0);
}

/** VM이 GPU를 청했거나 받았다 */
export function vmHasGpu(vm: Vm): boolean {
  return (vm.spec.gpus?.length ?? 0) > 0 || (vm.status.gpus?.length ?? 0) > 0;
}

/** VM 목록 GPU 열의 글: 청구마다 `L40S-4Q`·`2× a100`(프로필이 없으면 풀 이름), 쉼표로 */
export function vmGpuText(vm: Vm): string {
  return (vm.spec.gpus ?? [])
    .map((g) => `${g.count > 1 ? `${g.count}× ` : ""}${g.profile ?? g.pool}`)
    .join(", ");
}

/** 모델 이름의 짧은 꼴(`NVIDIA A100 80GB PCIe` → `A100 80GB`). 모르면 장치 id */
function shortModel(model: string, id: string): string {
  const words = model
    .replace(/^(NVIDIA|AMD|Intel(\(R\))?)\s+/i, "")
    .replace(/^Data Center GPU\s+/i, "")
    .split(/\s+/)
    .filter(Boolean);
  return words.slice(0, 2).join(" ") || id;
}

/** 노드 목록 GPU 칩의 글(`2× A100 80GB · MIG`): VF는 세지 않는다. GPU가 없으면 빈 글 */
export function nodeGpuChip(node: Node): string {
  const devices = (node.status.gpus?.devices ?? []).filter((d) => !d.vf_of);
  if (devices.length === 0) {
    return "";
  }
  const count = new Map<string, number>();
  for (const d of devices) {
    const name = shortModel(d.model, d.device_id);
    count.set(name, (count.get(name) ?? 0) + 1);
  }
  const mode = devices.some((d) => d.mig?.enabled)
    ? "MIG"
    : node.status.gpus?.nvidia?.vgpu_manager ||
        devices.some((d) => d.vendor !== "nvidia" && (d.vgpu_types?.length ?? 0) > 0)
      ? "vGPU"
      : "";
  return [...[...count].map(([name, n]) => `${n}× ${name}`), mode].filter(Boolean).join(" · ");
}
