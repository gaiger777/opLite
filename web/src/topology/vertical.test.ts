import { sampleGraph, scaleGraph, topoId as id } from "@/test/topology";
import type { Topology } from "@/topology/topology";
import {
  clip,
  FOLD_AT,
  FOLD_NARROW,
  filterGraph,
  focusGraph,
  focusOf,
  GROUP_FOLD_AT,
  layoutVertical,
  parseFocus,
  neighbor,
  related,
  textWidth,
  type VItem,
  type VScene,
} from "@/topology/vertical";

const EXT = id("001", 1);
const T1 = id("001", 2);
const T2 = id("001", 3);
const T3 = id("001", 4);
const LAN = id("001", 5);
const WEB = id("002", 1);
const DB = id("002", 2);

const wide = (g: Topology, more: Partial<Parameters<typeof layoutVertical>[1]> = {}) =>
  layoutVertical(g, { width: 1200, ...more });
const at = (scene: VScene, key: string) => scene.items.find((it) => it.key === key)!;

/** 라우터 4, 물리 2, SDN 14, 단순 2, VM `vms`대(여러 NIC·유동 IP·LB 섞음) */
function busyGraph(vms = 140): Topology {
  const g: Topology = {
    networks: [
      { id: id("010", 1), name: "wan", kind: "provider", cidrs: ["203.0.113.0/24"], physnet: "p1" },
      { id: id("010", 2), name: "dmz", kind: "provider", cidrs: [], physnet: "p2", vlan: 30 },
      { id: id("011", 1), name: "lan", kind: "bridge", cidrs: [] },
      { id: id("011", 2), name: "stor", kind: "vlan", vlan: 120, cidrs: [] },
    ],
    routers: [],
    load_balancers: [],
    floating_ips: [],
    vms: [],
    hidden: { networks: 0, routers: 0, load_balancers: 0, floating_ips: 0, vms: 0 },
  };
  for (let n = 0; n < 14; n++) {
    g.networks.push({ id: id("012", n), name: `net-${n}`, kind: "sdn", cidrs: [`10.${n}.0.0/24`] });
  }
  for (let r = 0; r < 4; r++) {
    g.routers.push({
      id: id("013", r),
      name: `r${r}`,
      interfaces: [0, 1, 2].map((k) => id("012", r * 3 + k)),
      ...(r < 3 && { external: { network: id("010", (r % 2) + 1), ips: [`203.0.113.${r + 2}`] } }),
      gateway: { state: r === 2 ? "no-candidate" : "active", node: "n1" },
    });
  }
  for (let v = 0; v < vms; v++) {
    const home = id("012", v % 14);
    g.vms.push({
      id: id("014", v),
      name: `vm-${String(v).padStart(4, "0")}`,
      power: v % 5 === 0 ? "stopped" : "running",
      node: v % 2 ? "n1" : "n2",
      nics: [
        { network: home, ips: [`10.${v % 14}.0.${v}`] },
        ...(v % 7 === 0 ? [{ network: id("011", 1), ips: [] }] : []),
        ...(v % 11 === 0 ? [{ network: id("010", 1), ips: ["203.0.113.99"] }] : []),
      ],
    });
  }
  g.load_balancers.push({
    id: id("015", 1),
    name: "lb",
    network: id("012", 0),
    vip: "10.0.0.250",
    members: [{ vm: id("014", 0), ip: "10.0.0.0", health: "online" }],
  });
  g.floating_ips.push({
    id: id("016", 1),
    address: "203.0.113.50",
    network: id("010", 1),
    state: "distributed",
    vm: id("014", 1),
  });
  return g;
}

it("lays out the same picture for the same input, whatever the order", () => {
  const a = wide(sampleGraph());
  const shuffled = sampleGraph();
  shuffled.networks.reverse();
  shuffled.vms.reverse();
  shuffled.routers.reverse();
  expect(wide(shuffled)).toEqual(a);
});

it("stacks outside, routers, networks and VMs from top to bottom", () => {
  const scene = wide(sampleGraph());
  const ext = at(scene, `net:${EXT}`);
  const r1 = at(scene, `router:${id("00a", 1)}`);
  const t1 = at(scene, `net:${T1}`);
  const t2 = at(scene, `net:${T2}`);
  const t3 = at(scene, `net:${T3}`);
  const lan = at(scene, `net:${LAN}`);
  const web = at(scene, `vm:${T1}:${WEB}`);
  expect(ext.kind).toBe("provider");
  expect(ext.y).toBeLessThan(r1.y);
  expect(r1.y + r1.h).toBeLessThan(t1.y);
  expect(t1.busY!).toBeLessThan(web.y);
  // 라우터의 네트워크는 이름 순, 그다음 라우터 없는 SDN, 맨 아래 단순 네트워크
  expect(t1.y).toBeLessThan(t2.y);
  expect(t2.y).toBeLessThan(t3.y);
  expect(t3.y).toBeLessThan(lan.y);
  expect(lan.kind).toBe("simple");
  expect(scene.captions.map((c) => c.key)).toEqual(["outside", "routers", "unrouted", "simple"]);
  // 라우터 카드의 게이트웨이·NAT·유동 IP(db의 것)·LB 수
  expect(r1.router).toMatchObject({ nat: ["203.0.113.2"], fips: 1, lbs: 1, interfaces: 2 });
  // 키보드 줄은 위에서 아래로 늘어난다
  const rows = scene.items.map((it) => it.row);
  expect(rows).toEqual([...rows].sort((a, b) => a - b));
});

it("puts a VM with several NICs under every network it is on", () => {
  const scene = wide(sampleGraph());
  expect(scene.vmCards[WEB]).toEqual([`vm:${T1}:${WEB}`, `vm:${T2}:${WEB}`]);
  expect(at(scene, `vm:${T1}:${WEB}`).vm).toMatchObject({ ips: ["10.10.0.2"], nics: 2 });
  expect(at(scene, `vm:${T2}:${WEB}`).vm?.ips).toEqual(["10.20.0.2"]);
  // 유동 IP는 VM 카드에, 꺼진 VM의 선은 점선
  expect(at(scene, `vm:${T1}:${DB}`).vm?.fip).toEqual({ address: "203.0.113.120", tone: "fip" });
  expect(scene.links.find((l) => l.key === `nic:vm:${T1}:${DB}`)?.dashed).toBe(true);
  expect(scene.links.find((l) => l.key === `nic:vm:${T1}:${WEB}`)?.dashed).toBe(false);
});

const rect = (it: VItem) => ({ x1: it.x, y1: it.y, x2: it.x + it.w, y2: it.y + it.h });
const overlaps = (a: VItem, b: VItem) => {
  const p = rect(a);
  const q = rect(b);
  return p.x1 < q.x2 && q.x1 < p.x2 && p.y1 < q.y2 && q.y1 < p.y2;
};

it.each([1440, 1024, 390])(
  "keeps items and lines inside a %ipx picture without overlaps",
  (width) => {
    const scene = layoutVertical(busyGraph(), { width });
    const items = scene.items;
    for (let i = 0; i < items.length; i++) {
      const a = items[i]!;
      expect(a.x).toBeGreaterThanOrEqual(0);
      expect(a.x + a.w).toBeLessThanOrEqual(width);
      expect(a.y + a.h).toBeLessThanOrEqual(scene.height);
      for (let j = i + 1; j < items.length; j++) {
        if (overlaps(a, items[j]!)) {
          throw new Error(`${a.key} overlaps ${items[j]!.key}`);
        }
      }
    }
    // 선은 가로·세로뿐
    for (const l of scene.links) {
      for (let k = 1; k < l.points.length; k++) {
        const [x0, y0] = l.points[k - 1]!;
        const [x1, y1] = l.points[k]!;
        expect(x0 === x1 || y0 === y1).toBe(true);
      }
    }
    // 휴대폰 폭은 카드 한 열
    const cards = items.filter((it) => it.kind === "vm");
    const columns = new Set(cards.map((it) => it.x)).size;
    if (width < 560) {
      expect(new Set(cards.filter((c) => c.network === id("012", 0)).map((c) => c.x)).size).toBe(1);
    } else {
      expect(columns).toBeGreaterThan(3);
    }
  },
);

it("folds a crowded network into a 'more' card and unfolds it on demand", () => {
  const g = busyGraph(14 * 40);
  const net = id("012", 3);
  const count = (s: VScene) =>
    s.items.filter((it) => it.kind === "vm" && it.network === net).length;
  const folded = wide(g);
  expect(count(folded)).toBe(FOLD_AT - 1);
  expect(at(folded, `more:${net}`).count).toBe(40 - (FOLD_AT - 1));
  const open = wide(g, { expanded: new Set([net]) });
  expect(count(open)).toBe(40);
  expect(at(open, `fold:${net}`).kind).toBe("fold");
  expect(open.items.find((it) => it.key === `more:${net}`)).toBeUndefined();
  // 다른 네트워크는 접힌 그대로, 펼친 그림이 더 길다
  expect(open.items.some((it) => it.key === `more:${id("012", 4)}`)).toBe(true);
  expect(open.height).toBeGreaterThan(folded.height);
  // 휴대폰은 더 일찍 접는다
  const phone = layoutVertical(g, { width: 390 });
  expect(count(phone)).toBe(FOLD_NARROW - 1);
});

it("hides simple networks and VMs on request", () => {
  const scene = wide(sampleGraph(), { hideSimple: true, hideVms: true });
  expect(scene.items.some((it) => it.key === `net:${LAN}`)).toBe(false);
  expect(scene.items.some((it) => it.kind === "vm")).toBe(false);
  expect(scene.items.some((it) => it.kind === "lb")).toBe(true);
});

it("lights a VM's path to the outside, its other NIC and its load balancer", () => {
  const scene = wide(sampleGraph());
  const lit = related(scene, `vm:${T1}:${WEB}`);
  for (const key of [
    `vm:${T2}:${WEB}`,
    `net:${T1}`,
    `net:${T2}`,
    `router:${id("00a", 1)}`,
    `net:${EXT}`,
    `lb:${id("00c", 1)}`,
    `nic:vm:${T1}:${WEB}`,
    `trunk:${id("00a", 1)}:${T1}`,
    `uplink:${id("00a", 1)}`,
  ]) {
    expect(lit).toContain(key);
  }
  expect(lit).not.toContain(`vm:${T1}:${DB}`);
  expect(lit).not.toContain(`net:${LAN}`);
  // 네트워크를 가리키면 그 카드들
  expect(related(scene, `net:${T1}`)).toContain(`vm:${T1}:${DB}`);
});

it("moves between rows and along a row with the arrow keys", () => {
  const scene = wide(sampleGraph());
  const r1 = `router:${id("00a", 1)}`;
  expect(neighbor(scene.items, r1, "up")).toBe(`net:${EXT}`);
  expect(neighbor(scene.items, r1, "down")).toBe(`net:${T1}`);
  const first = scene.items.find((it) => it.network === T1)!;
  expect(neighbor(scene.items, first.key, "right")).toBe(
    scene.items.find((it) => it.network === T1 && it.row === first.row && it.x > first.x)!.key,
  );
  expect(neighbor(scene.items, first.key, "left")).toBeNull();
  expect(neighbor(scene.items, "nope", "down")).toBe(scene.items[0]!.key);
});

it("finds and filters VMs, networks and routers with their paths", () => {
  const g = sampleGraph();
  expect(filterGraph(g, {})).toBe(g);
  // VM 이름: 그 VM과 네트워크, 라우터, 바깥
  const db = filterGraph(g, { query: "DB" });
  expect(db.vms.map((v) => v.name)).toEqual(["db"]);
  expect(db.networks.map((n) => n.name).sort()).toEqual(["ext", "t1"]);
  expect(db.routers[0]?.interfaces).toEqual([T1]);
  // 유동 IP 주소로도
  expect(filterGraph(g, { query: "203.0.113.120" }).vms.map((v) => v.name)).toEqual(["db"]);
  // 네트워크 CIDR: 그 네트워크의 VM 모두
  expect(filterGraph(g, { query: "10.20." }).vms.map((v) => v.name)).toEqual(["web"]);
  // 라우터 이름: 그 네트워크들
  expect(
    filterGraph(g, { query: "r1" })
      .networks.map((n) => n.name)
      .sort(),
  ).toEqual(["ext", "t1", "t2"]);
  // 네트워크 고르기·노드·상태
  const lan = filterGraph(g, { network: LAN });
  expect(lan.networks.map((n) => n.name)).toEqual(["lan"]);
  expect(lan.routers).toEqual([]);
  // 바깥(공급자) 네트워크를 고르면 그것을 업링크로 쓰는 라우터도 남는다(리뷰 2).
  const ext = filterGraph(g, { network: EXT });
  expect(ext.networks.map((n) => n.name)).toEqual(["ext"]);
  expect(ext.routers.map((r) => [r.name, r.interfaces])).toEqual([["r1", []]]);
  expect(
    filterGraph(g, { node: "node-a" })
      .vms.map((v) => v.name)
      .sort(),
  ).toEqual(["old", "web"]);
  expect(filterGraph(g, { power: "stopped" }).vms.map((v) => v.name)).toEqual(["db"]);
  expect(filterGraph(g, { query: "nothing-like-this" }).networks).toEqual([]);
});

it("clips text to a width with an ellipsis", () => {
  expect(clip("web", 100, 12)).toBe("web");
  const long = clip("a-very-long-virtual-machine-name", 80, 12);
  expect(long.endsWith("…")).toBe(true);
  expect(textWidth(long, 12)).toBeLessThanOrEqual(80);
  // 한 글자 더 두면 넘친다(가장 긴 앞부분)
  const kept = long.slice(0, -1);
  const next = "a-very-long-virtual-machine-name".slice(0, kept.length + 1);
  expect(textWidth(`${next}…`, 12)).toBeGreaterThan(80);
  expect(clip("abc", 1, 12)).toBe("");
  // 긴 이름도 한 번 훑는다(253자 — 결과만 본다)
  expect(clip("x".repeat(253), 120, 12).length).toBeLessThan(253);
  // 한글은 글자 크기만큼
  expect(textWidth("가나", 10)).toBe(20);
});

// 계획 132: 라우터 묶음 접기·초점 보기·"라우터 N개" 꼬리표

const R = (r: number) => id("022", r);
const N = (n: number) => id("021", n);
const routerCard = (s: VScene, r: number) => at(s, `router:${R(r)}`);
const buses = (s: VScene) => s.items.filter((it) => it.kind === "network");

it("folds router groups on its own only past the threshold and when there are two routers", () => {
  // 라우터 3 × 4 = 12(문턱과 같음) → 펼친 채, 13 → 접음
  expect(GROUP_FOLD_AT).toBe(12);
  const at12 = wide(scaleGraph(3, 4, 30));
  expect(buses(at12)).toHaveLength(12);
  expect(at(at12, `group:${R(0)}`).folded).toBe(false);
  const many = scaleGraph(3, 5, 30);
  const folded = wide(many);
  expect(buses(folded)).toHaveLength(0);
  expect(folded.items.some((it) => it.kind === "vm")).toBe(false);
  // 접힌 카드: 네트워크 수(다른 라우터와 함께 쓰는 것 포함)와 그 위 VM 수
  expect(routerCard(folded, 0).router?.folded).toEqual({ networks: 5, vms: 10 });
  expect(routerCard(folded, 1).router?.folded).toEqual({ networks: 6, vms: 12 });
  expect(at(folded, `group:${R(1)}`)).toMatchObject({
    folded: true,
    row: routerCard(folded, 1).row,
  });
  // 접힌 라우터의 네트워크는 "라우터 없는 SDN"으로 새지 않는다
  expect(folded.captions.map((c) => c.key)).toEqual(["outside", "routers"]);
  // 라우터 하나면 네트워크가 많아도 접지 않는다
  expect(buses(wide(scaleGraph(1, 20, 0)))).toHaveLength(20);
  // 끄면 접지 않는다
  expect(buses(wide(many, { autoFold: false }))).toHaveLength(15);
});

it("lets the user open one folded group and keeps the choice for a new graph object", () => {
  const folds = new Map([[R(1), false]]);
  const scene = wide(scaleGraph(3, 5, 30), { folds });
  // r01만 펼침: 제 네트워크 5개 + r00과 함께 쓰는 net-00-00(펼친 첫 라우터 밑, 이름 순)
  expect(buses(scene).map((b) => b.label)).toEqual([
    "net-00-00",
    "net-01-00",
    "net-01-01",
    "net-01-02",
    "net-01-03",
    "net-01-04",
  ]);
  expect(at(scene, `net:${N(0)}`).shared).toEqual({ count: 2, others: ["r00"] });
  expect(routerCard(scene, 1).router?.folded).toBeUndefined();
  expect(routerCard(scene, 0).router?.folded).toBeDefined();
  // 새로 읽은 그림(같은 id, VM 하나 더)에도 같은 고름이면 같은 묶음이 펼쳐진다
  const fresh = scaleGraph(3, 5, 31);
  expect(buses(wide(fresh, { folds })).map((b) => b.id)).toEqual(buses(scene).map((b) => b.id));
  // 사용자가 접은 것은 문턱 아래에서도 접힌다
  const closed = wide(sampleGraph(), { folds: new Map([[id("00a", 1), true]]) });
  expect(closed.items.some((it) => it.key === `net:${T1}`)).toBe(false);
  expect(at(closed, `router:${id("00a", 1)}`).router?.folded).toEqual({ networks: 2, vms: 2 });
});

it("puts a router group toggle beside the router card without overlaps", () => {
  for (const width of [1440, 390]) {
    const scene = layoutVertical(scaleGraph(3, 5, 30), { width });
    const card = routerCard(scene, 0);
    const toggle = at(scene, `group:${R(0)}`);
    expect(toggle.x).toBeGreaterThan(card.x + card.w);
    expect(toggle.x + toggle.w).toBeLessThanOrEqual(width);
    expect(toggle.y).toBeGreaterThanOrEqual(card.y);
    expect(toggle.y + toggle.h).toBeLessThanOrEqual(card.y + card.h);
    // 화살표 오른쪽이 단추로
    expect(neighbor(scene.items, card.key, "right")).toBe(toggle.key);
  }
  // 네트워크가 없거나 모두 앞 라우터 밑에 그려진 라우터에는 단추가 없다
  const g = sampleGraph();
  g.routers[0]!.interfaces = [];
  expect(wide(g).items.some((it) => it.kind === "group")).toBe(false);
  const both = sampleGraph();
  both.routers.push({ ...both.routers[0]!, id: id("00a", 2), name: "r2", interfaces: [T1] });
  const twice = wide(both);
  expect(twice.items.filter((it) => it.kind === "group").map((it) => it.id)).toEqual([
    id("00a", 1),
  ]);
  expect(at(twice, `net:${T1}`).shared).toEqual({ count: 2, others: ["r2"] });
});

it("badges a network on several routers with the count and the other router names", () => {
  const scene = wide(scaleGraph(3, 4, 0));
  const shared = at(scene, `net:${N(0)}`);
  expect(shared.shared).toEqual({ count: 2, others: ["r01"] });
  expect(scene.items.filter((it) => it.key === `net:${N(0)}`)).toHaveLength(1);
  expect(at(scene, `net:${N(1)}`).shared).toBeUndefined();
  // 가리키면 다른 라우터도 밝힌다
  expect(related(scene, shared.key)).toContain(`router:${R(1)}`);
  // 꼬리표는 받은(볼 수 있는) 라우터만 센다 — 서버가 감춘 라우터의 이름·수는 그림에 없다
  const g = scaleGraph(3, 4, 0);
  g.routers = g.routers.filter((r) => r.id !== R(1));
  g.hidden.routers = 1;
  expect(at(wide(g), `net:${N(0)}`).shared).toBeUndefined();
  // 초점 보기처럼 라우터를 줄인 그림이어도 `routersFrom`으로 센다
  const only = focusGraph(scaleGraph(3, 4, 0), { kind: "router", id: R(0) })!;
  const counted = wide(only, { routersFrom: scaleGraph(3, 4, 0).routers });
  expect(at(counted, `net:${N(0)}`).shared).toEqual({ count: 2, others: ["r01"] });
});

it("focuses a router, a network or a VM on its direct neighbours", () => {
  const g = scaleGraph(3, 4, 24);
  const names = (t: ReturnType<typeof focusGraph>) => ({
    nets: t!.networks.map((n) => n.name).sort(),
    routers: t!.routers.map((r) => r.name),
    vms: t!.vms.length,
  });
  expect(names(focusGraph(g, { kind: "router", id: R(1) }))).toEqual({
    nets: ["net-00-00", "net-01-00", "net-01-01", "net-01-02", "net-01-03", "wan"],
    routers: ["r01"],
    vms: 10,
  });
  expect(names(focusGraph(g, { kind: "network", id: N(0) }))).toEqual({
    nets: ["net-00-00", "wan"],
    routers: ["r00", "r01"],
    vms: 2,
  });
  // 물리 네트워크: 그것을 바깥으로 쓰는 라우터, 그 아래 네트워크는 빼고
  expect(names(focusGraph(g, { kind: "network", id: id("020", 999) }))).toEqual({
    nets: ["wan"],
    routers: ["r00", "r01", "r02"],
    vms: 0,
  });
  expect(names(focusGraph(g, { kind: "vm", id: id("023", 0) }))).toEqual({
    nets: ["net-00-00", "wan"],
    routers: ["r00", "r01"],
    vms: 1,
  });
  // 초점 그림은 접지 않아도 읽힌다(라우터 둘 · 네트워크 하나)
  const scene = wide(focusGraph(g, { kind: "network", id: N(0) })!, { autoFold: false });
  expect(buses(scene).map((b) => b.label)).toEqual(["net-00-00"]);
  // 그림에 없는 것(볼 수 없거나 걸러진 것)은 null — 이름을 새로 드러내지 않는다
  expect(focusGraph(g, { kind: "router", id: id("022", 99) })).toBeNull();
  expect(focusGraph(g, { kind: "vm", id: R(0) })).toBeNull();
});

it("reads and writes focus targets", () => {
  expect(parseFocus(`router:${R(0)}`)).toEqual({ kind: "router", id: R(0) });
  expect(parseFocus("lb:x")).toBeNull();
  expect(parseFocus("router:<script>")).toBeNull();
  expect(parseFocus(null)).toBeNull();
  const scene = wide(sampleGraph());
  expect(focusOf(at(scene, `vm:${T1}:${WEB}`))).toEqual({ kind: "vm", id: WEB });
  expect(focusOf(at(scene, `net:${EXT}`))).toEqual({ kind: "network", id: EXT });
  expect(focusOf(at(scene, `lb:${id("00c", 1)}`))).toBeNull();
});
