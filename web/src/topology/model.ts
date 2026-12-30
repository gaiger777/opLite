// 네트워크 구성도의 모델(2026-12-29 새 화면): 응답(`Topology`) → 통신 경로의 줄(외부 → 라우터 → 네트워크), 네트워크 안의 대상 묶음,
// 고른 항목과 이어진 것, 노드 장애의 영향. 순수 함수만 — 이름 순이라 새로 읽어도 자리가 흔들리지 않는다.
import type { Topology, TopoLb, TopoNetwork, TopoRouter, TopoVm } from "@/topology/topology";

const byName = <T extends { name: string }>(a: T, b: T) =>
  a.name < b.name ? -1 : a.name > b.name ? 1 : 0;

/** 상태 거르기의 묶음: 켜짐·꺼짐·실패·바뀌는 중 */
export type PowerGroup = "running" | "stopped" | "failed" | "busy";

export const powerGroup = (power: TopoVm["power"]): PowerGroup =>
  power === "running" || power === "stopped" || power === "failed" ? power : "busy";

/** 네트워크 이름 옆 글: CIDR, 아니면 VLAN·physnet */
export function networkDetail(n: TopoNetwork): string | undefined {
  if (n.cidrs.length > 0) {
    return n.cidrs.join(", ");
  }
  if (n.kind === "provider") {
    return n.physnet ? (n.vlan != null ? `${n.physnet}:${n.vlan}` : n.physnet) : undefined;
  }
  if (n.kind === "vlan" && n.vlan != null) {
    return `VLAN ${n.vlan}`;
  }
  return undefined;
}

export interface GraphFilter {
  /** VM·IP·유동 IP·네트워크·CIDR·라우터·LB 이름 */
  query?: string;
  network?: string;
  node?: string;
  power?: PowerGroup;
}

/**
 * 찾기·거르기: 노드·상태는 VM만 거른다. 네트워크를 고르면 그 네트워크와 그 라우터(그것을 바깥으로 쓰는 라우터도)·바깥만. 찾는 말이 있으면 맞는 VM과 그
 * 네트워크, 맞는 네트워크(·라우터·LB의 네트워크)와 그 VM, 그리고 그 길(라우터 → 바깥)만 남긴다. 거르지 않으면 같은 객체.
 */
export function filterGraph(graph: Topology, f: GraphFilter): Topology {
  const q = f.query?.trim().toLowerCase() ?? "";
  if (!q && !f.network && !f.node && !f.power) {
    return graph;
  }
  let vms = graph.vms;
  let nets = graph.networks;
  let routers = graph.routers;
  if (f.node) {
    vms = vms.filter((v) => v.node === f.node);
  }
  if (f.power) {
    vms = vms.filter((v) => powerGroup(v.power) === f.power);
  }
  const keepWithPaths = (keep: Set<string>) => {
    // 고른 네트워크를 바깥으로 쓰는 라우터도 남긴다(리뷰 2 웹 작음 7 — 공급자 네트워크로 걸러도 업링크한 라우터가 보인다).
    routers = routers
      .filter(
        (r) =>
          r.interfaces.some((id) => keep.has(id)) || (!!r.external && keep.has(r.external.network)),
      )
      .map((r) => ({ ...r, interfaces: r.interfaces.filter((id) => keep.has(id)) }));
    for (const r of routers) {
      if (r.external) {
        keep.add(r.external.network);
      }
    }
  };
  if (f.network) {
    const keep = new Set([f.network]);
    keepWithPaths(keep);
    nets = nets.filter((n) => keep.has(n.id));
    vms = vms.filter((v) => v.nics.some((nic) => nic.network === f.network));
  }
  if (q) {
    const hit = (s: string | undefined) => s !== undefined && s.toLowerCase().includes(q);
    const fipAddr = new Map<string, string[]>();
    for (const fip of graph.floating_ips) {
      if (fip.vm && fip.address) {
        fipAddr.set(fip.vm, [...(fipAddr.get(fip.vm) ?? []), fip.address]);
      }
    }
    const lbHit = graph.load_balancers.filter(
      (lb) => hit(lb.name) || hit(lb.vip) || hit(lb.external_ip),
    );
    const targets = new Set(lbHit.flatMap((lb) => lb.members.map((m) => m.vm)));
    const netHit = new Set(nets.filter((n) => hit(n.name) || n.cidrs.some(hit)).map((n) => n.id));
    for (const r of routers) {
      if (hit(r.name)) {
        r.interfaces.forEach((id) => netHit.add(id));
      }
    }
    lbHit.forEach((lb) => netHit.add(lb.network));
    const vmHit = new Set(
      vms
        .filter(
          (v) =>
            hit(v.name) ||
            targets.has(v.id) ||
            v.nics.some((nic) => nic.ips.some(hit)) ||
            (fipAddr.get(v.id) ?? []).some(hit),
        )
        .map((v) => v.id),
    );
    const keep = new Set(netHit);
    for (const v of vms) {
      if (vmHit.has(v.id)) {
        v.nics.forEach((nic) => keep.add(nic.network));
      }
    }
    // 찾은 VM으로 보내는 다른 네트워크의 로드 밸런서도 함께
    for (const lb of graph.load_balancers) {
      if (lb.members.some((m) => m.vm && vmHit.has(m.vm))) {
        keep.add(lb.network);
      }
    }
    vms = vms.filter((v) => vmHit.has(v.id) || v.nics.some((nic) => netHit.has(nic.network)));
    keepWithPaths(keep);
    nets = nets.filter((n) => keep.has(n.id));
  }
  const netIds = new Set(nets.map((n) => n.id));
  return {
    ...graph,
    networks: nets,
    routers,
    vms,
    load_balancers: graph.load_balancers.filter((l) => netIds.has(l.network)),
    floating_ips: graph.floating_ips.filter((x) => netIds.has(x.network)),
  };
}

/** 초점 보기의 대상(계획 132): 주소 `?focus=router:<id>`처럼 */

/** 네트워크가 이보다 많으면 한 줄로 줄인다. VM이 많은 것은 그 묶음만 요약한다(`PathView`의 `VmSummary`). */
const MANY_NETWORKS = 8;
export const isMany = (g: Topology) => g.networks.length > MANY_NETWORKS;

export type SelKind = "outside" | "external" | "router" | "network" | "lb" | "vm";
export interface Selection {
  kind: SelKind;
  id: string;
}
export const keyOf = (kind: SelKind, id: string) => `${kind}:${id}`;

/** 주소의 `?focus=router:<id>`. 모르는 모양이면 없다. */
export function parseSelection(value: string | null): Selection | null {
  const m = /^(outside|external|router|network|lb|vm):([0-9A-Za-z-]{1,64})$/.exec(value ?? "");
  return m ? { kind: m[1] as SelKind, id: m[2]! } : null;
}

/** 왼쪽 칸: 물리 네트워크 · 외부 연결 없음 · 볼 수 없는 물리 네트워크 · 호스트 브리지 · 빈칸(다른 것과 이어지지 않음) */
export type Outside =
  { kind: "provider"; net: TopoNetwork } | { kind: "none" | "hidden" | "bridge" | "isolated" };
export interface PathGroup {
  router: TopoRouter | null;
  networks: TopoNetwork[];
}
export interface PathBand {
  outside: Outside;
  groups: PathGroup[];
}

/**
 * 통신 경로의 줄. 라우터는 자기 물리 네트워크 옆에, 네트워크는 처음 만난 라우터 옆에 한 번만 놓는다(다른 라우터는 선으로 잇는다).
 * VM이나 로드 밸런서가 바로 붙은 물리 네트워크는 네트워크 칸에도 나온다.
 */
export function pathBands(g: Topology): PathBand[] {
  const nets = new Map([...g.networks].sort(byName).map((n) => [n.id, n]));
  const placed = new Set<string>();
  const group = (router: TopoRouter): PathGroup => {
    const own = router.interfaces.flatMap((id) => {
      const n = nets.get(id);
      if (!n || placed.has(id)) return [];
      placed.add(id);
      return [n];
    });
    return { router, networks: own.sort(byName) };
  };
  const routers = [...g.routers].sort(byName);
  const direct = new Set([
    ...g.vms.flatMap((v) => v.nics.map((nic) => nic.network)),
    ...g.load_balancers.map((l) => l.network),
  ]);
  const bands: PathBand[] = [];
  for (const net of nets.values()) {
    if (net.kind !== "provider") continue;
    const groups = routers.filter((r) => r.external?.network === net.id).map(group);
    if (direct.has(net.id)) groups.push({ router: null, networks: [net] });
    bands.push({ outside: { kind: "provider", net }, groups });
  }
  const rest = (kind: "none" | "hidden", of: TopoRouter[]) => {
    if (of.length > 0) bands.push({ outside: { kind }, groups: of.map(group) });
  };
  rest(
    "hidden",
    routers.filter((r) => r.external && !nets.has(r.external.network)),
  );
  rest(
    "none",
    routers.filter((r) => !r.external),
  );
  const loose = [...nets.values()].filter((n) => n.kind !== "provider" && !placed.has(n.id));
  const onBridge = (n: TopoNetwork) => n.kind === "bridge" || n.kind === "vlan";
  for (const kind of ["isolated", "bridge"] as const) {
    const networks = loose.filter((n) => onBridge(n) === (kind === "bridge"));
    if (networks.length > 0) {
      bands.push({ outside: { kind }, groups: [{ router: null, networks }] });
    }
  }
  return bands;
}

export interface Member {
  vm?: string;
  ip?: string;
  health: string;
}
const WORST = ["offline", "error", "missing"];

/** 로드 밸런서의 대상: 리스너마다 되풀이된 것은 하나로(가장 나쁜 상태) */
export function membersOf(lb: TopoLb): Member[] {
  const out = new Map<string, Member>();
  lb.members.forEach((m, i) => {
    const key = m.vm ?? m.ip ?? `#${i}`;
    const had = out.get(key);
    if (!had || (WORST.includes(m.health) && !WORST.includes(had.health))) out.set(key, m);
  });
  return [...out.values()];
}
export const isDown = (m: Member) => WORST.includes(m.health);

/** 네트워크마다의 VM(이름 순) */
export function vmsByNetwork(g: Topology): Map<string, TopoVm[]> {
  const out = new Map<string, TopoVm[]>();
  for (const vm of [...g.vms].sort(byName)) {
    for (const id of new Set(vm.nics.map((nic) => nic.network))) {
      const list = out.get(id);
      if (list) list.push(vm);
      else out.set(id, [vm]);
    }
  }
  return out;
}

export interface TargetGroup {
  key: string;
  lbs: TopoLb[];
  vms: TopoVm[];
  /** 이 묶음의 대상 모두(로드 밸런서마다 본 상태 가운데 나쁜 것) */
  members: Member[];
  /** 볼 수 있는 VM이 아닌 대상(주소로 적은 것, 볼 권한이 없는 것) */
  others: Member[];
}

/** 이 네트워크의 로드 밸런서가 라우터를 거쳐 보내는 다른 네트워크 */
export interface Away {
  net: TopoNetwork;
  lbs: TopoLb[];
  members: Member[];
}

/** 네트워크 하나의 안 */
export interface Inside {
  /** 이 네트워크에 VIP가 있는 로드 밸런서 */
  lbs: TopoLb[];
  /** 다른 네트워크에 있으면서 이 네트워크의 VM으로 보내는 로드 밸런서 */
  incoming: TopoLb[];
  /** 같은 로드 밸런서들의 대상이 되는 것끼리 한 묶음 */
  groups: TargetGroup[];
  away: Away[];
  /** 어느 로드 밸런서의 대상도 아닌 VM */
  direct: TopoVm[];
}

/** 두 네트워크를 잇는 라우터 */
export const routerBetween = (g: Topology, a: string, b: string): TopoRouter | undefined =>
  g.routers.find((r) => r.interfaces.includes(a) && r.interfaces.includes(b));

/**
 * 대상 VM이 있는 네트워크: 대상 주소를 가진 NIC의 것, 주소를 모르면 로드 밸런서의 네트워크, 그것과 라우터로 이어진 네트워크, 라우터를 볼 수
 * 없으면 첫 NIC의 네트워크. 서버는 같은 라우터에 붙은 네트워크의 VM을 대상으로 받는다.
 */
function targetNetwork(g: Topology, lb: TopoLb, m: Member, vm: TopoVm): string {
  const nets = vm.nics.map((nic) => nic.network);
  return (
    vm.nics.find((nic) => m.ip !== undefined && nic.ips.includes(m.ip))?.network ??
    nets.find((id) => id === lb.network) ??
    nets.find((id) => routerBetween(g, lb.network, id)) ??
    nets[0] ??
    lb.network
  );
}

/** 네트워크마다의 안. 대상 VM은 로드 밸런서가 아니라 자기가 있는 네트워크에 놓이고, 한 네트워크에 한 번만 나온다. */
export function insides(g: Topology): Map<string, Inside> {
  const nets = new Map(g.networks.map((n) => [n.id, n]));
  const vms = new Map(g.vms.map((v) => [v.id, v]));
  const out = new Map<string, Inside>(
    g.networks.map((n) => [n.id, { lbs: [], incoming: [], groups: [], away: [], direct: [] }]),
  );
  const targets = new Map<string, Map<string, { lbs: TopoLb[]; vm?: TopoVm; member: Member }>>();
  for (const lb of g.load_balancers) {
    const home = out.get(lb.network);
    if (!home) continue;
    home.lbs.push(lb);
    membersOf(lb).forEach((m, i) => {
      const vm = m.vm ? vms.get(m.vm) : undefined;
      const at = vm ? targetNetwork(g, lb, m, vm) : lb.network;
      const net = nets.get(at);
      // 거르기로 빠진 네트워크의 VM은 주소로만
      const seen = net && vm;
      const id = seen ? at : lb.network;
      const here = targets.get(id) ?? new Map();
      targets.set(id, here);
      const key = m.vm ?? m.ip ?? `${lb.id}#${i}`;
      const had = here.get(key);
      if (had) {
        had.lbs.push(lb);
        if (isDown(m)) had.member = m;
      } else here.set(key, { lbs: [lb], vm: seen ? vm : undefined, member: m });
      if (!seen || at === lb.network) return;
      const there = out.get(at)!;
      if (!there.incoming.includes(lb)) there.incoming.push(lb);
      let away = home.away.find((x) => x.net === net);
      if (!away) home.away.push((away = { net, lbs: [], members: [] }));
      if (!away.lbs.includes(lb)) away.lbs.push(lb);
      const same = away.members.findIndex((x) => x.vm === m.vm);
      if (same < 0) away.members.push(m);
      else if (isDown(m)) away.members[same] = m;
    });
  }
  const on = vmsByNetwork(g);
  for (const [id, inside] of out) {
    const here = targets.get(id);
    inside.direct = (on.get(id) ?? []).filter((v) => !here?.has(v.id));
    const groups = new Map<string, TargetGroup>();
    for (const { lbs, vm, member } of here?.values() ?? []) {
      const key = lbs.map((l) => l.id).join("+");
      const group = groups.get(key) ?? { key, lbs, vms: [], members: [], others: [] };
      group.members.push(member);
      if (vm) group.vms.push(vm);
      else group.others.push(member);
      groups.set(key, group);
    }
    for (const group of groups.values()) group.vms.sort(byName);
    inside.groups = [...groups.values()];
  }
  return out;
}

/** VM들을 노드로 묶는다(노드 이름 순, 노드가 없는 것은 끝). 상태마다의 수도. */
export interface NodeGroup {
  /** 없으면 "" */
  node: string;
  vms: TopoVm[];
  counts: Record<PowerGroup, number>;
}
export const countPower = (vms: readonly TopoVm[]): Record<PowerGroup, number> => {
  const counts = { running: 0, stopped: 0, failed: 0, busy: 0 };
  for (const v of vms) counts[powerGroup(v.power)] += 1;
  return counts;
};
export function byNode(vms: readonly TopoVm[]): NodeGroup[] {
  const nodes = new Map<string, TopoVm[]>();
  for (const v of vms) {
    const node = v.node ?? "";
    nodes.set(node, [...(nodes.get(node) ?? []), v]);
  }
  return [...nodes]
    .sort(([a], [b]) => (a === "" ? 1 : b === "" ? -1 : a < b ? -1 : 1))
    .map(([node, of]) => ({ node, vms: of, counts: countPower(of) }));
}

/** 고른 항목과 통신 경로로 이어진 것의 열쇠. 그림에 없는 것을 골랐으면 null */
export function relatedTo(g: Topology, sel: Selection): Set<string> | null {
  const nets = new Set<string>();
  const vms = new Set<string>();
  const lbs = new Set<string>();
  let routers: TopoRouter[] | undefined;
  const everythingOn = () => {
    g.vms.forEach((v) => v.nics.some((nic) => nets.has(nic.network)) && vms.add(v.id));
    // 다른 네트워크에서 이 네트워크의 VM으로 보내는 로드 밸런서도
    const inside = insides(g);
    nets.forEach((id) => {
      const x = inside.get(id);
      [...(x?.lbs ?? []), ...(x?.incoming ?? [])].forEach((l) => lbs.add(l.id));
    });
  };
  switch (sel.kind) {
    case "external":
    case "router": {
      routers = g.routers.filter((r) =>
        sel.kind === "router" ? r.id === sel.id : r.external?.network === sel.id,
      );
      if (sel.kind === "router" ? routers.length === 0 : !g.networks.some((n) => n.id === sel.id))
        return null;
      if (sel.kind === "external") nets.add(sel.id);
      routers.forEach((r) => r.interfaces.forEach((id) => nets.add(id)));
      everythingOn();
      break;
    }
    case "outside": {
      const band = pathBands(g).find((b) => b.outside.kind === sel.id);
      if (!band || band.outside.kind === "provider") return null;
      routers = band.groups.flatMap((x) => x.router ?? []);
      routers.forEach((r) => r.interfaces.forEach((id) => nets.add(id)));
      band.groups.forEach((x) => x.networks.forEach((n) => nets.add(n.id)));
      everythingOn();
      break;
    }
    case "network":
      if (!g.networks.some((n) => n.id === sel.id)) return null;
      nets.add(sel.id);
      everythingOn();
      break;
    case "lb": {
      const lb = g.load_balancers.find((l) => l.id === sel.id);
      if (!lb) return null;
      lbs.add(lb.id);
      nets.add(lb.network);
      insides(g)
        .get(lb.network)
        ?.away.forEach((x) => x.lbs.includes(lb) && nets.add(x.net.id));
      lb.members.forEach((m) => m.vm && vms.add(m.vm));
      break;
    }
    case "vm": {
      const vm = g.vms.find((v) => v.id === sel.id);
      if (!vm) return null;
      vms.add(vm.id);
      vm.nics.forEach((nic) => nets.add(nic.network));
      for (const l of g.load_balancers) {
        if (!l.members.some((m) => m.vm === vm.id)) continue;
        lbs.add(l.id);
        nets.add(l.network);
      }
      break;
    }
  }
  routers ??= g.routers.filter(
    (r) =>
      r.interfaces.some((id) => nets.has(id)) || (!!r.external && r.external.network === sel.id),
  );
  const out = new Set<string>();
  for (const r of routers) {
    out.add(keyOf("router", r.id));
    if (r.external) out.add(keyOf("external", r.external.network));
  }
  for (const n of g.networks) {
    if (!nets.has(n.id)) continue;
    out.add(keyOf("network", n.id));
    if (n.kind === "provider") out.add(keyOf("external", n.id));
  }
  for (const { outside, groups } of pathBands(g)) {
    const on = groups.some(({ router, networks }) =>
      router
        ? out.has(keyOf("router", router.id))
        : networks.some((n) => out.has(keyOf("network", n.id))),
    );
    if (on && outside.kind !== "provider") out.add(keyOf("outside", outside.kind));
  }
  lbs.forEach((id) => out.add(keyOf("lb", id)));
  vms.forEach((id) => out.add(keyOf("vm", id)));
  return out;
}

/** 확인할 것: 실패한 VM, 답하지 않는 대상이 있는 로드 밸런서, 게이트웨이 노드가 없는 라우터 */
export function problemsOf(g: Topology): (Selection & { name: string })[] {
  return [
    ...g.routers
      .filter((r) => r.gateway.state === "no-candidate")
      .map((r) => ({ kind: "router" as const, id: r.id, name: r.name })),
    ...g.load_balancers
      .filter((l) => l.members.some(isDown))
      .map((l) => ({ kind: "lb" as const, id: l.id, name: l.name })),
    ...g.vms
      .filter((v) => v.power === "failed")
      .map((v) => ({ kind: "vm" as const, id: v.id, name: v.name })),
  ];
}

export interface Impact {
  vms: TopoVm[];
  /** 이 노드의 대상을 잃는 로드 밸런서: 정상 대상 수가 `before`에서 `after`로 */
  lbs: { lb: TopoLb; before: number; after: number }[];
  /** 이 노드가 게이트웨이인 라우터 */
  routers: TopoRouter[];
}

/** 노드 하나가 멈추면 곧바로 받는 영향(HA로 다시 켜지는 것은 세지 않는다) */
export function impactOf(g: Topology, node: string): Impact {
  const vms = g.vms.filter((v) => v.node === node).sort(byName);
  const lost = new Set(vms.map((v) => v.id));
  return {
    vms,
    lbs: [...g.load_balancers].sort(byName).flatMap((lb) => {
      const up = membersOf(lb).filter((m) => !isDown(m));
      const after = up.filter((m) => !(m.vm && lost.has(m.vm))).length;
      return after < up.length ? [{ lb, before: up.length, after }] : [];
    }),
    routers: g.routers.filter((r) => r.gateway.node === node).sort(byName),
  };
}
