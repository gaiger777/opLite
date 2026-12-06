import {
  applyDrop,
  canDrop,
  presetOf,
  rowsFor,
  setColumn,
  settle,
  slotsOf,
  stepSlot,
  toggle,
} from "@/dashboard/edit/ops";
import { DEFAULT_LAYOUT, type HomeLayout, presetLayout, type WidgetId } from "@/dashboard/layout";

const L = DEFAULT_LAYOUT;
const shown = (l: HomeLayout): WidgetId[] => l.order.filter((w) => !l.hidden.includes(w));
const V = shown(L);

it("lists the drop places in screen order", () => {
  // 넓은 화면: 상태 띠·자원 줄(한 줄 전체), 두 열 줄(왼쪽 노드·VM, 오른쪽 경보·작업·용량 여유·즐겨찾기), 맨 끝
  expect(slotsOf(L, V, true)).toEqual([
    "b:health",
    "b:resources",
    "r:nodes",
    "b:nodes",
    "b:vmUsage",
    "e:nodes:main",
    "b:alerts",
    "b:tasks",
    "b:capacity",
    "b:favorites",
    "e:nodes:side",
    "r:$",
  ]);
  // 좁은 화면: 한 열
  expect(slotsOf(L, V, false)).toEqual([...V.map((w) => `b:${w}`), "r:$"]);
});

it("moves a widget inside its column and between the columns", () => {
  // 오른쪽 기둥의 최근 작업을 왼쪽 열의 VM별 사용량 앞으로
  const a = applyDrop(L, "tasks", "b:vmUsage", V, true);
  expect(a.place).toEqual({ tasks: "main" });
  expect(rowsFor(a, shown(a)).at(-1)).toEqual({
    kind: "split",
    main: ["nodes", "tasks", "vmUsage"],
    side: ["alerts", "capacity", "favorites"],
  });
  // 왼쪽 열 끝으로
  const b = applyDrop(L, "alerts", "e:nodes:main", V, true);
  expect(rowsFor(b, shown(b)).at(-1)).toEqual({
    kind: "split",
    main: ["nodes", "vmUsage", "alerts"],
    side: ["tasks", "capacity", "favorites"],
  });
  // 다시 기본 열로 옮기면 열 표시가 없어진다
  expect(applyDrop(b, "alerts", "b:tasks", shown(b), true).place).toEqual({});
  // 같은 열 안: 즐겨찾기를 경보 앞으로
  const c = applyDrop(L, "favorites", "b:alerts", V, true);
  expect(rowsFor(c, shown(c)).at(-1)).toMatchObject({
    side: ["favorites", "alerts", "tasks", "capacity"],
  });
  // 좁은 화면은 순서만(열은 그대로)
  const d = applyDrop(L, "tasks", "b:health", V, false);
  expect(shown(d)[0]).toBe("tasks");
  expect(d.place).toEqual({});
  // 숨긴 위젯은 순서 안의 자리를 지킨다
  expect(d.hidden).toEqual(L.hidden);
});

it("accepts only places that change the dashboard", () => {
  const ok = (id: WidgetId, slot: string, wide = true) => canDrop(L, id, slot, V, wide);
  // 제자리는 받는다(키보드로 든 처음 자리), 바로 뒤 칸은 같은 모양이라 받지 않는다
  expect(ok("tasks", "b:tasks")).toBe(true);
  expect(ok("tasks", "b:capacity")).toBe(false);
  expect(ok("tasks", "b:favorites")).toBe(true);
  // 한 줄 전체 위젯은 줄 사이에만
  expect(ok("health", "e:nodes:main")).toBe(false);
  expect(ok("health", "b:nodes")).toBe(false);
  expect(ok("health", "r:nodes")).toBe(true);
  expect(ok("health", "r:$")).toBe(true);
  expect(ok("health", "b:resources")).toBe(false);
  // 열 위젯은 열 안과, 두 열 줄에 붙지 않는 줄 사이에(붙으면 열 칸과 같다)
  expect(ok("alerts", "b:health")).toBe(true);
  expect(ok("alerts", "b:resources")).toBe(true);
  expect(ok("alerts", "r:nodes")).toBe(false);
  expect(ok("alerts", "r:$")).toBe(false);
  // 좁은 화면은 어디든(같은 모양만 빼고)
  expect(ok("health", "b:nodes", false)).toBe(true);
  expect(ok("health", "b:resources", false)).toBe(false);
  // 놓아도 그대로인 칸은 제자리로
  expect(settle(L, "tasks", "b:capacity", V, true)).toBe("b:tasks");
  expect(settle(L, "tasks", "b:favorites", V, true)).toBe("b:favorites");
});

it("steps one place up or down like the arrow keys", () => {
  expect(stepSlot(L, "tasks", -1, V, true)).toBe("b:alerts");
  expect(stepSlot(L, "tasks", 1, V, true)).toBe("b:favorites");
  // 오른쪽 기둥 맨 위에서 위로 → 왼쪽 열 끝
  expect(stepSlot(L, "alerts", -1, V, true)).toBe("e:nodes:main");
  // 한 줄 전체 위젯은 줄 사이로
  expect(stepSlot(L, "health", -1, V, true)).toBeNull();
  expect(stepSlot(L, "health", 1, V, true)).toBe("r:nodes");
  // 좁은 화면: 한 열 차례
  expect(stepSlot(L, "health", 1, V, false)).toBe("b:nodes");
  expect(stepSlot(L, "favorites", 1, V, false)).toBeNull();
});

it("switches columns, hides and shows widgets, and knows the presets", () => {
  const a = setColumn(L, "tasks", "main");
  expect(a.place).toEqual({ tasks: "main" });
  expect(a.order).toEqual(L.order);
  expect(setColumn(a, "tasks", "side").place).toEqual({});
  // 줄에 그 위젯뿐이면 열 끝 칸은 열만 바꾼다
  const lone = presetLayout("minimal");
  const lv = shown(lone);
  expect(rowsFor(lone, lv).at(-1)).toEqual({ kind: "split", main: [], side: ["alerts", "tasks"] });
  const moved = applyDrop(lone, "alerts", "e:alerts:main", lv, true);
  expect(rowsFor(moved, shown(moved)).at(-1)).toEqual({
    kind: "split",
    main: ["alerts"],
    side: ["tasks"],
  });

  const off = toggle(L, "vmUsage", false);
  expect(off.hidden).toContain("vmUsage");
  expect(toggle(off, "vmUsage", true).hidden).not.toContain("vmUsage");
  // 숨긴 위젯을 열 끝에 켜기(열 끝 칸의 "위젯 추가")
  const on = applyDrop(toggle(L, "pools", true), "pools", "e:nodes:main", V, true);
  expect(rowsFor(on, shown(on)).at(-1)).toMatchObject({ main: ["nodes", "vmUsage", "pools"] });
  expect(presetOf(L)).toBe("operator");
  expect(presetOf(off)).toBeUndefined();
  expect(presetOf(presetLayout("capacity"))).toBe("capacity");
});
