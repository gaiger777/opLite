// 포트 → 레일 선의 길(계획 134): 뒷줄 포트의 선은 블록 아래(또는 화면에서 블록·쌓인 타일 뒤)를 지나지 않고 줄 앞 틈의 레일
// 길 → 판 오른쪽 줄기 → 레일 오른쪽 끝으로. 선은 포트(제 줄무늬)에서 나가 레일(띠 뒤 가장자리)에서 끝난다.
import type { Node, Vm } from "@/api/types";
import type { PhysicalPort, PhysicalTopology } from "@/physical/api";
import { type MapScene, layoutCluster, NODE_H, PORT_D, PORT_W } from "@/clusterMap/layout";
import { toModel } from "@/clusterMap/model";
import {
  litPieces,
  netPaths,
  type Seg,
  WIRE_ALL,
  wireGeometry,
  wiresShown,
} from "@/clusterMap/netPaths";
import { mapNode, mapVm, physicalTopology } from "@/test/clusterMap";

const TILE_MARGIN = 11;

/** 노드 `n`개(한 판), 노드마다 VM 몇 개(쌓인 층이 생기게), 레일 `rails`개(vmbr0, underlay, 브리지 br2..) */
function cluster(n: number, rails: number) {
  const nodes: Node[] = Array.from({ length: n }, (_, i) =>
    mapNode(i + 1, `n${i + 1}`, { labels: { zone: "a" } }),
  );
  const vms: Vm[] = nodes.flatMap((node, i) =>
    Array.from({ length: (i * 7) % 40 }, (_, j) => mapVm(i * 100 + j, `v${i}-${j}`, node.id)),
  );
  const phys: PhysicalTopology = physicalTopology(nodes);
  if (rails === 1) {
    phys.networks = phys.networks.filter((x) => x.carrier === "vmbr0");
  }
  for (let k = 2; k < rails; k++) {
    for (const np of phys.nodes) {
      const eth: PhysicalPort = {
        name: `ens${k}`,
        kind: "ethernet",
        state: "up",
        carrier: true,
        health: "up",
        role: "uplink",
        master: `br${k}`,
      };
      np.ports.push(eth, {
        name: `br${k}`,
        kind: "bridge",
        state: "up",
        health: "up",
        role: "other",
      });
    }
    phys.networks.push({
      id: `019a0f3c-0000-7000-8f30-${String(k).padStart(12, "0")}`,
      name: `net${k}`,
      kind: "bridge",
      carrier: `br${k}`,
      nodes: nodes.map((x) => ({ node: x.name, state: "up" as const })),
    });
  }
  return layoutCluster(toModel({ nodes, vms, physical: phys }), { rails: true });
}

/** 세계 점이 블록 바닥 안이거나 화면에서 블록(쌓인 타일 포함) 뒤에 가려지는가 */
function hidden(scene: MapScene, x: number, y: number): string | null {
  for (const n of scene.nodes) {
    if (n.kind !== "node") {
      continue;
    }
    const b = n.box;
    const top = NODE_H + n.stack;
    if (x + top <= b.x || x >= b.x + b.w || y + top <= b.y || y >= b.y + b.d) {
      continue;
    }
    // 바닥 점 (x, y)는 화면에서 (x + z, y + z, z)와 같은 자리 — 그 높이에 블록·타일이 있으면 가려진다
    for (let z = 0; z <= top; z += 2) {
      const m = z <= NODE_H ? 0 : TILE_MARGIN;
      const px = x + z;
      const py = y + z;
      if (px > b.x + m && px < b.x + b.w - m && py > b.y + m && py < b.y + b.d - m) {
        return n.name;
      }
    }
  }
  return null;
}

function along(s: Seg, step = 3): [number, number][] {
  const len = Math.hypot(s[2] - s[0], s[3] - s[1]);
  const k = Math.max(1, Math.ceil(len / step));
  return Array.from({ length: k + 1 }, (_, i) => [
    s[0] + ((s[2] - s[0]) * i) / k,
    s[1] + ((s[3] - s[1]) * i) / k,
  ]);
}

describe.each([1, 4, 9, 24, 64])("%i nodes", (n) => {
  it.each([1, 3, 8])("routes every wire with %i rails in sight, port to rail", (rails) => {
    const scene = cluster(n, rails);
    expect(scene.rails.size).toBe(rails);
    expect(scene.wires).toHaveLength(n * rails);
    const g = wireGeometry(scene.wires);
    for (const { seg } of [...g.stubs, ...g.bus]) {
      for (const [x, y] of along(seg)) {
        expect(hidden(scene, x, y), `(${x}, ${y})`).toBeNull();
      }
    }
    for (const { w, seg } of g.stubs) {
      // 포트 앞 가장자리, 제 줄무늬 안에서(줄에 못 그린 포트 — 9번째 — 면 블록 앞 가운데에서)
      const port = w.port ? scene.ports.get(w.port)! : null;
      if (port) {
        const i = port.rails.indexOf(w.rail);
        const stripe = PORT_W / port.rails.length;
        expect(i).toBeGreaterThanOrEqual(0);
        expect(seg[0]).toBeGreaterThan(port.box.x + i * stripe);
        expect(seg[0]).toBeLessThan(port.box.x + (i + 1) * stripe);
        expect(seg[1]).toBe(port.box.y + PORT_D);
      } else {
        const node = scene.byKey.get(w.node)!;
        expect(seg[0]).toBe(node.box.x + node.box.w / 2);
      }
      const rail = scene.rails.get(w.rail)!;
      if (w.lane === null) {
        // 앞줄: 레일 띠 뒤 가장자리까지 곧장
        expect(seg[3]).toBe(rail.box.y);
        expect(seg[0]).toBeGreaterThan(rail.box.x);
        expect(seg[0]).toBeLessThan(rail.box.x + rail.box.w);
      } else {
        expect(seg[3]).toBe(w.lane);
        // 줄기는 레일 오른쪽 끝(띠 안)에서 끝나고 앞 레일들의 끝보다 오른쪽 — 앞 레일을 건너지 않음
        expect(w.trunk).toBeGreaterThan(rail.box.x + rail.box.w - 6);
        expect(w.trunk).toBeLessThan(rail.box.x + rail.box.w);
        for (const other of scene.rails.values()) {
          if (other.index < rail.index) {
            expect(other.box.x + other.box.w).toBeLessThan(w.trunk);
          }
        }
      }
    }
    // 다른 레일의 길·줄기는 겹치지 않는다(같은 줄의 길은 레일마다 다른 y, 줄기는 다른 x)
    const lanes = new Set(
      scene.wires.filter((w) => w.lane !== null).map((w) => `${w.lane}|${w.rail}`),
    );
    const ys = [...lanes].map((k) => k.split("|")[0]);
    expect(new Set(ys).size).toBe(lanes.size);
    const trunks = new Set(scene.wires.filter((w) => w.lane !== null).map((w) => w.trunk));
    expect(trunks.size).toBe(
      new Set(scene.wires.filter((w) => w.lane !== null).map((w) => w.rail)).size,
    );
  });
});

it("gives each port stripes for the rails it carries, bond members alike", () => {
  const scene = cluster(4, 3);
  const n1 = scene.nodes.find((x) => x.name === "n1")!;
  const rails = (name: string) =>
    n1.net!.ports.find((p) => p.name === name)!.rails.map((k) => scene.rails.get(k)!.carrier);
  expect(rails("eno1")).toEqual(["vmbr0"]);
  expect(rails("eno2")).toEqual(["vmbr0"]);
  expect(rails("eno3")).toEqual(["underlay"]);
  expect(rails("ens2")).toEqual(["br2"]);
  // 레일 색은 모델 레일 차례(판이 달라도 같은 레일 = 같은 색)
  expect([...scene.rails.values()].map((r) => [r.carrier, r.color])).toEqual([
    ["br2", 0],
    ["underlay", 1],
    ["vmbr0", 2],
  ]);
  const stripes = netPaths(scene, "tiles").filter((p) => p.kind === "stripe");
  expect(stripes.map((p) => [p.color, p.parts])).toEqual([
    [0, 4],
    [1, 4],
    [2, 8],
  ]);
});

it("draws every wire only while it stays legible, else only the lit rail's, port's or node's", () => {
  const small = cluster(9, 3);
  expect(small.wires.length).toBeLessThanOrEqual(WIRE_ALL);
  expect(wiresShown(small, "tiles")).toBe(true);
  expect(wiresShown(small, "summary")).toBe(false);
  expect(netPaths(small, "summary").some((p) => p.kind === "stub" || p.kind === "stripe")).toBe(
    false,
  );
  const big = cluster(32, 8);
  expect(wiresShown(big, "detail")).toBe(false);
  expect(netPaths(big, "detail").some((p) => p.kind === "stub" || p.kind === "bus")).toBe(false);
  const rail = [...big.rails.values()].find((r) => r.carrier === "br3")!;
  const lit = litPieces(big, rail.key, "tiles");
  // 그 레일 색의 토막만, 그 레일을 실은 포트(노드마다 하나) 둘레
  expect(lit.filter((p) => p.kind === "stub").map((p) => p.color)).toEqual([rail.color]);
  expect(lit.find((p) => p.kind === "stub")!.parts).toBe(32);
  expect(lit.find((p) => p.kind === "ring")!.parts).toBe(32);
  const port = big.nodes[5]!.net!.ports.find((p) => p.name === "eno1")!;
  const fromPort = litPieces(big, port.key, "tiles");
  expect(fromPort.find((p) => p.kind === "stub")!.parts).toBe(1);
  expect(litPieces(big, big.nodes[5]!.key, "tiles").filter((p) => p.kind === "stub").length).toBe(
    8,
  );
  expect(litPieces(big, rail.key, "summary")).toEqual([]);
  expect(litPieces(big, null, "tiles")).toEqual([]);
});
