// 네트워크 만들기(CX-4)의 값·검사·요청(순수): 값 꼴은 옛 만들기 서랍의 칸 그대로, 요청은 그 서랍이 보내던 바이트 그대로다.
// 기본값(설계 §6): 이름 `net-N`, VXLAN VNI는 쓰인 것 다음, SDN 서브넷은 겹치지 않는 다음 /24(게이트웨이 .1, DHCP 풀 .100–.199),
// 노드에 브리지·물리 망이 하나뿐이면 그것.
import type { Network, Node } from "@/api/types";
import { nameFrom, nextFreeCidr, nextFreeVni, uniqueName } from "@/composer/suggest";
import { knownPhysnets, validPhysnet } from "@/routing/routing";
import type { Subnet } from "@/sdn/sdn";
import { emptySubnetRow, subnetErrors, type SubnetRow, subnetRow, toSubnet } from "@/sdn/subnets";
import { validName } from "@/vms/form";
import { type Kind, kindOf, managedName, USER_NETWORK, validBridge } from "@/networks/networks";

export interface NetworkForm {
  name: string;
  kind: Kind;
  bridge: string;
  vlan: string;
  vni: string;
  physnet: string;
  mtu: string;
  subnets: SubnetRow[];
  /** 폴더 id(루트는 "") */
  folder: string;
}

export type NetworkRequest = {
  name: string;
  spec: Network["spec"];
};

/** 노드가 알린 브리지(VXLAN 관리 이름은 뺌 — 쓸 수 없다) */
export function knownBridges(nodes: readonly Node[]): string[] {
  return [...new Set(nodes.flatMap((n) => n.status.bridges.map((b) => b.name)))]
    .filter((b) => !managedName(b))
    .sort();
}

/** SDN 서브넷 자동 줄: 겹치지 않는 다음 /24, 게이트웨이 .1, DHCP 풀 .100–.199 */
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

export function emptyNetwork(kind: Kind, folder: string): NetworkForm {
  return {
    name: "",
    kind,
    bridge: "",
    vlan: "",
    vni: "",
    physnet: "",
    mtu: "",
    subnets: [],
    folder,
  };
}

/** 하나뿐이면 그것 */
const only = (list: readonly string[]) => (list.length === 1 ? list[0]! : "");

/** 종류를 바꾼다: 공급자 ↔ 오버레이면 서브넷을 새로(DHCP 기본이 다름), SDN이면 비었을 때 자동 /24 */
export function withKind(
  v: NetworkForm,
  kind: Kind,
  world: { networks: readonly Network[]; nodes: readonly Node[] },
): NetworkForm {
  let subnets = (kind === "provider") !== (v.kind === "provider") ? [] : v.subnets;
  if (kind === "sdn" && subnets.length === 0) {
    const row = autoSubnet(world.networks);
    subnets = row ? [row] : [];
  }
  return {
    ...v,
    kind,
    subnets,
    vni: v.vni || String(nextFreeVni(world.networks)),
    bridge: v.bridge || only(knownBridges(world.nodes)),
    physnet: v.physnet || only(knownPhysnets([...world.nodes])),
  };
}

/** 똑똑한 첫 값: 종류는 옛 서랍 그대로(관리자 브리지, 위임자 VXLAN), 이름·VNI·브리지·물리 망은 자동 */
export function initialNetwork(
  world: { networks: readonly Network[]; nodes: readonly Node[]; bridges: boolean },
  folder: string,
): NetworkForm {
  const v = emptyNetwork(world.bridges ? "bridge" : "vxlan", folder);
  return withKind(
    { ...v, name: nameFrom("network", { taken: world.networks.map((n) => n.name) }) },
    v.kind,
    world,
  );
}

/**
 * "비슷하게 만들기"(설계 §7): 종류·브리지·VLAN·물리 망·MTU·DNS·DHCP를 베끼고, 유일 값(이름·VNI·SDN 서브넷 CIDR과
 * 게이트웨이·풀)은 다음 빈 값으로 다시 셈한다. 공급자 서브넷은 실제 망이라 그대로 두되 유동 IP 범위는 비운다.
 */
export function fromNetwork(
  source: Network,
  world: { networks: readonly Network[]; nodes: readonly Node[] },
  folder: string,
): NetworkForm {
  const kind = kindOf(source.spec);
  const s = source.spec;
  const provider = kind === "provider";
  const vlan = provider ? s.sdn?.provider?.vlan : s.vlan;
  let subnets = (s.subnets ?? []).map((x: Subnet) => subnetRow(x, provider));
  subnets = subnets.map((row) => ({ ...row, saved: false, floating: "" }));
  if (kind === "sdn") {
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
    kind,
    bridge: s.bridge ?? "",
    vlan: vlan === null || vlan === undefined ? "" : String(vlan),
    vni: String(nextFreeVni(world.networks)),
    physnet: s.sdn?.provider?.physnet ?? "",
    mtu: s.mtu ? String(s.mtu) : "",
    subnets,
    folder: s.folder ?? folder,
  };
}

/**
 * 도우미 초안(CX-12): 서버가 검사한 `POST /networks` 본문을 값으로. 준 값은 그대로(유일 값을 다시 셈하지 않는다 — 겹치면 검사가
 * 알린다), 주지 않은 칸은 그 종류의 기본값(`v`).
 */
export function networkFromRequest(
  req: NetworkRequest,
  v: NetworkForm,
  world: { networks: readonly Network[]; nodes: readonly Node[] },
): NetworkForm {
  const s = req.spec;
  const kind = kindOf(s);
  const base = kind === v.kind ? v : withKind(v, kind, world);
  const provider = kind === "provider";
  const vlan = provider ? s.sdn?.provider?.vlan : s.vlan;
  const subnets = s.subnets?.map((x: Subnet) => ({ ...subnetRow(x, provider), saved: false }));
  return {
    ...base,
    name: req.name || base.name,
    bridge: s.bridge ?? base.bridge,
    vlan: vlan === null || vlan === undefined ? base.vlan : String(vlan),
    vni: s.vxlan?.vni ? String(s.vxlan.vni) : base.vni,
    physnet: s.sdn?.provider?.physnet ?? base.physnet,
    mtu: s.mtu ? String(s.mtu) : base.mtu,
    subnets: subnets ?? base.subnets,
    folder: s.folder ?? base.folder,
  };
}

/** 숫자만 받는다(`Number`는 "0x10"·"1e3"도 읽는다). */
const inRange = (value: string, min: number, max: number) =>
  /^\d+$/.test(value) && Number(value) >= min && Number(value) <= max;

/** 옛 서랍의 검사 그대로: 칸 열쇠 → 번역 키 */
export function networkErrors(v: NetworkForm, sdnBlocked: boolean): Record<string, string> {
  const found: Record<string, string> = {};
  if (v.name === USER_NETWORK) {
    found.name = "networks.errors.reserved";
  } else if (!validName(v.name)) {
    found.name = "forms.name";
  }
  if (v.kind === "bridge") {
    if (managedName(v.bridge)) {
      found.bridge = "networks.errors.managed";
    } else if (!validBridge(v.bridge)) {
      found.bridge = "networks.errors.bridge";
    }
    if (v.vlan !== "" && !inRange(v.vlan, 1, 4094)) {
      found.vlan = "networks.errors.vlan";
    }
    return found;
  }
  if (v.kind === "vxlan" && !inRange(v.vni, 1, 16777215)) {
    found.vni = "networks.errors.vni";
  }
  if (v.mtu !== "" && !inRange(v.mtu, 1280, 9000)) {
    found.mtu = "networks.errors.mtu";
  }
  if (v.kind === "provider") {
    if (!validPhysnet(v.physnet)) {
      found.physnet = "sdn.physnet.errors.name";
    }
    if (v.vlan !== "" && !inRange(v.vlan, 1, 4094)) {
      found.vlan = "networks.errors.vlan";
    }
  }
  if (v.kind === "sdn" || v.kind === "provider") {
    if (sdnBlocked) {
      found.kind = "sdn.notReadyHint";
    }
    Object.assign(found, subnetErrors(v.subnets, v.kind === "provider"));
  }
  return found;
}

/** 옛 서랍이 보내던 `POST /networks` 본문 그대로(검사를 지난 값에만) */
export function networkRequest(v: NetworkForm): NetworkRequest {
  const { kind, bridge, vlan, vni, physnet, mtu, subnets } = v;
  const withMtu = mtu !== "" ? { mtu: Number(mtu) } : {};
  const provider = kind === "provider";
  const spec =
    kind === "bridge"
      ? { bridge, vlan: vlan === "" ? null : Number(vlan) }
      : kind === "vxlan"
        ? { vxlan: { vni: Number(vni) }, ...withMtu }
        : {
            sdn: provider
              ? { provider: { physnet, ...(vlan !== "" && { vlan: Number(vlan) }) } }
              : {},
            ...withMtu,
            ...(subnets.length > 0 && {
              subnets: subnets.map((row) => toSubnet(row, provider)),
            }),
          };
  return { name: v.name, spec: { ...spec, ...(v.folder && { folder: v.folder }) } };
}
