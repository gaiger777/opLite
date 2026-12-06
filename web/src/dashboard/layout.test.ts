import { presetOf, toggle } from "@/dashboard/edit/ops";
import {
  DEFAULT_LAYOUT,
  LAYOUT_KEY,
  LAYOUT_VERSION,
  parseLayout,
  placeOf,
  presetLayout,
  readLayout,
  rowsOf,
  WIDGETS,
  writeLayout,
} from "@/dashboard/layout";

it("turns a preset into an order with the chosen widgets first and the rest hidden", () => {
  const minimal = presetLayout("minimal");
  expect(minimal.order.slice(0, 4)).toEqual(["health", "resources", "alerts", "tasks"]);
  expect(minimal.order).toHaveLength(WIDGETS.length);
  expect(minimal.hidden).not.toContain("alerts");
  expect(minimal.hidden).toContain("nodes");
  expect(presetOf(minimal)).toBe("minimal");
  expect(presetOf(DEFAULT_LAYOUT)).toBe("operator");
  // 운영자 기본(클러스터 대시보드): 상태 띠·자원 줄·노드별 현황·VM별 사용량, 오른쪽 기둥 경보·작업·용량 여유·즐겨찾기.
  // 큰 클러스터 부하 차트는 자원 줄이 대신한다(꺼짐). 맵은 노드별 현황의 보기다.
  expect(DEFAULT_LAYOUT.order.filter((w) => !DEFAULT_LAYOUT.hidden.includes(w))).toEqual([
    "health",
    "resources",
    "nodes",
    "vmUsage",
    "alerts",
    "tasks",
    "capacity",
    "favorites",
  ]);
  expect(DEFAULT_LAYOUT.hidden).toContain("clusterCharts");
});

it("drops the old map thumbnail widget from a saved layout (version 3)", () => {
  const old = {
    order: ["summary", "nodes", "alerts", "map", "tasks"],
    hidden: ["map"],
    v: 2,
  };
  const migrated = parseLayout(JSON.stringify(old));
  expect(migrated.order).not.toContain("map");
  // 요약 숫자는 그 자리의 상태 띠 + 자원 줄(판 4)
  expect(migrated.order.slice(0, 5)).toEqual(["health", "resources", "nodes", "alerts", "tasks"]);
  expect(LAYOUT_VERSION).toBe(5);
});

it("reads a saved layout, drops unknown widgets and adds new ones at the end", () => {
  expect(parseLayout(null)).toEqual(DEFAULT_LAYOUT);
  expect(parseLayout("not json")).toEqual(DEFAULT_LAYOUT);
  expect(parseLayout('{"order":3}')).toEqual(DEFAULT_LAYOUT);
  const saved = parseLayout(
    JSON.stringify({ order: ["alerts", "gone", "summary", "alerts"], hidden: ["summary", "x"] }),
  );
  expect(saved.order.slice(0, 3)).toEqual(["alerts", "health", "resources"]);
  expect(saved.order).toHaveLength(WIDGETS.length);
  // 저장 뒤에 생긴 위젯은 기본 켜짐 여부를 따른다(노드별 현황은 켜짐, 풀은 꺼짐).
  // 끈 요약 숫자는 둘 다 꺼진 채
  expect(saved.hidden).toEqual(expect.arrayContaining(["health", "resources"]));
  expect(saved.hidden).not.toContain("nodes");
  expect(saved.hidden).toContain("pools");
});

it("turns the old default operator layout into the new default (version 4)", () => {
  // 판 3의 운영자 기본 그대로(요약·노드·VM·클러스터 부하·경보·작업·즐겨찾기·용량 여유, 풀 꺼짐)
  const old = {
    order: [
      "summary",
      "nodes",
      "vmUsage",
      "clusterCharts",
      "alerts",
      "tasks",
      "favorites",
      "capacity",
      "pools",
    ],
    hidden: ["pools"],
    v: 3,
  };
  expect(parseLayout(JSON.stringify(old))).toEqual(DEFAULT_LAYOUT);
  // 판 표시가 없는 옛 운영자 배치(클러스터 부하 차트가 꺼짐, 용량 여유 없음)도 새 기본이 된다
  const older = {
    order: [
      "summary",
      "nodes",
      "vmUsage",
      "alerts",
      "tasks",
      "favorites",
      "pools",
      "clusterCharts",
    ],
    hidden: ["pools", "clusterCharts"],
  };
  expect(parseLayout(JSON.stringify(older))).toEqual(DEFAULT_LAYOUT);
});

it("does not force the cluster charts on for an unversioned customized layout", () => {
  // 판 표시 없는 손댄 배치(경보를 앞에, 클러스터 부하 꺼짐) — 판 2의 "한 번 켜 주기"는 없어졌다(판 4 기본은 꺼짐)
  const old = {
    order: [
      "alerts",
      "summary",
      "nodes",
      "vmUsage",
      "tasks",
      "favorites",
      "pools",
      "clusterCharts",
    ],
    hidden: ["pools", "clusterCharts"],
  };
  const migrated = parseLayout(JSON.stringify(old));
  expect(migrated.hidden).toContain("clusterCharts");
  expect(migrated.order.slice(0, 3)).toEqual(["alerts", "health", "resources"]);
  expect(migrated.order.indexOf("clusterCharts")).toBeGreaterThan(migrated.order.indexOf("pools"));
});

it("keeps a customized layout and splits its summary in place (version 4)", () => {
  // 손댄 배치: 경보를 맨 앞에, 클러스터 부하 켬, 용량 여유 끔 → 순서·켜짐 그대로, 요약 자리에 상태 띠 + 자원 줄
  const old = {
    order: [
      "alerts",
      "summary",
      "nodes",
      "clusterCharts",
      "vmUsage",
      "tasks",
      "favorites",
      "capacity",
      "pools",
    ],
    hidden: ["capacity", "pools"],
    v: 3,
  };
  const migrated = parseLayout(JSON.stringify(old));
  expect(migrated.order).toEqual([
    "alerts",
    "health",
    "resources",
    "nodes",
    "clusterCharts",
    "vmUsage",
    "tasks",
    "favorites",
    "capacity",
    "pools",
  ]);
  expect(migrated.hidden).toEqual(["capacity", "pools"]);
  expect(presetOf(migrated)).toBeUndefined();
  // 끈 요약은 둘 다 끈 채, 옛 "최소" 프리셋은 그대로 "최소"
  const minimal = parseLayout(
    JSON.stringify({
      order: ["summary", "alerts", "tasks", "nodes"],
      hidden: ["nodes", "vmUsage", "pools", "clusterCharts", "favorites", "capacity"],
      v: 3,
    }),
  );
  expect(presetOf(minimal)).toBe("minimal");
  // 새 판으로 저장한 배치는 다시 옮기지 않는다(사용자가 옛 기본과 같게 골라도 그대로)
  const again = toggle(DEFAULT_LAYOUT, "clusterCharts", true);
  writeLayout("carol", again);
  expect(JSON.parse(localStorage.getItem(`opl.carol.${LAYOUT_KEY}`)!).v).toBe(LAYOUT_VERSION);
  expect(readLayout("carol")).toEqual(again);
});

it("keeps a capacity preset saved before the capacity widget as the capacity preset", () => {
  // 계획 81 전에 저장한 용량 프리셋(용량 여유 위젯이 없음) → 끝에 붙어도 그대로 "용량" 프리셋이다(리뷰 1 S6)
  // 판 2(맵 축소판이 있던 때)의 용량 프리셋 → 맵은 버리고 용량 여유가 끝에 붙는다
  const before = ["summary", "nodes", "pools", "clusterCharts", "vmUsage"];
  const off = ["alerts", "tasks", "favorites"];
  const saved = parseLayout(
    JSON.stringify({ order: [...before, "map", ...off], hidden: off, v: 2 }),
  );
  // 요약 숫자는 상태 띠 + 자원 줄(판 4)
  expect(saved.order.filter((w) => !saved.hidden.includes(w))).toEqual([
    "health",
    "resources",
    ...before.slice(1),
    "capacity",
  ]);
  expect(presetOf(saved)).toBe("capacity");
});

it("migrates an unversioned operator layout with the map thumbnail to the new default", () => {
  // 판 표시 없는 옛 운영자 배치(맵 축소판 켜짐, 클러스터 부하 꺼짐, 용량 여유 없음) — 맵을 버리면 옛 기본이라 새 기본이 된다
  const order = [
    "summary",
    "nodes",
    "vmUsage",
    "alerts",
    "tasks",
    "map",
    "favorites",
    "pools",
    "clusterCharts",
  ];
  const migrated = parseLayout(JSON.stringify({ order, hidden: ["pools", "clusterCharts"] }));
  expect(migrated).toEqual(DEFAULT_LAYOUT);
});

it("saves the layout per user in the browser", () => {
  writeLayout("alice", presetLayout("capacity"));
  expect(localStorage.getItem(`opl.alice.${LAYOUT_KEY}`)).toContain('"order"');
  expect(readLayout("alice")).toEqual(presetLayout("capacity"));
  expect(readLayout("bob")).toEqual(DEFAULT_LAYOUT);
});

it("keeps a version 4 layout as it was and reads the columns of version 5", () => {
  // 판 4(열 없음): 순서·켜짐 그대로, 모두 기본 열
  const v4 = {
    order: ["alerts", "health", "resources", "nodes", "vmUsage", "tasks", "favorites", "capacity"],
    hidden: ["favorites"],
    v: 4,
  };
  const old = parseLayout(JSON.stringify(v4));
  expect(old.order.slice(0, 8)).toEqual(v4.order);
  expect(old.hidden).toEqual(expect.arrayContaining(["favorites", "pools", "clusterCharts"]));
  expect(old.place).toEqual({});
  // 판 4 이전에 `place`가 있었어도(손댄 값) 읽지 않는다
  expect(parseLayout(JSON.stringify({ ...v4, place: { alerts: "main" } })).place).toEqual({});
  // 판 5: 다른 열로 옮긴 위젯만 남긴다(기본 열·한 줄 전체 위젯·모르는 값은 버린다)
  const v5 = parseLayout(
    JSON.stringify({
      ...v4,
      v: 5,
      place: { alerts: "main", nodes: "main", health: "side", tasks: "up", gone: "side" },
    }),
  );
  expect(v5.place).toEqual({ alerts: "main" });
  expect(placeOf(v5, "alerts")).toBe("main");
  expect(placeOf(v5, "tasks")).toBe("side");
  expect(placeOf(v5, "health")).toBe("full");
  // 저장하고 다시 읽어도 같다
  writeLayout("dave", v5);
  expect(JSON.parse(localStorage.getItem(`opl.dave.${LAYOUT_KEY}`)!).v).toBe(5);
  expect(readLayout("dave")).toEqual(v5);
  // 열을 옮긴 배치는 프리셋이 아니다
  expect(presetOf({ ...DEFAULT_LAYOUT, place: { tasks: "main" } })).toBeUndefined();
});

it("puts full-width widgets alone and pairs the main and side widgets between them", () => {
  expect(
    rowsOf(["health", "resources", "nodes", "vmUsage", "alerts", "tasks", "capacity", "favorites"]),
  ).toEqual([
    { kind: "full", id: "health" },
    { kind: "full", id: "resources" },
    // 노드별 현황도 왼쪽 열 — 오른쪽 기둥(경보·작업·용량 여유·즐겨찾기)이 자원 줄 바로 아래에서 시작한다
    {
      kind: "split",
      main: ["nodes", "vmUsage"],
      side: ["alerts", "tasks", "capacity", "favorites"],
    },
  ]);
  // 옮긴 열(판 5)
  expect(rowsOf(["nodes", "alerts"], (id) => (id === "alerts" ? "main" : "main"))).toEqual([
    { kind: "split", main: ["nodes", "alerts"], side: [] },
  ]);
  expect(rowsOf(["alerts", "health", "tasks"])).toEqual([
    { kind: "split", main: [], side: ["alerts"] },
    { kind: "full", id: "health" },
    { kind: "split", main: [], side: ["tasks"] },
  ]);
});
