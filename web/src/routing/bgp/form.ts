// 라우터 BGP(계획 184)의 폼과 순수 도움 함수. 서버 `RouterBgp` 검사의 흔한 것만 먼저 본다(나머지는 서버가).
import type { components } from "@/api/schema";
import { cidrFamily } from "@/security-groups/rules";
import { ipFamily, splitList } from "@/sdn/ips";

export type RouterBgp = components["schemas"]["RouterBgp"];
type BgpNeighbor = components["schemas"]["BgpNeighbor"];

/** 서버의 `MAX_NEIGHBORS`·가린 비밀번호(그대로 보내면 저장한 것을 둔다) */
export const MAX_NEIGHBORS = 4;
export const MASK = "********";

export interface NeighborForm {
  address: string;
  asn: string;
  password: string;
  bfd: boolean;
  /** 고치기 전의 이웃(가린 비밀번호를 이을 수 있는지, 설명) */
  old?: BgpNeighbor;
}

export interface BgpForm {
  asn: string;
  neighbors: NeighborForm[];
  floatingIps: boolean;
  loadBalancers: boolean;
  subnets: string[];
  accept: string;
}

export const emptyNeighbor = (): NeighborForm => ({
  address: "",
  asn: "",
  password: "",
  bfd: true,
});

export function bgpForm(bgp: RouterBgp | undefined): BgpForm {
  return {
    asn: bgp ? String(bgp.asn) : "",
    neighbors: bgp?.neighbors.map((n) => ({
      address: n.address,
      asn: String(n.asn),
      password: n.password ?? "",
      bfd: n.bfd !== false,
      old: n,
    })) ?? [emptyNeighbor()],
    floatingIps: bgp?.advertise?.floating_ips !== false,
    loadBalancers: bgp?.advertise?.load_balancers !== false,
    subnets: bgp?.advertise?.subnets ?? [],
    accept: (bgp?.accept ?? []).join(", "),
  };
}

function validAsn(text: string): boolean {
  const n = Number(text);
  return /^\d+$/.test(text.trim()) && n >= 1 && n <= 4294967294 && n !== 23456 && n !== 65535;
}

/** AS 번호와 이웃: 칸(`asn`·`<이웃 순번>.<칸>`)마다의 오류 키 */
export function peeringErrors(form: Pick<BgpForm, "asn" | "neighbors">): Record<string, string> {
  const errors: Record<string, string> = {};
  const fail = (field: string, key: string) => {
    errors[field] ??= `routerBgp.errors.${key}`;
  };
  if (!validAsn(form.asn)) {
    fail("asn", "asn");
  }
  form.neighbors.forEach((n, i) => {
    const address = n.address.trim();
    if (ipFamily(address) === undefined) {
      fail(`${i}.address`, "address");
    } else if (form.neighbors.slice(0, i).some((o) => o.address.trim() === address)) {
      fail(`${i}.address`, "duplicate");
    }
    if (!validAsn(n.asn)) {
      fail(`${i}.asn`, "asn");
    }
    if (n.password === MASK && (address !== n.old?.address || Number(n.asn) !== n.old.asn)) {
      fail(`${i}.password`, "passwordAgain");
    } else if (!/^[!-~]{0,80}$/.test(n.password)) {
      fail(`${i}.password`, "password");
    }
  });
  return errors;
}

/** 칸(`accept`와 `peeringErrors`의 것)마다의 오류 키 */
export function bgpErrors(form: BgpForm): Record<string, string> {
  const errors = peeringErrors(form);
  if (splitList(form.accept).some((c) => cidrFamily(c) === undefined)) {
    errors.accept = "routerBgp.errors.accept";
  }
  return errors;
}

/** 검사를 넘은 이웃 칸들 */
export function toNeighbors(neighbors: readonly NeighborForm[]): BgpNeighbor[] {
  return neighbors.map((n) => ({
    address: n.address.trim(),
    asn: Number(n.asn),
    ...(n.password !== "" && { password: n.password }),
    ...(!n.bfd && { bfd: false }),
    ...(n.old?.description && { description: n.old.description }),
  }));
}

/** 검사를 넘은 폼의 `RouterBgp` */
export function toBgp(form: BgpForm): RouterBgp {
  return {
    asn: Number(form.asn),
    neighbors: toNeighbors(form.neighbors),
    advertise: {
      ...(!form.floatingIps && { floating_ips: false }),
      ...(!form.loadBalancers && { load_balancers: false }),
      subnets: form.subnets,
    },
    accept: splitList(form.accept),
  };
}

/** 이웃 `n`에 넣을 설정의 예(FRR·IOS 꼴). `ips`는 라우터의 외부 주소다. 비밀번호는 싣지 않는다. */
export function peerExample(bgp: RouterBgp, n: BgpNeighbor, ips: readonly string[]): string {
  const peer = ips.find((ip) => ipFamily(ip) === ipFamily(n.address));
  if (!peer) {
    return "";
  }
  const lines = [
    `router bgp ${n.asn}`,
    ` neighbor ${peer} remote-as ${bgp.asn}`,
    ...(n.bfd !== false ? [` neighbor ${peer} bfd`] : []),
    ...(n.password ? [` neighbor ${peer} password <password>`] : []),
  ];
  if (ipFamily(peer) === 6) {
    lines.push(" address-family ipv6 unicast", `  neighbor ${peer} activate`);
  }
  return lines.join("\n");
}
