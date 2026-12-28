// 네트워크 만들기(CX-4, 계획 107 설계 §8.2)의 값·검사·요청(순수): 영역 → 이름 → 태그 → 주소 → 폴더. 종류는 영역이 정한다.
// 기본값: 이름 `net-N`, 고를 수 있는 영역이 하나면 그것, VXLAN VNI는 영역 범위의 빈 것(없으면 쓰인 것 다음), 주소는 vxlan·
// overlay가 DHCP + 겹치지 않는 다음 /24(게이트웨이 .1, 풀 .100–.199), bridge·physnet은 관리 안 함(물리망에는 대개 DHCP가 있다).
// 요청은 영역 꼴 `{name, zone, tag?, spec?: {subnets?, folder?, mtu?}}`(서버 107-2).
import type { Network, NetworkZone, Node } from "@/api/types";
import { nameFrom, nextFreeCidr, uniqueName } from "@/composer/suggest";
import type { Subnet } from "@/sdn/sdn";
import { emptySubnetRow, subnetErrors, type SubnetRow, subnetRow, toSubnet } from "@/sdn/subnets";
import { validName } from "@/vms/form";
import { USER_NETWORK } from "@/networks/networks";
import {
  DELEGATED_ZONE_KINDS,
  isVxlan,
  suggestVni,
  tagKind,
  tagRange,
  zoneKeyOf,
  type ZoneKind,
  zoneOf,
} from "@/networks/zones";

/** 주소 셋(설계 §8.2): 내장 DHCP로 자동 · 고정 주소(cloud-init) · 관리 안 함(서브넷 없음) */
export type Addressing = "dhcp" | "static" | "none";
export const ADDRESSINGS: readonly Addressing[] = ["dhcp", "static", "none"];

export interface NetworkForm {
  name: string;
  /** 영역 이름("" = 아직 고르지 않음) */
  zone: string;
  /** bridge·physnet은 VLAN(비우면 태그 없음), vxlan은 VNI, overlay는 쓰지 않음 */
  tag: string;
  /** vxlan·overlay만(비우면 영역·종류 기본) */
  mtu: string;
  addressing: Addressing;
  subnets: SubnetRow[];
  /** 폴더 id(루트는 "") */
  folder: string;
}

export type NetworkRequest = {
  name: string;
  zone: string;
  tag?: number;
  spec?: { subnets?: Subnet[]; folder?: string; mtu?: number };
};

export interface NetworkWorldBase {
  networks: readonly Network[];
  nodes: readonly Node[];
  zones: readonly NetworkZone[];
  /** 루트 `cluster.admin`: bridge·physnet 영역의 네트워크를 만든다 */
  bridges: boolean;
}

/** 자동 서브넷 줄: 겹치지 않는 다음 /24, 게이트웨이 .1, 할당 범위 .100–.199 */
export function autoSubnet(networks: readonly Network[]): SubnetRow | null {
  const free = nextFreeCidr(networks);
  if (!free) {
    return null;
  }
  const { cidr, gateway, pool } = free.value;
  return {
    ...emptySubnetRow(),
    cidr,
    gateway,
    pools: pool ? `${pool.start}-${pool.end}` : "",
  };
}

/** 이 사람이 네트워크를 만들 수 있는 영역(위임자는 vxlan·overlay만 — 설계 §8.2) */
export function pickableZones(world: Pick<NetworkWorldBase, "zones" | "bridges">): NetworkZone[] {
  return world.zones.filter(
    (z) => world.bridges || DELEGATED_ZONE_KINDS.includes(z.spec.backing.kind),
  );
}

export function zoneNamed(
  world: Pick<NetworkWorldBase, "zones">,
  name: string,
): NetworkZone | undefined {
  return world.zones.find((z) => z.name === name);
}

/** 고른 영역의 종류(안 골랐으면 undefined) */
export function kindIn(
  v: NetworkForm,
  world: Pick<NetworkWorldBase, "zones">,
): ZoneKind | undefined {
  return zoneNamed(world, v.zone)?.spec.backing.kind;
}

/** 종류마다 주소 기본: vxlan·overlay는 DHCP, bridge·physnet·evpn(물리망)은 관리 안 함 */
export function defaultAddressing(kind: ZoneKind): Addressing {
  return kind === "vxlan" || kind === "overlay" ? "dhcp" : "none";
}

/** 주소 셋을 바꾼다: 관리 안 함이면 서브넷을 비우고, 서브넷이 없으면 자동 /24(vxlan·overlay만 — 물리망은 실제 주소라 사람이 쓴다) */
export function withAddressing(
  v: NetworkForm,
  addressing: Addressing,
  world: NetworkWorldBase,
): NetworkForm {
  if (addressing === "none") {
    return { ...v, addressing, subnets: [] };
  }
  const kind = kindIn(v, world);
  let subnets = v.subnets;
  if (subnets.length === 0 && (kind === "vxlan" || kind === "overlay")) {
    const row = autoSubnet(world.networks);
    subnets = row ? [row] : [];
  }
  return { ...v, addressing, subnets };
}

/** 영역을 고른다: 태그는 종류마다 새로(vxlan은 VNI 제안), 주소는 종류의 기본 */
export function withZone(v: NetworkForm, zone: NetworkZone, world: NetworkWorldBase): NetworkForm {
  const kind = zone.spec.backing.kind;
  const before = kindIn(v, world);
  const tag = isVxlan(kind)
    ? String(suggestVni(zone, world.networks) ?? "")
    : before === kind
      ? v.tag
      : "";
  const mtu = isVxlan(kind) || kind === "overlay" ? v.mtu : "";
  const next = { ...v, zone: zone.name, tag: kind === "overlay" ? "" : tag, mtu };
  if (before === kind) {
    return next;
  }
  // 공급자 ↔ 그 밖: 서브넷의 DHCP 기본·유동 IP 칸이 달라 새로
  return withAddressing({ ...next, subnets: [] }, defaultAddressing(kind), world);
}

export function emptyNetwork(folder: string): NetworkForm {
  return { name: "", zone: "", tag: "", mtu: "", addressing: "none", subnets: [], folder };
}

/** 똑똑한 첫 값: 이름 자동, 고를 수 있고 쓸 수 있는 영역이 하나뿐이면 그것 */
export function initialNetwork(world: NetworkWorldBase, folder: string): NetworkForm {
  const v = {
    ...emptyNetwork(folder),
    name: nameFrom("network", { taken: world.networks.map((n) => n.name) }),
  };
  const usable = pickableZones(world).filter((z) => z.usable);
  return usable.length === 1 ? withZone(v, usable[0]!, world) : v;
}

/** 서브넷 줄에서 주소 셋을 읽는다(IPv4 DHCP가 있으면 DHCP) */
function addressingOf(rows: readonly SubnetRow[]): Addressing {
  if (rows.length === 0) {
    return "none";
  }
  return rows.some((r) => !r.cidr.includes(":") && r.dhcp) ? "dhcp" : "static";
}

/**
 * "비슷하게 만들기"(설계 §7): 영역·태그(VLAN)·MTU·DNS·주소 셋을 베끼고, 유일 값(이름·VNI·오버레이·VXLAN 서브넷 CIDR과
 * 게이트웨이·풀)은 다음 빈 값으로 다시 셈한다. 물리망(bridge·physnet·evpn) 서브넷은 실제 망이라 그대로 두되 유동 IP 범위는 비운다.
 */
export function fromNetwork(source: Network, world: NetworkWorldBase, folder: string): NetworkForm {
  const s = source.spec;
  const zone = zoneOf(source, world.zones);
  const provider = s.sdn?.provider != null;
  const vlan = provider ? s.sdn?.provider?.vlan : s.vlan;
  let subnets = (s.subnets ?? []).map((x: Subnet) => ({
    ...subnetRow(x, provider),
    saved: false,
    floating: "",
  }));
  if ((s.vxlan && !s.vxlan.evpn) || (s.sdn && !provider)) {
    const v4 = subnets.findIndex((r) => !r.cidr.includes(":"));
    const auto = autoSubnet(world.networks);
    if (v4 >= 0 && auto) {
      subnets[v4] = { ...subnets[v4]!, cidr: auto.cidr, gateway: auto.gateway, pools: auto.pools };
    }
    // IPv6 서브넷은 같은 것을 둘 수 없다 — 사람이 정한다
    subnets = subnets.filter((r) => !r.cidr.includes(":"));
  }
  return {
    name: uniqueName(
      source.name,
      world.networks.map((n) => n.name),
    ),
    zone: zone?.name ?? "",
    tag: s.vxlan
      ? String((zone && suggestVni(zone, world.networks)) ?? "")
      : vlan === null || vlan === undefined
        ? ""
        : String(vlan),
    mtu: s.mtu && (s.vxlan || (s.sdn && !provider)) ? String(s.mtu) : "",
    addressing: addressingOf(subnets),
    subnets,
    folder: s.folder ?? folder,
  };
}

/**
 * 도우미 초안(CX-12): 서버가 검사한 `POST /networks` 본문을 값으로. 영역 꼴이면 그대로, 옛 꼴(`spec`에 뒷받침 칸)이면 뒷받침
 * 칸의 영역을 찾는다. 준 값은 그대로, 주지 않은 칸은 기본값(`v`).
 */
export function networkFromRequest(
  req: { name?: string; zone?: string; tag?: number; spec?: Network["spec"] },
  v: NetworkForm,
  world: NetworkWorldBase,
): NetworkForm {
  const s = req.spec ?? {};
  const legacy = s.bridge != null || s.vxlan != null || s.sdn != null;
  const zone = req.zone
    ? zoneNamed(world, req.zone)
    : legacy
      ? world.zones.find((z) => zoneKeyOf(s) === zoneKeyOf(specOfZone(z)))
      : undefined;
  let base = zone && zone.name !== v.zone ? withZone(v, zone, world) : v;
  if (req.zone && !zone) {
    base = { ...base, zone: req.zone };
  }
  const provider = s.sdn?.provider != null || zone?.spec.backing.kind === "physnet";
  const legacyTag = s.vxlan?.vni ?? (provider ? s.sdn?.provider?.vlan : s.vlan);
  const tag = req.tag ?? legacyTag;
  const subnets = s.subnets?.map((x: Subnet) => ({ ...subnetRow(x, provider), saved: false }));
  return {
    ...base,
    name: req.name || base.name,
    tag: tag === null || tag === undefined ? base.tag : String(tag),
    mtu: s.mtu ? String(s.mtu) : base.mtu,
    ...(subnets && { subnets, addressing: addressingOf(subnets) }),
    folder: s.folder ?? base.folder,
  };
}

/** 영역 뒷받침을 네트워크 스펙 꼴로(열쇠 견주기만) */
function specOfZone(zone: NetworkZone): Network["spec"] {
  const b = zone.spec.backing;
  switch (b.kind) {
    case "bridge":
      return { bridge: b.bridge };
    case "vxlan":
      return { vxlan: { vni: 1 } };
    case "evpn":
      return { vxlan: { vni: 1, evpn: true } };
    case "overlay":
      return { sdn: {} };
    case "physnet":
      return { sdn: { provider: { physnet: b.physnet } } };
  }
}

/** 숫자만 받는다(`Number`는 "0x10"·"1e3"도 읽는다). */
const inRange = (value: string, min: number, max: number) =>
  /^\d+$/.test(value) && Number(value) >= min && Number(value) <= max;

/** 칸 열쇠 → 번역 키 */
export function networkErrors(v: NetworkForm, world: NetworkWorldBase): Record<string, string> {
  const found: Record<string, string> = {};
  if (v.name === USER_NETWORK) {
    found.name = "networks.errors.reserved";
  } else if (!validName(v.name)) {
    found.name = "forms.name";
  }
  const zone = zoneNamed(world, v.zone);
  if (!zone) {
    found.zone = "netCreate.errors.zone";
    return found;
  }
  if (!zone.usable) {
    found.zone = `zones.reason.${zone.reason ?? "sdn_not_ready"}`;
  }
  const kind = zone.spec.backing.kind;
  const tags = tagKind(kind);
  const range = tagRange(zone);
  if (tags === "vni" && !inRange(v.tag, range.start, range.end)) {
    found.tag = zone.spec.tags ? "netCreate.errors.tagRange" : "networks.errors.vni";
  } else if (tags === "vlan" && v.tag !== "" && !inRange(v.tag, range.start, range.end)) {
    found.tag = zone.spec.tags ? "netCreate.errors.tagRange" : "networks.errors.vlan";
  }
  if ((isVxlan(kind) || kind === "overlay") && v.mtu !== "" && !inRange(v.mtu, 1280, 9000)) {
    found.mtu = "networks.errors.mtu";
  }
  if (v.addressing !== "none" && v.subnets.length === 0) {
    found.subnets = "netCreate.errors.subnetNeeded";
  }
  Object.assign(found, subnetErrors(v.subnets, kind === "physnet"));
  return found;
}

/** 범위 오류 문구의 값(영역 태그 범위) */
export function tagRangeOf(v: NetworkForm, world: NetworkWorldBase): Record<string, string> {
  const zone = zoneNamed(world, v.zone);
  const { start, end } = zone ? tagRange(zone) : { start: 1, end: 4094 };
  return { start: String(start), end: String(end) };
}

/** `POST /networks` 영역 꼴 본문(검사를 지난 값에만): 서브넷 IPv4의 DHCP는 주소 셋이 정한다 */
export function networkRequest(v: NetworkForm, world: NetworkWorldBase): NetworkRequest {
  const kind = kindIn(v, world);
  const provider = kind === "physnet";
  const subnets =
    v.addressing === "none"
      ? []
      : v.subnets.map((row) => toSubnet({ ...row, dhcp: v.addressing === "dhcp" }, provider));
  const spec = {
    ...(subnets.length > 0 && { subnets }),
    ...(v.folder && { folder: v.folder }),
    ...(v.mtu !== "" && (isVxlan(kind) || kind === "overlay") && { mtu: Number(v.mtu) }),
  };
  return {
    name: v.name,
    zone: v.zone,
    ...(v.tag !== "" && kind !== "overlay" && { tag: Number(v.tag) }),
    ...(Object.keys(spec).length > 0 && { spec }),
  };
}
