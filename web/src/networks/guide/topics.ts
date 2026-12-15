// 네트워크 쉽게 보기(그림 설명)의 주제 이름. 그림·문구(`NetworkGuide`)는 늦게 받는다 — 여기는 이름과 고르기만 둔다.
import type { Network } from "@/api/types";
import { type Kind, kindOf } from "@/networks/networks";

export const GUIDE_TOPICS = [
  "overview",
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

/** 이 네트워크에 맞는 주제. 없거나 내장 NAT(`user`)면 전체 그림 */
export function topicOfNetwork(network: Network | undefined): GuideTopic {
  return network ? topicOfKind(kindOf(network.spec), network.spec.vlan != null) : "overview";
}
