import {
  DEFAULT_LAYOUT,
  LAYOUT_KEY,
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
  // 운영자 기본: 요약·노드별 현황·VM별 사용량·경보·작업·맵(+ 지난 홈의 즐겨찾기, 용량 여유)
  expect(DEFAULT_LAYOUT.order.filter((w) => !DEFAULT_LAYOUT.hidden.includes(w))).toEqual([
    "summary",
    "nodes",
    "vmUsage",
    "alerts",
    "tasks",
    "map",
    "favorites",
    // 용량 여유(계획 81)는 끝 — 왼쪽 열 맨 아래
    "capacity",
  ]);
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
    rowsOf(["summary", "nodes", "vmUsage", "alerts", "tasks", "clusterCharts", "map"]),
  ).toEqual([
    { kind: "full", id: "summary" },
    // 노드별 현황도 왼쪽 열 — 오른쪽 기둥이 요약 바로 아래에서 시작한다
    {
      kind: "split",
      main: ["nodes", "vmUsage", "clusterCharts"],
      side: ["alerts", "tasks", "map"],
    },
  ]);
  expect(rowsOf(["alerts", "summary", "tasks"])).toEqual([
    { kind: "split", main: [], side: ["alerts"] },
    { kind: "full", id: "summary" },
    { kind: "split", main: [], side: ["tasks"] },
  ]);
});
