import { fireEvent, render, screen, within } from "@testing-library/react";

import i18n from "@/i18n";
import { countReads, scaleGraph, topoId as id } from "@/test/topology";
import { itemLabels } from "@/topology/labels";
import type { Topology } from "@/topology/topology";
import { layoutVertical } from "@/topology/vertical";
import { VerticalScene } from "@/topology/VerticalScene";

// 원소를 몇 번 그렸는지 센다 — 가리키기가 모든 카드를 다시 그리지 않는다(리뷰 1 I5와 같은 규칙).
const drawn = vi.hoisted(() => ({ shapes: 0 }));
vi.mock("@/topology/shapes", async (importOriginal) => {
  const real = await importOriginal<typeof import("@/topology/shapes")>();
  const { memo, createElement } = await import("react");
  return {
    ...real,
    Shape: memo(function Counted(props: Parameters<typeof real.Shape>[0]) {
      drawn.shapes += 1;
      return createElement(real.Shape, props);
    }),
  };
});

/** 설계의 성능 예산: 네트워크 50(라우터 10), VM `vms`대(기본 1000) */
function bigGraph(vms = 1000): Topology {
  const graph: Topology = {
    networks: [],
    routers: [],
    load_balancers: [],
    floating_ips: [],
    vms: [],
    hidden: { networks: 0, routers: 0, load_balancers: 0, floating_ips: 0, vms: 0 },
  };
  graph.networks.push({ id: id("004", 999), name: "wan", kind: "provider", cidrs: [] });
  for (let n = 0; n < 49; n++) {
    graph.networks.push({ id: id("004", n), name: `net${n}`, kind: "sdn", cidrs: [] });
  }
  for (let r = 0; r < 10; r++) {
    graph.routers.push({
      id: id("005", r),
      name: `r${r}`,
      interfaces: [0, 1, 2, 3].map((k) => id("004", r * 4 + k)),
      external: { network: id("004", 999), ips: [] },
      gateway: { state: "unknown" },
    });
  }
  for (let v = 0; v < vms; v++) {
    graph.vms.push({
      id: id("006", v),
      name: `vm${v}`,
      power: "running",
      nics: [
        { network: id("004", v % 49), ips: [] },
        ...(v % 10 === 0 ? [{ network: id("004", (v + 1) % 49), ips: [] }] : []),
      ],
    });
  }
  return graph;
}

/** 배치와 이름 셈이 VM 목록을 몇 번 읽는지(벽시계 대신 — 리뷰 2 웹 #4). 다 펼친 그림. */
function reads(vms: number): number {
  const graph = bigGraph(vms);
  const counted = countReads(graph.vms);
  const g = { ...graph, vms: counted.items };
  const expanded = new Set(graph.networks.map((n) => n.id));
  const scene = layoutVertical(g, { width: 1440, expanded, autoFold: false });
  itemLabels(i18n.t, g, scene);
  return counted.reads();
}

it("lays out and names 50 networks x 1000 VMs in work proportional to the VMs", () => {
  const big = reads(2000);
  expect(big / reads(1000)).toBeLessThan(2.5);
  expect(big).toBeLessThanOrEqual(10 * 2000);
  // 다 펼쳐도 카드는 NIC 수만큼, 접으면 네트워크마다 많아야 FOLD_AT
  const graph = bigGraph();
  const folded = layoutVertical(graph, { width: 1440, autoFold: false });
  expect(folded.items.filter((it) => it.kind === "vm").length).toBeLessThanOrEqual(49 * 24);
  // 라우터 아래 네트워크 40개 — 라우터 묶음이 저절로 접혀 라우터 카드 10장(계획 132)
  const groups = layoutVertical(graph, { width: 1440 });
  expect(groups.items.filter((it) => it.kind === "router" && it.router?.folded)).toHaveLength(10);
  expect(groups.items.filter((it) => it.kind === "vm").length).toBeLessThanOrEqual(9 * 24);
  const started = performance.now();
  const open = layoutVertical(graph, {
    width: 1440,
    expanded: new Set(graph.networks.map((n) => n.id)),
    autoFold: false,
  });
  // 넉넉한 벽시계 상한(느린 CI 기계) — 실제는 수십 ms
  expect(performance.now() - started).toBeLessThan(1000);
  expect(open.items.filter((it) => it.kind === "vm")).toHaveLength(1100);
});

it("hovering a 1000-VM picture redraws no cards", { timeout: 30_000 }, () => {
  render(
    <VerticalScene
      graph={bigGraph()}
      hideSimple={false}
      hideVms={false}
      onOpen={() => {}}
      autoFold={false}
    />,
  );
  const picture = screen.getByRole("group", { name: "Network topology" });
  expect(drawn.shapes).toBeGreaterThan(1000);
  // vm0은 NIC가 둘이라 카드도 둘
  const [vm, other] = within(picture).getAllByRole("button", { name: "VM vm0, Running, —" });
  expect(other).toBeDefined();
  drawn.shapes = 0;
  fireEvent.pointerEnter(vm!);
  // 밝히기는 `<style>` 한 줄 — 카드는 다시 그리지 않는다
  expect(drawn.shapes).toBe(0);
  const style = picture.querySelector("style")!.textContent!;
  expect(style).toContain(`g[data-key="vm:${id("004", 0)}:${id("006", 0)}"]`);
  expect(style).toContain(`g[data-key="vm:${id("004", 1)}:${id("006", 0)}"]`);
  expect(style).toContain(`g[data-key="router:${id("005", 0)}"]`);
  fireEvent.pointerLeave(vm!);
  expect(drawn.shapes).toBe(0);
  expect(picture.querySelector("style")!.textContent).toBe("");
});

// 계획 132: 라우터 40·네트워크 200·VM 2000(띠가 뜨는 크기) — 배치는 VM에 비례하고, 저절로 접힌 그림은 라우터 카드만
it("lays out 40 routers x 200 networks x 2000 VMs within budget, folded and open", () => {
  const graph = scaleGraph(40, 5, 2000);
  const counted = countReads(graph.vms);
  const g = { ...graph, vms: counted.items };
  let started = performance.now();
  const folded = layoutVertical(g, { width: 1440 });
  const foldedMs = performance.now() - started;
  expect(counted.reads()).toBeLessThanOrEqual(10 * 2000);
  expect(folded.items.filter((it) => it.kind === "router")).toHaveLength(40);
  expect(folded.items.filter((it) => it.kind === "network" || it.kind === "vm")).toHaveLength(0);
  // 접힌 그림의 높이는 라우터 수에 비례(네트워크·VM 수와 상관없음)
  expect(folded.height).toBeLessThan(40 * 100 + 400);
  started = performance.now();
  const open = layoutVertical(graph, {
    width: 1440,
    autoFold: false,
    expanded: new Set(graph.networks.map((n) => n.id)),
  });
  const openMs = performance.now() - started;
  expect(open.items.filter((it) => it.kind === "vm")).toHaveLength(2000);
  // 첫 네트워크가 다음 라우터와 함께 쓰여 꼬리표 39개
  expect(open.items.filter((it) => it.shared?.count === 2)).toHaveLength(39);
  // 넉넉한 벽시계 상한(느린 CI 기계)
  expect(foldedMs).toBeLessThan(1000);
  expect(openMs).toBeLessThan(2000);
});

it("draws the folded 40-router picture with few shapes", { timeout: 30_000 }, () => {
  drawn.shapes = 0;
  render(
    <VerticalScene
      graph={scaleGraph(40, 5, 2000)}
      hideSimple={false}
      hideVms={false}
      onOpen={() => {}}
    />,
  );
  const picture = screen.getByRole("group", { name: "Network topology" });
  // 물리 버스 1 + 라우터 40 + 펼치기 단추 40
  expect(within(picture).getAllByRole("button")).toHaveLength(81);
  expect(drawn.shapes).toBeLessThanOrEqual(81 * 2);
});
