import {
  clusterHref,
  type FleetCluster,
  type FleetNodeTile,
  fleetTotals,
  hitHref,
  TILE_LIMIT,
  tilesShown,
  tileState,
} from "@/fleet/model";
import { fleetCluster, fleetTile } from "@/test/fleet";

const tile = (extra: Partial<FleetNodeTile> = {}) => fleetTile("n1", extra);

it("colours a node tile by state, then alerts, then load", () => {
  expect(tileState(tile())).toBe("ok");
  expect(tileState(tile({ online: false, maintenance: true }))).toBe("down");
  expect(tileState(tile({ maintenance: true, alerts: { critical: 1, warning: 0 } }))).toBe("maint");
  expect(tileState(tile({ alerts: { critical: 1, warning: 3 } }))).toBe("critical");
  expect(tileState(tile({ alerts: { critical: 0, warning: 1 } }))).toBe("warn");
  expect(tileState(tile({ cpu_pct: 95 }))).toBe("warn");
  expect(tileState(tile({ mem_used_mib: 15_000, mem_total_mib: 16_000 }))).toBe("warn");
  // 부하 요약이 없으면(리더가 아닌 노드가 답함) 부하로는 주의가 아니다
  expect(tileState(tile({ cpu_pct: undefined, mem_used_mib: undefined }))).toBe("ok");
});

it("sums the fleet totals from the clusters that have a summary", () => {
  const clusters: FleetCluster[] = [
    fleetCluster("hub", { nodes: 2, offline: 1, running: 3, vms: 5, critical: 1, incoming: 1 }),
    fleetCluster("b", { remote: "b", nodes: 3, running: 2, vms: 2, warning: 2 }),
    { name: "c", remote: "c", state: "unreachable", inventory_rows: 0 },
  ];
  expect(fleetTotals(clusters)).toEqual({
    clusters: 3,
    nodesOnline: 4,
    nodes: 5,
    vmsRunning: 5,
    vms: 7,
    critical: 1,
    warning: 2,
    moving: 1,
  });
});

it("draws node tiles only up to the limit", () => {
  const small = [fleetCluster("a", { nodes: 64 }), fleetCluster("b", { remote: "b", nodes: 64 })];
  expect(tilesShown(small)).toEqual({ count: 128, shown: true });
  const big = Array.from({ length: 65 }, (_, i) =>
    fleetCluster(`c${i}`, { remote: `c${i}`, nodes: 64 }),
  );
  expect(tilesShown(big)).toEqual({ count: 65 * 64, shown: false });
  expect(65 * 64).toBeGreaterThan(TILE_LIMIT);
});

it("links a cluster and a search hit to the remote scope or to this cluster", () => {
  expect(clusterHref({})).toBe("/");
  expect(clusterHref({ remote: "dr site" })).toBe("/fleet/c/dr%20site");
  expect(clusterHref({ remote: "b" }, "/nodes/n1")).toBe("/fleet/c/b/nodes/n1");
  const row = { id: "1", name: "web 1", state: "running" };
  expect(
    hitHref({ cluster: { name: "B", remote: "b", state: "fresh" }, row: { ...row, k: "vm" } }),
  ).toBe("/fleet/c/b/vms/web%201");
  expect(hitHref({ cluster: { name: "hub", state: "fresh" }, row: { ...row, k: "pool" } })).toBe(
    "/storage-pools",
  );
});
