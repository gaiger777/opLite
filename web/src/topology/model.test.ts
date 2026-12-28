import { sampleGraph, scaleGraph, topoId } from "@/test/topology";
import {
  filterGraph,
  impactOf,
  insideOf,
  isMany,
  parseSelection,
  pathBands,
  problemsOf,
  relatedTo,
} from "@/topology/model";
import type { Topology } from "@/topology/topology";

const EXT = topoId("001", 1);
const T1 = topoId("001", 2);
const LAN = topoId("001", 5);
const R1 = topoId("00a", 1);
const LB = topoId("00c", 1);
const WEB = topoId("002", 1);
const DB = topoId("002", 2);

const shape = (g: Topology) =>
  pathBands(g).map((b) => [
    b.outside.kind === "provider" ? b.outside.net.name : b.outside.kind,
    ...b.groups.map((x) => [x.router?.name ?? null, x.networks.map((n) => n.name)]),
  ]);

it("lays the traffic path out from outside to networks, the same whatever the order", () => {
  const g = sampleGraph();
  const want = [
    ["ext", ["r1", ["t1", "t2"]]],
    ["isolated", [null, ["t3"]]],
    ["bridge", [null, ["lan"]]],
  ];
  expect(shape(g)).toEqual(want);
  g.networks.reverse();
  expect(shape(g)).toEqual(want);
});

it("places a network once when several routers share it, and never calls a hidden uplink missing", () => {
  const g = scaleGraph(2, 2, 0);
  expect(shape(g)).toEqual([
    ["wan", ["r00", ["net-00-00", "net-00-01"]], ["r01", ["net-01-00", "net-01-01"]]],
  ]);
  // 볼 수 없는 물리 네트워크로 나가는 라우터는 "외부 연결 없음"이 아니다
  g.networks = g.networks.filter((n) => n.name !== "wan");
  delete g.routers[1]!.external;
  expect(shape(g).map((b) => b[0])).toEqual(["hidden", "none"]);
});

it("shows a physical network in the network column when VMs are on it", () => {
  const g = sampleGraph();
  g.vms.push({
    id: topoId("002", 9),
    name: "edge",
    power: "running",
    nics: [{ network: EXT, ips: [] }],
  });
  expect(shape(g)[0]).toEqual(["ext", ["r1", ["t1", "t2"]], [null, ["ext"]]]);
});

it("groups the targets of a load balancer apart from the other VMs", () => {
  const g = sampleGraph();
  const lb = g.load_balancers[0]!;
  // 리스너마다 되풀이된 대상은 하나, 주소로 적은 대상은 따로
  lb.members.push({ ...lb.members[0]! }, { ip: "10.10.0.99", health: "online" });
  const on = g.vms.filter((v) => v.nics.some((n) => n.network === T1));
  const { groups, direct } = insideOf([lb], on);
  expect(groups.map((x) => [x.vms.map((v) => v.name), x.others.map((m) => m.ip)])).toEqual([
    [["web"], ["10.10.0.99"]],
  ]);
  expect(direct.map((v) => v.name)).toEqual(["db"]);
});

it("lights what a selection connects to and knows when it isn't in the diagram", () => {
  const g = sampleGraph();
  const lit = (value: string) => relatedTo(g, parseSelection(value)!);
  expect([...lit(`vm:${WEB}`)!].sort()).toEqual(
    [
      `external:${EXT}`,
      `lb:${LB}`,
      `network:${T1}`,
      `network:${topoId("001", 3)}`,
      `router:${R1}`,
      `vm:${WEB}`,
    ].sort(),
  );
  // 로드 밸런서를 고르면 대상이 아닌 VM은 빠진다
  expect(lit(`lb:${LB}`)!.has(`vm:${DB}`)).toBe(false);
  expect(lit(`network:${T1}`)!.has(`vm:${DB}`)).toBe(true);
  expect(lit(`external:${EXT}`)!.has(`router:${R1}`)).toBe(true);
  expect(lit(`network:${LAN}`)!.has(`router:${R1}`)).toBe(false);
  expect(lit(`router:${topoId("00a", 9)}`)).toBeNull();
  expect(parseSelection("disk:1")).toBeNull();
  expect(parseSelection("vm:<x>")).toBeNull();
});

it("tells what a node failure takes down", () => {
  const g = sampleGraph();
  const { vms, lbs, routers } = impactOf(g, "node-a");
  expect(vms.map((v) => v.name)).toEqual(["old", "web"]);
  expect(lbs.map((l) => [l.lb.name, l.before, l.after])).toEqual([["web-lb", 1, 0]]);
  expect(routers.map((r) => r.name)).toEqual(["r1"]);
  expect(impactOf(g, "node-b")).toEqual({ vms: [], lbs: [], routers: [] });
});

it("lists failed VMs, load balancers with dead targets and routers without a gateway", () => {
  const g = sampleGraph();
  expect(problemsOf(g)).toEqual([]);
  g.vms[1]!.power = "failed";
  g.load_balancers[0]!.members[0]!.health = "offline";
  g.routers[0]!.gateway = { state: "no-candidate" };
  expect(problemsOf(g).map((p) => p.name)).toEqual(["r1", "web-lb", "db"]);
});

it("shortens networks to one line each only when there are many", () => {
  expect(isMany(sampleGraph())).toBe(false);
  expect(isMany(scaleGraph(3, 5, 0))).toBe(true);
  expect(isMany(scaleGraph(1, 2, 30))).toBe(true);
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
