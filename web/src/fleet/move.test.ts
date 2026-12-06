// 클러스터 사이 옮기기(계획 90-9)의 셈: 옮길 곳·맵 기본값·막힘 코드·꺼서 권함·단계·두 클러스터에 같은 VM
import { ApiError } from "@/api/client";
import {
  blockCode,
  defaultMap,
  duplicateVms,
  type FleetSearchHit,
  inDoubt,
  mapBody,
  MOVE_STAGES,
  moveRunning,
  moveTargets,
  stageIndex,
  stageOf,
  suggestCold,
} from "@/fleet/model";
import { fleetCluster } from "@/test/fleet";

it("lists the remotes to move to and why some can't take a move", () => {
  const ready = fleetCluster("busan", { remote: "b" });
  ready.summary!.cluster.features = ["fleet-view", "fleet-migrate"];
  const old = fleetCluster("old", { remote: "old" });
  const gone = { ...fleetCluster("edge", { remote: "edge" }) };
  delete gone.summary;
  expect(
    moveTargets([fleetCluster("hub"), ready, old, gone]).map((x) => [x.remote, x.blocked]),
  ).toEqual([
    ["b", null],
    ["old", "upgrade"],
    ["edge", "unreachable"],
  ]);
});

it("maps by the same name by default and only sends what differs", () => {
  expect(defaultMap(["lan", "app"], ["lan", "app-b"])).toEqual({ lan: "lan", app: "" });
  // 고른 값이 대상에 있으면 지키고, 없으면(원격을 바꿈) 다시 기본값
  expect(defaultMap(["app"], ["app", "app-b"], { app: "app-b" })).toEqual({ app: "app-b" });
  expect(defaultMap(["app"], ["app"], { app: "gone" })).toEqual({ app: "app" });
  expect(mapBody({ lan: "lan", app: "app-b", x: "" })).toEqual({ app: "app-b" });
  expect(mapBody({ lan: "lan" })).toBeUndefined();
});

it("reads the target's code and suggests a powered-off move only where it helps", () => {
  const rejected = (code: string) =>
    new ApiError(409, "remote_rejected", "refused", { remote: "b", code, message: "m" });
  expect(blockCode(rejected("cpu_incompatible"))).toBe("cpu_incompatible");
  expect(blockCode(new ApiError(409, "vm_replicated", "x"))).toBe("vm_replicated");
  expect(blockCode(new Error("x"))).toBeNull();
  expect(suggestCold(rejected("migration_incompatible"))).toBe(true);
  expect(suggestCold(rejected("cpu_incompatible"))).toBe(true);
  // 대상의 가속기 다름은 꺼서 되지만, 원본의 같은 코드(스냅샷)는 꺼서도 막힌다
  expect(suggestCold(rejected("migration_unsupported"))).toBe(true);
  expect(suggestCold(new ApiError(409, "migration_unsupported", "snapshots"))).toBe(false);
  expect(suggestCold(rejected("vm_exists"))).toBe(false);
  expect(suggestCold(new ApiError(409, "vm_replicated", "x"))).toBe(false);
});

it("orders the move stages and maps the marker state onto them", () => {
  expect(MOVE_STAGES.cold).not.toContain("migrating-memory");
  expect(stageOf("copying")).toBe("copying-disks");
  expect(stageOf("migrating")).toBe("migrating-memory");
  expect(stageOf("copying", "copying-disks")).toBe("copying-disks");
  expect(stageOf("committing")).toBe("committing");
  expect(stageIndex("live", "migrating-memory")).toBe(2);
  expect(stageIndex("cold", "committing")).toBe(2);
  expect(stageIndex("cold", "migrating-memory")).toBe(-1);
  expect(inDoubt({ direction: "out", state: "in-doubt" })).toBe(true);
  expect(inDoubt({ direction: "in", state: "ready" })).toBe(false);
  expect(moveRunning({ state: "copying" })).toBe(true);
  expect(moveRunning({ state: "failed", finished_at: 1 })).toBe(false);
});

it("finds the same VM running in two clusters but not a VM that is moving", () => {
  const hit = (cluster: string, id: string, extra: Partial<FleetSearchHit> = {}) =>
    ({
      cluster: { name: cluster, state: "fresh" },
      row: { k: "vm", id, name: `vm-${id}`, state: "running" },
      ...extra,
    }) as FleetSearchHit;
  expect(
    duplicateVms([
      hit("hub", "1"),
      hit("busan", "1"),
      hit("hub", "2"),
      hit("busan", "3", { moving_between: { from: "hub", to: "busan" } }),
      hit("hub", "3"),
      { ...hit("busan", "2"), row: { ...hit("busan", "2").row, state: "stopped" } },
    ]),
  ).toEqual([{ id: "1", name: "vm-1", clusters: ["busan", "hub"] }]);
});
