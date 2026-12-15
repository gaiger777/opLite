// 네트워크 목록·상세 서랍이 함께 쓰는 순수 함수(종류·브리지 이름·MTU·브리지가 있는 노드)
import type { Network, Node } from "@/api/types";
import { DEFAULT_PROVIDER_MTU, physnetNodes } from "@/routing/routing";
import { isSdnNetwork } from "@/sdn/ips";
import { DEFAULT_SDN_MTU } from "@/sdn/sdn";

/** QEMU user 모드 NAT. 서버가 이 이름을 예약해 둔다. */
export const USER_NETWORK = "user";

/** 서버의 `DEFAULT_VXLAN_MTU`: underlay 1500에서 VXLAN 머리 50바이트를 뺀 값 */
export const DEFAULT_VXLAN_MTU = 1450;

/**
 * 서버의 `is_managed_ifname`: opld가 VXLAN 네트워크(`oplv<vni>`·`oplx<vni>`)와 physnet 연결(`oplp<h8>[obx]`)에 쓰는
 * 이름 모양이라 브리지로 쓸 수 없다.
 */
export function managedName(name: string): boolean {
  return /^opl[vx][0-9]+$/.test(name) || /^oplp[0-9a-f]{8}[obx]$/.test(name);
}

/** 서버의 `valid_ifname`(1–15바이트의 보이는 ASCII, `/`·`:` 없음, `.`·`..`가 아님)이고 관리 이름이 아님 */
export function validBridge(name: string): boolean {
  return (
    /^[\x21-\x7e]{1,15}$/.test(name) &&
    !/[/:]/.test(name) &&
    name !== "." &&
    name !== ".." &&
    !managedName(name)
  );
}

/** 노드가 알린 브리지(VXLAN·physnet 관리 이름과 OVN 통합 브리지는 뺌 — 쓸 수 없다) */
export function knownBridges(nodes: readonly Node[]): string[] {
  return [...new Set(nodes.flatMap((n) => n.status.bridges.map((b) => b.name)))]
    .filter((b) => !managedName(b) && b !== OVN_BRIDGE)
    .sort();
}

/** OVN 통합 브리지(서버의 `OVN_BRIDGE`) */
const OVN_BRIDGE = "br-int";

/** VM NIC가 붙는 브리지: `bridge`, opld가 만드는 `oplv<vni>`, SDN이면 `br-int`(서버의 `bridge_name`) */
export function bridgeName(spec: Network["spec"]): string {
  return spec.sdn ? OVN_BRIDGE : spec.vxlan ? `oplv${spec.vxlan.vni}` : (spec.bridge ?? "");
}

/** `provider`는 공급자(외부) SDN 네트워크(계획 66) */
export type Kind = "bridge" | "vxlan" | "sdn" | "provider";

export function kindOf(spec: Network["spec"]): Kind {
  return spec.sdn?.provider ? "provider" : spec.sdn ? "sdn" : spec.vxlan ? "vxlan" : "bridge";
}

/** 목록의 MTU 칸: 정하지 않았으면 종류마다 서버의 기본 */
export function mtuOf(spec: Network["spec"]): number | string {
  if (spec.sdn) {
    return spec.mtu ?? (spec.sdn.provider ? DEFAULT_PROVIDER_MTU : DEFAULT_SDN_MTU);
  }
  return spec.vxlan ? (spec.mtu ?? DEFAULT_VXLAN_MTU) : "—";
}

/**
 * 그 브리지가 있는 노드와, VLAN을 쓰는데 VLAN 필터링이 꺼진 노드. SDN 네트워크는 준비된 OVN chassis다(`br-int`는 OVS
 * 브리지라 노드의 브리지 목록에 없다 — 서버 스케줄러의 `has_sdn`). 공급자 네트워크는 그 physnet이 준비된 chassis다
 * (스케줄러 `missing_physnet`).
 */
export function bridgeNodes(network: Network, nodes: Node[]) {
  const physnet = network.spec.sdn?.provider?.physnet;
  if (physnet !== undefined) {
    return {
      having: physnetNodes(nodes, physnet).filter((n) => n.status.sdn?.chassis === "ready"),
      noVlan: [],
    };
  }
  if (isSdnNetwork(network)) {
    return { having: nodes.filter((n) => n.status.sdn?.chassis === "ready"), noVlan: [] };
  }
  const bridge = bridgeName(network.spec);
  const having = nodes.filter((n) => n.status.bridges.some((b) => b.name === bridge));
  const noVlan =
    network.spec.vlan == null
      ? []
      : having.filter((n) => !n.status.bridges.find((b) => b.name === bridge)?.vlan_filtering);
  return { having, noVlan };
}
