// 세로 층 토폴로지 배치(설계 2026-11-30): 순수 함수 `layoutVertical(graph, opts) → VScene`. 위에서 아래로 바깥 연결(물리
// 네트워크 버스) → 라우터 카드 → 네트워크 버스 → VM 카드. 선은 모두 직교(가로·세로)이고, 화면 폭에 맞춰 배치해 세로로만 길어진다.
// 같은 입력이면 같은 그림(이름 순 — 새로 읽어도 흔들리지 않음).
import type { Topology, TopoLb, TopoNetwork, TopoRouter, TopoVm } from "@/topology/topology";

/** 원소 종류. `more`는 접힌 VM("VM N대 더"), `fold`는 펼친 네트워크의 "접기", `group`은 라우터 묶음 펼치기·접기(계획 132) */
export type ItemKind =
  "provider" | "network" | "simple" | "router" | "vm" | "lb" | "more" | "fold" | "group";

/** 색의 뜻(그리는 쪽이 디자인 토큰으로 바꾼다) */
export type Tone =
  | "provider"
  | "overlay"
  | "simple"
  | "router"
  | "running"
  | "stopped"
  | "failed"
  | "busy"
  | "online"
  | "offline"
  | "unchecked"
  | "missing"
  | "warning"
  | "lb"
  | "fip"
  | "link";

export interface VItem {
  /** 그림 안에서 하나뿐인 열쇠(`vm:<네트워크>:<VM>`처럼 — 같은 VM이 NIC마다 카드 하나) */
  key: string;
  kind: ItemKind;
  /** 가리키는 리소스 id(네트워크·라우터·VM·LB), `more`·`fold`는 그 네트워크 id, `group`은 그 라우터 id */
  id: string;
  label: string;
  tone: Tone;
  /** 누르는 상자(버스는 머리글과 줄을 덮는다) */
  x: number;
  y: number;
  w: number;
  h: number;
  /** 키보드 줄(위에서 아래로 0, 1, 2 …) */
  row: number;
  /** 버스: 줄의 시작 x·y와 글이 시작하는 x */
  busX?: number;
  busY?: number;
  textX?: number;
  /** 버스: 네트워크 */
  net?: TopoNetwork;
  /** 버스(물리): 유동 IP 수 */
  fips?: number;
  /** 카드: 매달린 네트워크 id */
  network?: string;
  /** VM 카드 */
  vm?: { ips: string[]; nics: number; node?: string; power: TopoVm["power"]; fip?: VFip };
  /** LB 카드 */
  lb?: { vip?: string; external?: string; online: number; total: number };
  /** 라우터 카드 */
  router?: {
    gateway: TopoRouter["gateway"];
    nat: string[];
    fips: number;
    lbs: number;
    interfaces: number;
    /** 접힌 라우터 묶음: 그 라우터의 네트워크 수와 그 위 VM 수(계획 132) */
    folded?: { networks: number; vms: number };
  };
  /** 버스(라우터 둘 이상에 붙은 네트워크): 붙은 라우터 수와 그림에서 이 버스 위가 아닌 라우터 이름(계획 132) */
  shared?: { count: number; others: string[] };
  /** `group`: 지금 접혔나 */
  folded?: boolean;
  /** `more`의 N */
  count?: number;
  warn?: boolean;
}

export interface VFip {
  address: string;
  tone: Tone;
}

export type LinkKind = "uplink" | "trunk" | "nic";

export interface VLink {
  key: string;
  kind: LinkKind;
  /** 꺾은선의 점(가로·세로만) */
  points: [number, number][];
  /** 이어진 두 원소의 열쇠 */
  ends: [string, string];
  tone: Tone;
  /** 점선(링크 없음). 카드 선은 마지막 가로 토막만 — 열의 등뼈는 다른 카드와 함께 쓴다 */
  dashed: boolean;
}

/** 묶음 제목(그리는 쪽이 번역) */
export interface VCaption {
  key: "outside" | "routers" | "unrouted" | "simple";
  x: number;
  y: number;
}

export interface VScene {
  /** 위에서 아래로, 같은 줄은 왼쪽부터 */
  items: VItem[];
  links: VLink[];
  captions: VCaption[];
  width: number;
  height: number;
  /** 밝히기: 원소 → 위의 것(카드 → 네트워크 → 라우터 → 물리 네트워크) */
  parents: Record<string, string[]>;
  /** 밝히기: VM id → 그 VM의 카드들, LB 카드 → 멤버 VM id */
  vmCards: Record<string, string[]>;
  lbMembers: Record<string, string[]>;
}

export interface VLayoutOptions {
  /** 그림 폭(px) */
  width: number;
  hideSimple?: boolean;
  hideVms?: boolean;
  /** 접지 않고 다 펼친 네트워크 id */
  expanded?: ReadonlySet<string>;
  /** 사용자가 고른 라우터 묶음 접기(라우터 id → 접힘). 없는 라우터는 `autoFold`대로 */
  folds?: ReadonlyMap<string, boolean>;
  /** 라우터 아래 네트워크가 `GROUP_FOLD_AT`을 넘으면 라우터 묶음을 처음부터 접는다(기본 켬) */
  autoFold?: boolean;
  /** "라우터 N개" 꼬리표를 셀 라우터(기본 그림의 라우터 — 초점 보기는 볼 수 있는 전체를 준다) */
  routersFrom?: readonly TopoRouter[];
}

/** 휴대폰: 이보다 좁으면 카드 한 열 */
export const NARROW = 560;
/** 네트워크마다 이만큼 넘는 VM은 접는다(한 열이면 `FOLD_NARROW`) */
export const FOLD_AT = 24;
export const FOLD_NARROW = 8;

/** 라우터 아래 네트워크가 이보다 많고 라우터가 둘 이상이면 라우터 묶음을 처음부터 접는다(계획 132) */
export const GROUP_FOLD_AT = 12;

export const CARD_W = 192;
export const CARD_H = 44;
export const ROUTER_H = 56;
const PAD = 12;
const LANE = 14;
const GAP_X = 16;
const GAP_Y = 10;
/** 버스 머리글(이름 줄) 높이 — 그 아래가 버스 줄 */
const HEADER = 22;
/** 버스 줄 → 첫 카드 줄 */
const BUS_GAP = 14;
/** 버스 시작 → 첫 카드(그 사이 8px에 첫 열 등뼈) */
const CARD_INDENT = 24;
/** 라우터 카드 왼쪽 → 줄기 */
const TRUNK = 18;
const CAPTION = 24;
/** 층 사이(라우터 → 네트워크, 네트워크 → 네트워크) */
const TIER_GAP = 18;
/** 묶음 사이(라우터 묶음, 바깥 → 라우터) */
const GROUP_GAP = 28;
const ROUTER_MAX_W = 460;
/** 라우터 묶음 펼치기·접기 단추(라우터 카드 오른쪽) */
const GROUP_W = 84;
const GROUP_H = 28;

const byName = <T extends { name: string }>(a: T, b: T) =>
  a.name < b.name ? -1 : a.name > b.name ? 1 : 0;

/** VM 전원 → 색 */
export function powerTone(power: TopoVm["power"]): Tone {
  switch (power) {
    case "running":
      return "running";
    case "stopped":
      return "stopped";
    case "failed":
      return "failed";
    default:
      return "busy";
  }
}

/** 상태 거르기의 묶음: 켜짐·꺼짐·실패·바뀌는 중 */
export type PowerGroup = "running" | "stopped" | "failed" | "busy";

export function memberTone(health: string): Tone {
  switch (health) {
    case "online":
      return "online";
    case "offline":
    case "error":
      return "offline";
    case "missing":
      return "missing";
    default:
      return "unchecked";
  }
}

/** LB 카드 색: 죽은 멤버가 있으면 그 색, 모두 살았으면 살아 있음, 검사가 없으면 LB 색 */
function lbTone(health: readonly string[]): Tone {
  if (health.some((h) => h === "offline" || h === "error")) {
    return "offline";
  }
  if (health.some((h) => h === "missing")) {
    return "missing";
  }
  if (health.length > 0 && health.every((h) => h === "online")) {
    return "online";
  }
  return "lb";
}

/** 버스의 둘째 글: CIDR, 아니면 종류(VLAN·physnet) */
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

const isSimple = (n: TopoNetwork) => n.kind !== "sdn" && n.kind !== "provider";

/** 글 폭 어림(px): 한글·한자는 글자 크기, 숫자·소문자는 약 0.56배, 대문자 0.66배, 좁은 글자(. , i l) 0.3배 */
export function textWidth(text: string, size: number): number {
  let w = 0;
  for (const ch of text) {
    const c = ch.codePointAt(0)!;
    w +=
      c >= 0x2e80
        ? size
        : /[mwMW@%]/.test(ch)
          ? 0.82 * size
          : /[A-Z]/.test(ch)
            ? 0.66 * size
            : /[.,:;'|!il ]/.test(ch)
              ? 0.3 * size
              : 0.56 * size;
  }
  return w;
}

/** 폭에 맞게 자른 글(넘치면 끝에 "…") */
export function clip(text: string, px: number, size: number): string {
  if (textWidth(text, size) <= px) {
    return text;
  }
  // 앞에서부터 폭을 더해 가다 "…"까지 넘는 곳에서 자른다(한 번 훑기 — 리뷰 2, 글자마다 전체 폭을 다시 세지 않는다).
  const room = px - textWidth("…", size);
  let used = 0;
  let out = "";
  for (const ch of text) {
    used += textWidth(ch, size);
    if (used > room) {
      break;
    }
    out += ch;
  }
  return out ? `${out}…` : "";
}

/**
 * 토폴로지 응답 → 세로 그림. 폭(px)이 카드 열 수를, `expanded`가 접기를 정한다.
 */
export function layoutVertical(graph: Topology, opts: VLayoutOptions): VScene {
  const width = Math.max(Math.round(opts.width), 300);
  const narrow = width < NARROW;
  const foldAt = narrow ? FOLD_NARROW : FOLD_AT;
  const items: VItem[] = [];
  const links: VLink[] = [];
  const captions: VCaption[] = [];
  const parents: Record<string, string[]> = {};
  const vmCards: Record<string, string[]> = {};
  const lbMembers: Record<string, string[]> = {};
  const addParent = (child: string, parent: string) => {
    (parents[child] ??= []).push(parent);
  };

  const shown = (n: TopoNetwork | undefined): n is TopoNetwork =>
    n !== undefined && !(opts.hideSimple && isSimple(n));
  const networks = [...graph.networks].sort(byName).filter(shown);
  const netById = new Map(networks.map((n) => [n.id, n]));
  const routers = [...graph.routers].sort(byName);
  const providers = networks.filter((n) => n.kind === "provider");
  const providerIndex = new Map(providers.map((p, i) => [p.id, i]));

  // 네트워크마다 VM(이름 순, 한 네트워크에 NIC 둘이어도 한 번). 감춰도 접힌 라우터의 VM 수는 센다.
  const vmsAll = new Map<string, TopoVm[]>();
  for (const vm of [...graph.vms].sort(byName)) {
    for (const id of new Set(vm.nics.map((nic) => nic.network))) {
      if (netById.has(id)) {
        let list = vmsAll.get(id);
        if (!list) {
          list = [];
          vmsAll.set(id, list);
        }
        list.push(vm);
      }
    }
  }
  const vmsOn = opts.hideVms ? new Map<string, TopoVm[]>() : vmsAll;
  const lbsOn = new Map<string, TopoLb[]>();
  for (const lb of [...graph.load_balancers].sort(byName)) {
    lbsOn.set(lb.network, [...(lbsOn.get(lb.network) ?? []), lb]);
  }
  // VM → 유동 IP(주소 순 첫 것), 물리 네트워크마다 유동 IP 수
  const fipOf = new Map<string, VFip>();
  const fipsOn = new Map<string, number>();
  for (const f of [...graph.floating_ips].sort((a, b) =>
    (a.address ?? a.id).localeCompare(b.address ?? b.id, undefined, { numeric: true }),
  )) {
    fipsOn.set(f.network, (fipsOn.get(f.network) ?? 0) + 1);
    if (f.vm && !fipOf.has(f.vm)) {
      fipOf.set(f.vm, {
        address: f.address ?? f.id.slice(0, 8),
        tone: f.state === "unrouted" ? "warning" : "fip",
      });
    }
  }

  const netsOfVm = new Map(graph.vms.map((v) => [v.id, new Set(v.nics.map((n) => n.network))]));
  const left = providers.length > 0 ? PAD + providers.length * LANE + 10 : PAD;
  const right = width - PAD;
  const laneX = (i: number) => PAD + 7 + i * LANE;
  let y = PAD;
  let row = 0;

  /** 버스 하나(머리글 + 줄 — 줄은 `x`부터, 글은 `textX`부터) */
  const bus = (n: TopoNetwork, x: number, textX: number): VItem => {
    const kind: ItemKind = n.kind === "provider" ? "provider" : isSimple(n) ? "simple" : "network";
    const item: VItem = {
      key: `net:${n.id}`,
      kind,
      id: n.id,
      label: n.name,
      tone: kind === "provider" ? "provider" : kind === "simple" ? "simple" : "overlay",
      x: Math.min(textX - 6, x),
      y,
      w: right - Math.min(textX - 6, x),
      h: HEADER + 6,
      row: row++,
      busX: x,
      busY: y + HEADER,
      textX,
      net: n,
      ...(kind === "provider" && { fips: fipsOn.get(n.id) ?? 0 }),
      warn: n.migration !== undefined,
    };
    items.push(item);
    return item;
  };

  /** 버스 아래 카드 격자(LB 먼저, VM, 접기). 등뼈는 열마다 카드 왼쪽 8px. 끝난 y를 돌려준다. */
  const grid = (net: VItem, busX: number): number => {
    const busY = net.busY!;
    const x0 = busX + CARD_INDENT;
    const avail = right - x0;
    const cols = narrow ? 1 : Math.max(1, Math.floor((avail + GAP_X) / (CARD_W + GAP_X)));
    const cardW = narrow ? avail : CARD_W;
    const lbs = lbsOn.get(net.id) ?? [];
    const vms = vmsOn.get(net.id) ?? [];
    const open = opts.expanded?.has(net.id) ?? false;
    const folding = vms.length > foldAt;
    const visible = folding && !open ? vms.slice(0, foldAt - 1) : vms;
    const cards: VItem[] = [];
    const base = { tone: "link" as Tone, x: 0, y: 0, w: cardW, h: CARD_H, row: 0, network: net.id };
    for (const lb of lbs) {
      const health = lb.members.map((m) => m.health);
      cards.push({
        ...base,
        key: `lb:${lb.id}`,
        kind: "lb",
        id: lb.id,
        label: lb.name,
        tone: lbTone(health),
        lb: {
          vip: lb.vip,
          external: lb.external_ip,
          online: health.filter((h) => h === "online").length,
          total: health.length,
        },
      });
    }
    for (const vm of visible) {
      cards.push({
        ...base,
        key: `vm:${net.id}:${vm.id}`,
        kind: "vm",
        id: vm.id,
        label: vm.name,
        tone: powerTone(vm.power),
        vm: {
          ips: vm.nics.filter((nic) => nic.network === net.id).flatMap((nic) => nic.ips),
          nics: vm.nics.length,
          node: vm.node,
          power: vm.power,
          fip: fipOf.get(vm.id),
        },
      });
    }
    if (folding) {
      cards.push({
        ...base,
        key: `${open ? "fold" : "more"}:${net.id}`,
        kind: open ? "fold" : "more",
        id: net.id,
        label: net.label,
        count: vms.length - visible.length,
      });
    }
    const firstRow = row;
    let bottom = busY + 6;
    cards.forEach((card, i) => {
      const col = i % cols;
      const r = Math.floor(i / cols);
      card.x = x0 + col * (cardW + GAP_X);
      card.y = busY + BUS_GAP + r * (CARD_H + GAP_Y);
      card.row = firstRow + r;
      bottom = card.y + CARD_H;
      items.push(card);
      addParent(card.key, net.key);
      if (card.kind === "vm") {
        (vmCards[card.id] ??= []).push(card.key);
      }
      const spine = card.x - GAP_X / 2;
      const mid = card.y + CARD_H / 2;
      links.push({
        key: `nic:${card.key}`,
        kind: "nic",
        points: [
          [spine, busY],
          [spine, mid],
          [card.x, mid],
        ],
        ends: [card.key, net.key],
        tone: card.kind === "vm" || card.kind === "lb" ? card.tone : "link",
        // 꺼지거나 실패한 VM, 접기 카드는 점선(링크 없음)
        dashed:
          card.kind === "more" ||
          card.kind === "fold" ||
          (card.kind === "vm" && card.tone !== "running" && card.tone !== "busy"),
      });
    });
    for (const lb of lbs) {
      lbMembers[`lb:${lb.id}`] = lb.members.flatMap((m) => (m.vm ? [m.vm] : []));
    }
    if (cards.length > 0) {
      row = firstRow + Math.ceil(cards.length / cols);
    }
    return bottom;
  };

  // 1) 바깥 연결: 물리 네트워크 버스(왼쪽 레인에서 시작), 바로 붙은 VM
  const laneTop: number[] = [];
  if (providers.length > 0) {
    captions.push({ key: "outside", x: left, y: y + 14 });
    y += CAPTION;
    providers.forEach((p, i) => {
      const item = bus(p, laneX(i), left);
      laneTop[i] = item.busY!;
      y = grid(item, left) + TIER_GAP;
    });
    y += GROUP_GAP - TIER_GAP;
  }

  // 2) 라우터 묶음: 카드, 업링크(레인 → 카드 왼쪽), 줄기 → 인터페이스 네트워크 버스
  const placed = new Set<string>();
  const routerKeysOf = new Map<string, string[]>();
  for (const r of routers) {
    for (const id of r.interfaces) {
      routerKeysOf.set(id, [...(routerKeysOf.get(id) ?? []), `router:${r.id}`]);
    }
  }
  if (routers.length > 0) {
    captions.push({ key: "routers", x: left, y: y + 14 });
    y += CAPTION;
  }
  // 라우터마다 매달 수 있는 네트워크(물리 빼고), 붙은 라우터(꼬리표 — 볼 수 있는 라우터만 셈)
  const groupNets = new Map(
    routers.map((r) => [
      r.id,
      [...new Set(r.interfaces)]
        .map((id) => netById.get(id))
        .filter((n): n is TopoNetwork => n !== undefined && n.kind !== "provider")
        .sort(byName),
    ]),
  );
  const routedCount = new Set([...groupNets.values()].flat().map((n) => n.id)).size;
  const auto = (opts.autoFold ?? true) && routers.length >= 2 && routedCount > GROUP_FOLD_AT;
  const routersOfNet = new Map<string, TopoRouter[]>();
  for (const r of [...(opts.routersFrom ?? graph.routers)].sort(byName)) {
    for (const id of new Set(r.interfaces)) {
      routersOfNet.set(id, [...(routersOfNet.get(id) ?? []), r]);
    }
  }
  const foldedNets = new Set<string>();
  const toggleW = GROUP_W + GAP_X / 2;
  for (const r of routers) {
    const nets = new Set(r.interfaces);
    const key = `router:${r.id}`;
    const warn = r.gateway.state === "no-candidate";
    const mine = groupNets.get(r.id) ?? [];
    // 접을 것: 앞의 펼친 라우터 밑에 이미 그린 것 말고(모두 그려졌으면 단추가 없다). 수는 그 라우터의 네트워크 모두.
    const own = mine.filter((n) => !placed.has(n.id));
    const folded = own.length > 0 && (opts.folds?.get(r.id) ?? auto);
    const vmsUnder = folded
      ? new Set(mine.flatMap((n) => (vmsAll.get(n.id) ?? []).map((v) => v.id))).size
      : 0;
    const roomW = right - left - (own.length > 0 ? toggleW : 0);
    const card: VItem = {
      key,
      kind: "router",
      id: r.id,
      label: r.name,
      tone: warn ? "warning" : "router",
      x: left,
      y,
      w: narrow ? roomW : Math.min(ROUTER_MAX_W, roomW),
      h: ROUTER_H,
      row: row++,
      router: {
        gateway: r.gateway,
        nat: r.external?.ips ?? [],
        fips: graph.floating_ips.filter(
          (f) => f.vm !== undefined && [...(netsOfVm.get(f.vm) ?? [])].some((id) => nets.has(id)),
        ).length,
        lbs: graph.load_balancers.filter((l) => nets.has(l.network)).length,
        interfaces: r.interfaces.length,
        ...(folded && { folded: { networks: mine.length, vms: vmsUnder } }),
      },
      warn,
    };
    items.push(card);
    if (own.length > 0) {
      const toggle: VItem = {
        key: `group:${r.id}`,
        kind: "group",
        id: r.id,
        label: r.name,
        tone: "router",
        x: card.x + card.w + GAP_X / 2,
        y: y + (ROUTER_H - GROUP_H) / 2,
        w: GROUP_W,
        h: GROUP_H,
        row: card.row,
        folded,
      };
      items.push(toggle);
      addParent(toggle.key, key);
    }
    const p = r.external ? providerIndex.get(r.external.network) : undefined;
    if (p !== undefined) {
      const mid = y + ROUTER_H / 2;
      links.push({
        key: `uplink:${r.id}`,
        kind: "uplink",
        points: [
          [laneX(p), laneTop[p]!],
          [laneX(p), mid],
          [left, mid],
        ],
        ends: [key, `net:${providers[p]!.id}`],
        tone: "provider",
        dashed: false,
      });
      addParent(key, `net:${providers[p]!.id}`);
    }
    const top = y + ROUTER_H;
    y = top;
    const trunkX = left + TRUNK;
    if (folded) {
      own.forEach((n) => foldedNets.add(n.id));
    }
    // 여러 라우터에 붙은 네트워크는 펼친 첫 라우터 밑에 한 번(계획 132 — 다른 라우터 수는 꼬리표)
    for (const n of folded ? [] : own) {
      placed.add(n.id);
      y += TIER_GAP;
      const item = bus(n, trunkX, trunkX + 12);
      const on = routersOfNet.get(n.id) ?? [];
      if (on.length > 1) {
        item.shared = {
          count: on.length,
          others: on.filter((x) => x.id !== r.id).map((x) => x.name),
        };
      }
      links.push({
        key: `trunk:${r.id}:${n.id}`,
        kind: "trunk",
        points: [
          [trunkX, top],
          [trunkX, item.busY!],
        ],
        ends: [key, item.key],
        tone: "router",
        dashed: false,
      });
      y = grid(item, trunkX);
    }
    y += GROUP_GAP;
  }
  for (const [id, keys] of routerKeysOf) {
    if (netById.has(id)) {
      for (const k of keys) {
        addParent(`net:${id}`, k);
      }
    }
  }

  // 3) 라우터 없는 SDN, 4) 단순 네트워크(호스트 브리지 업링크)
  const section = (key: "unrouted" | "simple", list: TopoNetwork[]) => {
    if (list.length === 0) {
      return;
    }
    captions.push({ key, x: left, y: y + 14 });
    y += CAPTION;
    for (const n of list) {
      placed.add(n.id);
      const item = bus(n, left, left + 12);
      y = grid(item, left) + TIER_GAP;
    }
    y += GROUP_GAP - TIER_GAP;
  };
  // 접힌 라우터에만 붙은 네트워크는 그 카드 안에 있다
  const loose = (n: TopoNetwork) => !placed.has(n.id) && !foldedNets.has(n.id);
  section(
    "unrouted",
    networks.filter((n) => n.kind === "sdn" && loose(n)),
  );
  section(
    "simple",
    networks.filter((n) => isSimple(n) && loose(n)),
  );

  return {
    items,
    links,
    captions,
    width,
    height: Math.max(y - GROUP_GAP + PAD * 2, 120),
    parents,
    vmCards,
    lbMembers,
  };
}

/** 원소 → 위의 것을 모두(카드 → 네트워크 → 라우터 → 물리 네트워크) */
function ancestors(scene: VScene, key: string, out: Set<string>) {
  for (const p of scene.parents[key] ?? []) {
    if (!out.has(p)) {
      out.add(p);
      ancestors(scene, p, out);
    }
  }
}

/**
 * 가리키거나 초점이 간 원소와 이어진 것(밝힐 원소·선 열쇠): 그 원소와 바깥까지 오르는 길, 바로 아래의 것(네트워크의 카드,
 * 라우터의 네트워크), VM이면 같은 VM의 다른 NIC 카드와 그 길·그 VM을 멤버로 둔 LB, LB면 멤버 VM 카드.
 */
export function related(scene: VScene, key: string): Set<string> {
  const out = new Set<string>([key]);
  const item = scene.items.find((it) => it.key === key);
  ancestors(scene, key, out);
  if (item?.kind === "vm") {
    for (const k of scene.vmCards[item.id] ?? []) {
      out.add(k);
      ancestors(scene, k, out);
    }
    for (const [lb, members] of Object.entries(scene.lbMembers)) {
      if (members.includes(item.id)) {
        out.add(lb);
      }
    }
  }
  if (item?.kind === "lb") {
    for (const vm of scene.lbMembers[key] ?? []) {
      for (const k of scene.vmCards[vm] ?? []) {
        out.add(k);
      }
    }
  }
  for (const [child, ps] of Object.entries(scene.parents)) {
    if (ps.includes(key)) {
      out.add(child);
    }
  }
  for (const l of scene.links) {
    if (out.has(l.ends[0]) && out.has(l.ends[1])) {
      out.add(l.key);
    }
  }
  return out;
}

export type Direction = "left" | "right" | "up" | "down";

/** 화살표 키의 이웃: 왼오른은 같은 줄, 위아래는 이웃 줄에서 가운데 x가 가장 가까운 것. 없으면 null. */
export function neighbor(items: readonly VItem[], key: string, dir: Direction): string | null {
  const at = items.find((it) => it.key === key);
  if (!at) {
    return items[0]?.key ?? null;
  }
  const cx = (it: VItem) => (it.textX ?? it.x) + (it.busY === undefined ? it.w / 2 : 0);
  if (dir === "left" || dir === "right") {
    const line = items.filter((it) => it.row === at.row).sort((a, b) => a.x - b.x);
    const i = line.findIndex((it) => it.key === key);
    return line[dir === "left" ? i - 1 : i + 1]?.key ?? null;
  }
  const target = at.row + (dir === "up" ? -1 : 1);
  let best: VItem | null = null;
  for (const it of items) {
    if (it.row === target && (!best || Math.abs(cx(it) - cx(at)) < Math.abs(cx(best) - cx(at)))) {
      best = it;
    }
  }
  return best?.key ?? null;
}

export interface GraphFilter {
  /** VM·IP·유동 IP·네트워크·CIDR·라우터·LB 이름 */
  query?: string;
  network?: string;
  node?: string;
  power?: PowerGroup;
}

const powerGroup = (power: TopoVm["power"]): PowerGroup => {
  const tone = powerTone(power);
  return tone === "running" || tone === "stopped" || tone === "failed" ? tone : "busy";
};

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
    const netHit = new Set(nets.filter((n) => hit(n.name) || n.cidrs.some(hit)).map((n) => n.id));
    for (const r of routers) {
      if (hit(r.name)) {
        r.interfaces.forEach((id) => netHit.add(id));
      }
    }
    for (const lb of graph.load_balancers) {
      if (hit(lb.name) || hit(lb.vip) || hit(lb.external_ip)) {
        netHit.add(lb.network);
      }
    }
    const vmHit = new Set(
      vms
        .filter(
          (v) =>
            hit(v.name) ||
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
export type FocusKind = "router" | "network" | "vm";
export interface FocusTarget {
  kind: FocusKind;
  id: string;
}

/** `router:<id>` → 대상. 모르는 꼴이면 null */
export function parseFocus(value: string | null): FocusTarget | null {
  const m = /^(router|network|vm):([0-9A-Za-z-]{1,64})$/.exec(value ?? "");
  return m ? { kind: m[1] as FocusKind, id: m[2]! } : null;
}

/** 그림 원소 → 초점 대상(라우터·네트워크 버스·VM만) */
export function focusOf(item: VItem): FocusTarget | null {
  switch (item.kind) {
    case "router":
      return { kind: "router", id: item.id };
    case "network":
    case "simple":
    case "provider":
      return { kind: "network", id: item.id };
    case "vm":
      return { kind: "vm", id: item.id };
    default:
      return null;
  }
}

/**
 * 초점 보기: 대상과 바로 이웃만 남긴 그림(계획 132). 라우터 → 그 네트워크와 그 위 VM·LB, 바깥 버스. 네트워크 → 붙은 라우터와
 * 그 바깥 버스, 그 위 VM·LB(물리 네트워크면 그것을 바깥으로 쓰는 라우터). VM → 그 VM의 네트워크, 그 라우터와 바깥 버스, 그 VM을
 * 멤버로 둔 LB. 받은 그림(볼 수 있는 것만)에서만 고르므로 새로 드러나는 것은 없다. 대상이 그림에 없으면 null.
 */
export function focusGraph(graph: Topology, f: FocusTarget): Topology | null {
  const netIds = new Set<string>();
  let routers: TopoRouter[];
  let vms: TopoVm[];
  let lbs: TopoLb[];
  const routersOn = (ids: Set<string>) =>
    graph.routers.filter((r) => r.interfaces.some((id) => ids.has(id)));
  const on = (ids: Set<string>) => (v: TopoVm) => v.nics.some((nic) => ids.has(nic.network));
  if (f.kind === "router") {
    const r = graph.routers.find((x) => x.id === f.id);
    if (!r) {
      return null;
    }
    routers = [r];
    const inner = new Set(r.interfaces);
    inner.forEach((id) => netIds.add(id));
    vms = graph.vms.filter(on(inner));
    lbs = graph.load_balancers.filter((l) => inner.has(l.network));
  } else if (f.kind === "network") {
    const n = graph.networks.find((x) => x.id === f.id);
    if (!n) {
      return null;
    }
    netIds.add(n.id);
    routers =
      n.kind === "provider"
        ? graph.routers.filter((r) => r.external?.network === n.id)
        : routersOn(netIds);
    vms = graph.vms.filter(on(netIds));
    lbs = graph.load_balancers.filter((l) => l.network === n.id);
  } else {
    const v = graph.vms.find((x) => x.id === f.id);
    if (!v) {
      return null;
    }
    v.nics.forEach((nic) => netIds.add(nic.network));
    routers = routersOn(netIds);
    vms = [v];
    lbs = graph.load_balancers.filter(
      (l) => netIds.has(l.network) && l.members.some((m) => m.vm === v.id),
    );
  }
  for (const r of routers) {
    if (r.external) {
      netIds.add(r.external.network);
    }
  }
  const vmIds = new Set(vms.map((v) => v.id));
  return {
    ...graph,
    networks: graph.networks.filter((n) => netIds.has(n.id)),
    routers,
    vms,
    load_balancers: lbs,
    floating_ips: graph.floating_ips.filter(
      (x) => netIds.has(x.network) && x.vm !== undefined && vmIds.has(x.vm),
    ),
  };
}
