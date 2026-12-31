// 무중단 이중화(계획 177)의 순수 도움 함수. VM 메뉴(첫 화면 묶음)가 쓰므로 작게 둔다 — 카드와 대화상자는 늦게 받는다.
import type { components } from "@/api/schema";
import type { Node, Vm } from "@/api/types";
import { clusterHas } from "@/storage/san";

export type FtStatus = components["schemas"]["FtStatus"];

/** 서버 `node::VM_FT` — 모든 노드가 알 때만 이중화를 켤 수 있다(409 `cluster_upgrading`) */
export const VM_FT = "vm-ft";

/** 서버의 `ft_api::holds`: 이중화가 켜졌거나, 껐어도 짝이나 합칠 것이 남았다. 이때 디스크·크기를 바꾸는 일은 409 `ft_active`다. */
export function holdsFt(vm: Vm): boolean {
  const ft = vm.status.ft;
  return (
    vm.spec.ft != null ||
    ft?.secondary != null ||
    ft?.overlay != null ||
    (ft?.replicas ?? []).length > 0
  );
}

/** Secondary VM이 지금 떠 있는(또는 맞추는 중인) 노드. 그 노드의 vCPU와 메모리(`ftCopyMib`)를 쓴다. */
export function ftCopyNode(vm: Vm): string | null {
  const ft = vm.status.ft;
  const kind = ft?.state.kind;
  return kind === "protected" || kind === "seeding" ? (ft?.secondary ?? null) : null;
}

/** 대기 노드가 예약하는 메모리(MiB): 체크포인트 사본까지 VM 메모리의 두 배(서버 `placement::Load`) */
export function ftCopyMib(vm: Vm): number {
  return vm.spec.memory_mib * 2;
}

/** 이중화를 켤 수 없는 클러스터의 까닭 */
export type FtBlock =
  | { why: "upgrading"; nodes: { name: string }[] }
  | { why: "nodes"; nodes: { name: string; reason?: string }[] };

/** 이 클러스터가 이중화를 켤 수 없는 까닭. 켤 수 있거나 노드를 모르면(권한 없음·읽는 중) null — 서버가 판정한다. */
export function ftBlock(nodes: readonly Node[] | null | undefined): FtBlock | null {
  if (!nodes || nodes.length === 0) {
    return null;
  }
  if (!clusterHas(nodes, VM_FT)) {
    return {
      why: "upgrading",
      nodes: nodes.filter((n) => !(n.status.features ?? []).includes(VM_FT)),
    };
  }
  if (nodes.filter((n) => n.status.ft?.ready).length >= 2) {
    return null;
  }
  return {
    why: "nodes",
    nodes: nodes
      .filter((n) => !n.status.ft?.ready)
      .map((n) => ({ name: n.name, reason: n.status.ft?.reason })),
  };
}

/** VM 메뉴의 이중화 항목: 켜져 있으면 끄기, 켤 수 있는 VM·클러스터면 켜기, 아니면 없음(까닭은 개요의 카드가 말한다) */
export function ftItem(
  vm: Vm,
  nodes: readonly Node[] | null | undefined,
): "ft-enable" | "ft-disable" | null {
  if (holdsFt(vm)) {
    return "ft-disable";
  }
  const never = vm.spec.container != null || vm.spec.template === true;
  return never || ftBlock(nodes) ? null : "ft-enable";
}
