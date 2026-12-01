import {
  DEFAULT_LAYOUT,
  LAYOUT_KEY,
  LAYOUT_VERSION,
  moveTo,
  parseLayout,
  presetLayout,
  presetOf,
  readLayout,
  rowsOf,
  toggle,
  WIDGETS,
  writeLayout,
} from "@/dashboard/layout";

it("turns a preset into an order with the chosen widgets first and the rest hidden", () => {
  const minimal = presetLayout("minimal");
  expect(minimal.order.slice(0, 3)).toEqual(["summary", "alerts", "tasks"]);
  expect(minimal.order).toHaveLength(WIDGETS.length);
  expect(minimal.hidden).not.toContain("alerts");
  expect(minimal.hidden).toContain("nodes");
  expect(presetOf(minimal)).toBe("minimal");
  expect(presetOf(DEFAULT_LAYOUT)).toBe("operator");
  // 운영자 기본: 요약·노드별 현황·VM별 사용량·클러스터 부하 차트·경보·작업(+ 지난 홈의 즐겨찾기, 용량 여유). 맵은 노드별 현황의 보기다.
  expect(DEFAULT_LAYOUT.order.filter((w) => !DEFAULT_LAYOUT.hidden.includes(w))).toEqual([
    "summary",
    "nodes",
    "vmUsage",
    "clusterCharts",
    "alerts",
    "tasks",
    "favorites",
    // 용량 여유(계획 81)는 끝 — 왼쪽 열 맨 아래
    "capacity",
  ]);
});

it("drops the old map thumbnail widget from a saved layout (version 3)", () => {
  const old = {
    order: ["summary", "nodes", "alerts", "map", "tasks"],
    hidden: ["map"],
    v: 2,
  };
  const migrated = parseLayout(JSON.stringify(old));
  expect(migrated.order).not.toContain("map");
  expect(migrated.order.slice(0, 4)).toEqual(["summary", "nodes", "alerts", "tasks"]);
  expect(LAYOUT_VERSION).toBe(3);
});

it("reads a saved layout, drops unknown widgets and adds new ones at the end", () => {
  expect(parseLayout(null)).toEqual(DEFAULT_LAYOUT);
  expect(parseLayout("not json")).toEqual(DEFAULT_LAYOUT);
  expect(parseLayout('{"order":3}')).toEqual(DEFAULT_LAYOUT);
  const saved = parseLayout(
    JSON.stringify({ order: ["alerts", "gone", "summary", "alerts"], hidden: ["summary", "x"] }),
  );
  expect(saved.order.slice(0, 2)).toEqual(["alerts", "summary"]);
  expect(saved.order).toHaveLength(WIDGETS.length);
  // 저장 뒤에 생긴 위젯은 기본 켜짐 여부를 따른다(노드별 현황은 켜짐, 풀은 꺼짐).
  expect(saved.hidden).toContain("summary");
  expect(saved.hidden).not.toContain("nodes");
  expect(saved.hidden).toContain("pools");
});

it("turns a newly default widget on once for a layout saved before it became default", () => {
  // 판 표시가 없는 옛 운영자 배치(클러스터 부하 차트가 꺼짐) → 한 번 켜 준다
  const old = { order: [...WIDGETS], hidden: ["pools", "clusterCharts"] };
  const migrated = parseLayout(JSON.stringify(old));
  expect(migrated.hidden).toEqual(["pools"]);
  expect(presetOf(migrated)).toBe("operator");
  // 그 뒤 사용자가 끄면 새 판으로 저장되어 그대로 꺼져 있다
  writeLayout("carol", toggle(migrated, "clusterCharts", false));
  expect(JSON.parse(localStorage.getItem(`opl.carol.${LAYOUT_KEY}`)!).v).toBe(LAYOUT_VERSION);
  expect(readLayout("carol").hidden).toContain("clusterCharts");
});

it("keeps a capacity preset saved before the capacity widget as the capacity preset", () => {
  // 계획 81 전에 저장한 용량 프리셋(용량 여유 위젯이 없음) → 끝에 붙어도 그대로 "용량" 프리셋이다(리뷰 1 S6)
  // 판 2(맵 축소판이 있던 때)의 용량 프리셋 → 맵은 버리고 용량 여유가 끝에 붙는다
  const before = ["summary", "nodes", "pools", "clusterCharts", "vmUsage"];
  const off = WIDGETS.filter((w) => w !== "capacity" && !before.includes(w));
  const saved = parseLayout(
    JSON.stringify({ order: [...before, "map", ...off], hidden: off, v: 2 }),
  );
  expect(saved.order.filter((w) => !saved.hidden.includes(w))).toEqual([...before, "capacity"]);
  expect(presetOf(saved)).toBe("capacity");
});

it("migrates an unversioned operator layout: drops the map, turns cluster charts on, adds capacity", () => {
  // 판 표시 없는 옛 운영자 배치(맵 축소판 켜짐, 클러스터 부하 꺼짐, 용량 여유 없음)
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
  expect(migrated.order).not.toContain("map");
  expect(migrated.hidden).toEqual(["pools"]);
  expect(migrated.order.at(-1)).toBe("capacity");
  expect(presetOf(migrated)).toBe("operator");
});

it("saves the layout per user in the browser", () => {
  writeLayout("alice", presetLayout("capacity"));
  expect(localStorage.getItem(`opl.alice.${LAYOUT_KEY}`)).toContain('"order"');
  expect(readLayout("alice")).toEqual(presetLayout("capacity"));
  expect(readLayout("bob")).toEqual(DEFAULT_LAYOUT);
});

it("toggles and moves widgets", () => {
  const off = toggle(DEFAULT_LAYOUT, "vmUsage", false);
  expect(off.hidden).toContain("vmUsage");
  expect(toggle(off, "vmUsage", true).hidden).not.toContain("vmUsage");
  const moved = moveTo(DEFAULT_LAYOUT, "alerts", 0);
  expect(moved.order.slice(0, 2)).toEqual(["alerts", "summary"]);
  expect(moveTo(DEFAULT_LAYOUT, "summary", 99).order.at(-1)).toBe("summary");
  expect(moved.hidden).toEqual(moved.order.filter((w) => DEFAULT_LAYOUT.hidden.includes(w)));
  expect(presetOf(moved)).toBeUndefined();
});

it("puts full-width widgets alone and pairs the main and side widgets between them", () => {
  expect(
    rowsOf(["summary", "nodes", "vmUsage", "alerts", "tasks", "clusterCharts", "favorites"]),
  ).toEqual([
    { kind: "full", id: "summary" },
    // 노드별 현황도 왼쪽 열 — 오른쪽 기둥이 요약 바로 아래에서 시작한다
    {
      kind: "split",
      main: ["nodes", "vmUsage", "clusterCharts"],
      side: ["alerts", "tasks", "favorites"],
    },
  ]);
  expect(rowsOf(["alerts", "summary", "tasks"])).toEqual([
    { kind: "split", main: [], side: ["alerts"] },
    { kind: "full", id: "summary" },
    { kind: "split", main: [], side: ["tasks"] },
  ]);
});
