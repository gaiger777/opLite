// 네트워크 영역(계획 107): 영역 목록 질의와 순수 함수(영역의 종류·뒷받침 이름, 네트워크의 영역). 영역은 네트워크 스펙에 적지
// 않고 뒷받침 칸에서 셈한다(설계 §2.2 — 서버 `NetworkSpec::zone_key`·`ZoneBacking::key`와 같은 셈).
import { useQuery } from "@tanstack/react-query";

import { call, useApi } from "@/api/client";
import type { Network, NetworkZone, ZoneBacking } from "@/api/types";
import { nextFreeVni } from "@/composer/suggest";

export type ZoneKind = ZoneBacking["kind"];

/** 영역 종류(카드·칩 차례) */
export const ZONE_KINDS: readonly ZoneKind[] = ["bridge", "vxlan", "evpn", "overlay", "physnet"];

/** OVN이 있어야 하는 종류 */
export const OVN_ZONE_KINDS: readonly ZoneKind[] = ["overlay", "physnet"];

/** 노드의 커널이 터널을 만드는 종류(태그는 VNI) */
export const isVxlan = (kind: ZoneKind | undefined) => kind === "vxlan" || kind === "evpn";

/** 위임자(폴더 `network.config`)도 네트워크를 만드는 종류 — bridge·physnet은 루트 `cluster.admin`(설계 §3) */
export const DELEGATED_ZONE_KINDS: readonly ZoneKind[] = ["vxlan", "evpn", "overlay"];

export const ZONES_KEY = ["network-zones"] as const;

/**
 * 영역 목록(`GET /network-zones` — 노드 준비·네트워크 수는 서버가 셈한 보기). 사건(`network-zone`·`network`)이 오면
 * `LiveProvider`가 다시 읽는다. 읽을 수 없으면(옛 서버 404·권한) 오류다 — 화면은 영역 없이 그린다.
 */
export function useZones(enabled = true) {
  const client = useApi();
  return useQuery({
    queryKey: ZONES_KEY,
    queryFn: () => call(client.GET("/network-zones")),
    select: (list) => list.items,
    retry: false,
    enabled,
  });
}

/** 서버 `ZoneBacking::key`: `bridge/<b>`·`vxlan`·`evpn`·`overlay`·`physnet/<p>` */
export function backingKey(backing: ZoneBacking): string {
  switch (backing.kind) {
    case "bridge":
      return `bridge/${backing.bridge}`;
    case "physnet":
      return `physnet/${backing.physnet}`;
    default:
      return backing.kind;
  }
}

/** 서버 `ZoneBacking::auto_name`: `bridge-<b>`·`vxlan`·`overlay`·`physnet-<p>` */
export function autoZoneName(backing: ZoneBacking): string {
  return backingKey(backing).replace("/", "-");
}

/** 서버 `NetworkSpec::zone_key`: 네트워크 뒷받침 칸에서 영역 열쇠 */
export function zoneKeyOf(spec: Network["spec"]): string {
  if (spec.sdn) {
    return spec.sdn.provider ? `physnet/${spec.sdn.provider.physnet}` : "overlay";
  }
  return spec.vxlan ? (spec.vxlan.evpn ? "evpn" : "vxlan") : `bridge/${spec.bridge ?? ""}`;
}

/** 네트워크의 영역(없으면 — 키퍼가 아직 만들지 않았거나 읽지 못함 — undefined) */
export function zoneOf(
  network: Network,
  zones: readonly NetworkZone[] | undefined,
): NetworkZone | undefined {
  const key = zoneKeyOf(network.spec);
  return zones?.find((z) => backingKey(z.spec.backing) === key);
}

/** 그 영역의 네트워크 */
export function zoneNetworks(zone: NetworkZone, networks: readonly Network[]): Network[] {
  const key = backingKey(zone.spec.backing);
  return networks.filter((n) => zoneKeyOf(n.spec) === key);
}

/** 네트워크의 영역 종류(영역을 몰라도 스펙에서) */
export function zoneKindOf(spec: Network["spec"]): ZoneKind {
  const key = zoneKeyOf(spec);
  return (key.includes("/") ? key.slice(0, key.indexOf("/")) : key) as ZoneKind;
}

/** 뒷받침 이름(브리지·physnet 이름, VXLAN·오버레이는 없음 "") */
export function backingLabel(backing: ZoneBacking): string {
  return backing.kind === "bridge"
    ? backing.bridge
    : backing.kind === "physnet"
      ? backing.physnet
      : "";
}

/** 태그 칸이 뜻하는 것: bridge·physnet은 VLAN, vxlan·evpn은 VNI, overlay는 없음 */
export function tagKind(kind: ZoneKind): "vlan" | "vni" | null {
  return isVxlan(kind) ? "vni" : kind === "overlay" ? null : "vlan";
}

/** 태그의 범위(영역 `tags`가 없으면 종류 전체) */
export function tagRange(zone: NetworkZone): { start: number; end: number } {
  const whole = isVxlan(zone.spec.backing.kind)
    ? { start: 1, end: 16777215 }
    : { start: 1, end: 4094 };
  return zone.spec.tags ?? whole;
}

/**
 * VXLAN 영역의 VNI 제안: 영역 범위가 있으면 그 안에서 비어 있는 가장 작은 것(서버 `next_free_vni`), 없으면 쓰인 것 다음
 * (100보다 작지 않게 — 지금까지의 제안 그대로). 범위가 다 찼으면 null(서버가 409 `vni_in_use`).
 */
export function suggestVni(zone: NetworkZone, networks: readonly Network[]): number | null {
  if (!zone.spec.tags) {
    return nextFreeVni(networks);
  }
  const used = new Set(networks.flatMap((n) => (n.spec.vxlan ? [n.spec.vxlan.vni] : [])));
  for (let vni = zone.spec.tags.start; vni <= zone.spec.tags.end; vni++) {
    if (!used.has(vni)) {
      return vni;
    }
  }
  return null;
}
