// 실시간 값이 바뀌어도 표가 움직이지 않는다(계획 85): 줄 차례·드나듦의 간격과 열 폭 고정
import {
  CALM_ADD_MS,
  CALM_BUSY_CAP_MS,
  CALM_BUSY_MS,
  CALM_SORT_MS,
  CALM_START,
  calmOrder,
  type CalmState,
  pinColumns,
  type PinTable,
} from "@/components/data-table/calm";

const start = (order: string[], at = 0): CalmState => ({
  ...CALM_START,
  order,
  lastBatch: at,
  lastSort: at,
});

describe("calmOrder", () => {
  it("shows the first rows at once", () => {
    expect(calmOrder(CALM_START, ["a", "b"], { now: 0 }).order).toEqual(["a", "b"]);
  });

  it("does not follow a live re-sort until the calm interval has passed, and says it is behind", () => {
    const s = start(["a", "b", "c"], 1_000);
    const soon = calmOrder(s, ["c", "a", "b"], { now: 1_000 + CALM_SORT_MS - 100 });
    expect(soon.order).toEqual(["a", "b", "c"]);
    expect(soon.behind).toBe(true);
    expect(soon.wake).toBe(1_000 + CALM_SORT_MS);
    const later = calmOrder(soon, ["c", "a", "b"], { now: 1_000 + CALM_SORT_MS });
    expect(later.order).toEqual(["c", "a", "b"]);
    expect(later.behind).toBe(false);
  });

  it("holds the order only while the rows were touched recently, never past the cap", () => {
    const s = start(["a", "b"], 0);
    const t0 = CALM_SORT_MS * 5;
    // 방금 줄을 만졌다: 그대로, 읽기가 끝날 때 다시 본다(1초마다 묻지 않는다)
    const busy = calmOrder(s, ["b", "a"], { now: t0, lastTouch: t0 - 1_000 });
    expect(busy.order).toEqual(["a", "b"]);
    expect(busy.wake).toBe(t0 - 1_000 + CALM_BUSY_MS);
    // 손을 뗀 지 5초: 따른다
    expect(
      calmOrder(busy, ["b", "a"], { now: t0 + CALM_BUSY_MS, lastTouch: t0 - 1_000 }).order,
    ).toEqual(["b", "a"]);
    // 포커스가 줄에 머물러도(멈춘 포인터·벽 화면) 상한을 넘겨 얼지 않는다
    let held = calmOrder(s, ["b", "a"], { now: t0, focused: true });
    expect(held.order).toEqual(["a", "b"]);
    expect(held.wake).toBe(t0 + CALM_BUSY_CAP_MS);
    held = calmOrder(held, ["b", "a"], { now: t0 + CALM_BUSY_CAP_MS - 1, focused: true });
    expect(held.order).toEqual(["a", "b"]);
    held = calmOrder(held, ["b", "a"], { now: t0 + CALM_BUSY_CAP_MS, focused: true });
    expect(held.order).toEqual(["b", "a"]);
  });

  it("follows the order at once while a view is settling (sort values still arriving)", () => {
    expect(calmOrder(start(["a", "b"], 0), ["b", "a"], { now: 10, settling: true }).order).toEqual([
      "b",
      "a",
    ]);
  });

  it("removes a row at once when the table has been quiet, else within one interval", () => {
    const quiet = calmOrder(start(["a", "b", "c"], 0), ["a", "c"], { now: CALM_ADD_MS });
    expect(quiet.order).toEqual(["a", "c"]);
    // 방금 줄이 바뀐 표: 사라진 줄은 남았다가(departed) 다음 때에 빠진다
    const soon = calmOrder(quiet, ["a"], { now: CALM_ADD_MS + 500 });
    expect(soon.order).toEqual(["a", "c"]);
    expect(Object.keys(soon.departed)).toEqual(["c"]);
    expect(soon.wake).toBe(CALM_ADD_MS * 2);
    const done = calmOrder(soon, ["a"], { now: CALM_ADD_MS * 2 });
    expect(done.order).toEqual(["a"]);
    expect(done.departed).toEqual({});
    // 사용자가 지웠으면 곧바로
    expect(calmOrder(quiet, ["a"], { now: CALM_ADD_MS + 500, urgent: true }).order).toEqual(["a"]);
  });

  it("never keeps a departed row longer than one interval, even while the user is reading", () => {
    const s = start(["a", "b", "c"], 0);
    const t0 = 60_000;
    let next = calmOrder(s, ["a", "c"], { now: t0, focused: true });
    expect(next.order).toEqual(["a", "b", "c"]);
    expect(next.departed).toEqual({ b: t0 });
    next = calmOrder(next, ["a", "c"], { now: t0 + CALM_ADD_MS - 1, focused: true });
    expect(next.order).toEqual(["a", "b", "c"]);
    next = calmOrder(next, ["a", "c"], { now: t0 + CALM_ADD_MS, focused: true });
    expect(next.order).toEqual(["a", "c"]);
    expect(next.departed).toEqual({});
  });

  it("inserts a new row at its sort position when the table has been quiet", () => {
    expect(calmOrder(start(["a", "c"], 0), ["a", "b", "c"], { now: CALM_ADD_MS }).order).toEqual([
      "a",
      "b",
      "c",
    ]);
    // 맨 위에 오는 새 줄(작업 목록)
    expect(calmOrder(start(["a", "c"], 0), ["z", "a", "c"], { now: CALM_ADD_MS }).order).toEqual([
      "z",
      "a",
      "c",
    ]);
  });

  it("swaps churning rows in one step per interval instead of shaking the table", () => {
    // soak-1이 지워지고 soak-2가 생겼다(1초 간격으로 이어진다)
    let s = start(["web", "soak-1", "db"], 0);
    s = calmOrder(s, ["web", "db"], { now: 900 });
    expect(s.order).toEqual(["web", "soak-1", "db"]);
    s = calmOrder(s, ["web", "soak-2", "db"], { now: CALM_ADD_MS });
    expect(s.order).toEqual(["web", "soak-2", "db"]);
    s = calmOrder(s, ["web", "soak-3", "db"], { now: CALM_ADD_MS + 900 });
    expect(s.order).toEqual(["web", "soak-2", "db"]);
    expect(Object.keys(s.departed)).toEqual(["soak-2"]);
    s = calmOrder(s, ["web", "soak-5", "db"], { now: CALM_ADD_MS * 2 });
    expect(s.order).toEqual(["web", "soak-5", "db"]);
    expect(s.departed).toEqual({});
  });

  it("holds new rows while the user reads the rows and lists them as pending", () => {
    const s = start(["t2", "t1"], 0);
    const t0 = CALM_ADD_MS * 3;
    const fresh = ["t4", "t3", "t2", "t1"];
    const held = calmOrder(s, fresh, { now: t0, lastTouch: t0 - 10 });
    expect(held.order).toEqual(["t2", "t1"]);
    expect(held.pending).toEqual(["t4", "t3"]);
    // "새 줄 보기": 곧바로 끼우고 끼운 줄을 알린다(포커스를 옮길 곳)
    const forced = calmOrder(held, fresh, { now: t0 + 10, lastTouch: t0, force: true });
    expect(forced.order).toEqual(fresh);
    expect(forced.inserted).toEqual(["t4", "t3"]);
    // 손을 떼면 끼운다
    expect(calmOrder(held, fresh, { now: t0 + CALM_BUSY_MS, lastTouch: t0 - 10 }).pending).toEqual(
      [],
    );
    // 계속 읽어도 상한에서는 끼운다
    expect(
      calmOrder(held, fresh, { now: t0 + CALM_BUSY_CAP_MS, lastTouch: t0 + CALM_BUSY_CAP_MS - 1 })
        .order,
    ).toEqual(fresh);
  });

  it("applies a change the user caused at once", () => {
    const s = start(["a"], 0);
    expect(calmOrder(s, ["new", "a"], { now: 10, urgent: true }).order).toEqual(["new", "a"]);
  });

  it("evaluates 5000 rows quickly (sets and maps, no quadratic scans)", () => {
    const ids = Array.from({ length: 5000 }, (_, i) => `row-${i}`);
    const fresh = [
      ...ids.slice(100).reverse(),
      ...Array.from({ length: 100 }, (_, i) => `new-${i}`),
    ];
    const s = start(ids, 0);
    calmOrder(s, fresh, { now: CALM_SORT_MS }); // 데우기
    const t0 = performance.now();
    const runs = 20;
    for (let i = 0; i < runs; i += 1) {
      calmOrder(s, fresh, { now: CALM_SORT_MS });
    }
    const each = (performance.now() - t0) / runs;
    // 재 보면 1ms 안팎이다 — 바쁜 시험 기계를 생각해 넉넉히
    expect(each).toBeLessThan(15);
  });
});

describe("pinColumns", () => {
  /** 가짜 표: 열마다 내용의 자연 폭, 남는 폭은 고르게 나눈다(자동 배치의 어림) */
  function fakeTable(box: number, content: number[]) {
    const mins = content.map(() => ({ minWidth: "" }));
    const style = { width: "" };
    const widths = () => {
      const base = content.map((c, i) => Math.max(c, parseFloat(mins[i]!.minWidth) || 0));
      if (style.width === "max-content") {
        return base;
      }
      const slack = Math.max(0, box - base.reduce((a, b) => a + b, 0));
      return base.map((w) => w + slack / base.length);
    };
    const table: PinTable = {
      width: () =>
        Math.max(
          box,
          widths().reduce((a, b) => a + b, 0),
        ),
      style,
      box: { width: () => box },
      heads: mins.map((m, i) => ({ style: m, width: () => widths()[i]! })),
    };
    return { table, content, widths };
  }

  it("keeps column widths when live content shrinks or grows within its column", () => {
    const { table, content, widths } = fakeTable(1000, [200, 100, 100]);
    let pins = pinColumns(table, null, "k");
    const first = widths();
    expect(first).toEqual([400, 300, 300]);
    // 긴 이름의 줄이 사라졌다: 열이 줄지 않는다
    content[0] = 80;
    pins = pinColumns(table, pins, "k");
    expect(widths()).toEqual(first);
    // "1 %" → "12 %", "성공" → "진행 중": 고정 폭 안이면 그대로
    content[1] = 180;
    content[2] = 290;
    pinColumns(table, pins, "k");
    expect(widths()).toEqual(first);
  });

  it("re-fits once when content outgrows its column and remembers the widest content", () => {
    const { table, content, widths } = fakeTable(600, [200, 100, 100]);
    let pins = pinColumns(table, null, "k");
    content[1] = 400; // 고정 폭을 넘었다
    pins = pinColumns(table, pins, "k");
    const grown = widths();
    expect(grown[1]).toBeGreaterThanOrEqual(400);
    // 줄었다가 같은 값이 다시 와도 더는 움직이지 않는다
    content[1] = 100;
    pins = pinColumns(table, pins, "k");
    content[1] = 400;
    pinColumns(table, pins, "k");
    expect(widths()).toEqual(grown);
  });

  it("re-fits when content outgrows its column by less than half a pixel", () => {
    const { table, content, widths } = fakeTable(1000, [200, 100, 100]);
    const pins = pinColumns(table, null, "k");
    expect(widths()).toEqual([400, 300, 300]);
    // 2배율 화면은 0.3px만 넘쳐도 가로 스크롤바를 그린다
    content[1] = 300.3;
    pinColumns(table, pins, "k");
    expect(widths().reduce((a, b) => a + b, 0)).toBeLessThanOrEqual(1000);
  });

  it("measures afresh when the columns or the box change, and does nothing without layout", () => {
    const { table, content, widths } = fakeTable(1000, [200, 100, 100]);
    const pins = pinColumns(table, null, "k");
    content[0] = 50;
    pinColumns(table, pins, "other-columns");
    expect(widths()[0]).toBeCloseTo(50 + 750 / 3);
    const none = fakeTable(0, [1]);
    expect(pinColumns(none.table, null, "k")).toBeNull();
  });

  it("leaves a table that is wider than its box unpinned (no min-width ratchet on page flips)", () => {
    const { table, content, widths } = fakeTable(500, [300, 200, 200]);
    let pins = pinColumns(table, null, "page-0");
    expect(widths()).toEqual([300, 200, 200]);
    // 다음 쪽: 내용이 좁아지면 열도 좁아진다(앞 쪽의 폭이 최소 폭으로 남지 않는다)
    content[0] = 250;
    pins = pinColumns(table, pins, "page-1");
    expect(widths()).toEqual([250, 200, 200]);
    content[0] = 400;
    pins = pinColumns(table, pins, "page-2");
    content[0] = 250;
    pinColumns(table, pins, "page-3");
    expect(widths()).toEqual([250, 200, 200]);
  });

  it("hides expanded detail rows while it measures", () => {
    const { table } = fakeTable(1000, [200, 100]);
    const calls: boolean[] = [];
    pinColumns(
      {
        ...table,
        hideDetails: (h) => calls.push(h),
      },
      null,
      "k",
    );
    expect(calls).toEqual([true, false]);
  });
});
