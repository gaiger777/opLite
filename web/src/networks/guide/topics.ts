// 네트워크 쉽게 보기(다이어그램 설명)의 주제 이름. 다이어그램·문구(`NetworkGuide`)는 늦게 받는다 — 여기는 이름과 고르기만 둔다.
import type { Network } from "@/api/types";
import { type Kind, kindOf } from "@/networks/networks";
import type { ZoneKind } from "@/networks/zones";

export const GUIDE_TOPICS = [
  "overview",
  "zone",
  "bridge",
  "vlan",
  "vxlan",
  "sdn",
  "provider",
  "subnet",
  "addressing",
  "mtu",
  "securityGroup",
  "choose",
] as const;

export type GuideTopic = (typeof GUIDE_TOPICS)[number];

/** 네트워크 종류(와 VLAN 태그가 있는지)에 맞는 주제 */
export function topicOfKind(kind: Kind, tagged: boolean): GuideTopic {
  return kind === "bridge" && tagged ? "vlan" : kind;
}

/** 영역 종류(계획 107)에 맞는 주제: 오버레이는 SDN, 물리망은 외부(공급자), EVPN은 VXLAN */
export function topicOfZoneKind(kind: ZoneKind, tagged: boolean): GuideTopic {
  const same = { overlay: "sdn", physnet: "provider", evpn: "vxlan" } as const;
  return topicOfKind(kind in same ? same[kind as keyof typeof same] : (kind as Kind), tagged);
}

/** 이 네트워크에 맞는 주제. 없거나 내장 NAT(`user`)면 전체 흐름 */
export function topicOfNetwork(network: Network | undefined): GuideTopic {
  return network ? topicOfKind(kindOf(network.spec), network.spec.vlan != null) : "overview";
}
