// 실시간 값이 바뀌어도 표가 움직이지 않는다(계획 85): 줄 차례·드나듦의 간격과 열 폭 고정
import {
  CALM_ADD_MS,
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
  lastAdd: at,
  lastSort: at,
});

describe("calmOrder", () => {
  it("shows the first rows at once", () => {
    expect(calmOrder(CALM_START, ["a", "b"], 0).order).toEqual(["a", "b"]);
  });

  it("does not follow a live re-sort until the calm interval has passed", () => {
    const s = start(["a", "b", "c"], 1_000);
    const soon = calmOrder(s, ["c", "a", "b"], 1_000 + CALM_SORT_MS - 1);
    expect(soon.order).toEqual(["a", "b", "c"]);
    // 간격이 차면 다시 본다
    expect(soon.wake).toBe(1_000 + CALM_SORT_MS);
    const later = calmOrder(soon, ["c", "a", "b"], 1_000 + CALM_SORT_MS);
    expect(later.order).toEqual(["c", "a", "b"]);
    expect(later.lastSort).toBe(1_000 + CALM_SORT_MS);
  });

  it("never re-sorts while the pointer or focus is inside the table", () => {
    const s = start(["a", "b"], 0);
    const busy = calmOrder(s, ["b", "a"], CALM_SORT_MS * 5, { busy: true });
    expect(busy.order).toEqual(["a", "b"]);
    expect(busy.wake).toBeGreaterThan(CALM_SORT_MS * 5);
    expect(calmOrder(busy, ["b", "a"], CALM_SORT_MS * 5 + 1).order).toEqual(["b", "a"]);
  });

  it("follows the order at once while a view is settling (sort values still arriving)", () => {
    expect(calmOrder(start(["a", "b"], 0), ["b", "a"], 10, { settling: true }).order).toEqual([
      "b",
      "a",
    ]);
  });

  it("removes a row at once when the table has been quiet, else at the next interval", () => {
    const quiet = calmOrder(start(["a", "b", "c"], 0), ["a", "c"], CALM_ADD_MS);
    expect(quiet.order).toEqual(["a", "c"]);
    expect(quiet.held).toEqual([]);
    // 방금 줄이 바뀐 표: 사라진 줄은 흐리게 남았다가 다음 때에 빠진다
    const soon = calmOrder(quiet, ["a"], CALM_ADD_MS + 500);
    expect(soon.order).toEqual(["a", "c"]);
    expect(soon.held).toEqual(["c"]);
    expect(soon.wake).toBe(CALM_ADD_MS * 2);
    expect(calmOrder(soon, ["a"], CALM_ADD_MS * 2).order).toEqual(["a"]);
    // 사용자가 지웠으면 곧바로
    expect(calmOrder(quiet, ["a"], CALM_ADD_MS + 500, { urgent: true }).order).toEqual(["a"]);
  });

  it("inserts a new row at its sort position when the table has been quiet", () => {
    const next = calmOrder(start(["a", "c"], 0), ["a", "b", "c"], CALM_ADD_MS);
    expect(next.order).toEqual(["a", "b", "c"]);
    // 맨 위에 오는 새 줄(작업 목록)
    expect(calmOrder(start(["a", "c"], 0), ["z", "a", "c"], CALM_ADD_MS).order).toEqual([
      "z",
      "a",
      "c",
    ]);
  });

  it("swaps churning rows in one step per interval instead of shaking the table", () => {
    // soak-1이 지워지고 soak-2가 생겼다(1초 간격으로 이어진다)
    let s = start(["web", "soak-1", "db"], 0);
    s = calmOrder(s, ["web", "db"], 900);
    // 간격 안: 사라진 줄이 자리를 지킨다
    expect(s.order).toEqual(["web", "soak-1", "db"]);
    s = calmOrder(s, ["web", "soak-2", "db"], CALM_ADD_MS);
    expect(s.order).toEqual(["web", "soak-2", "db"]);
    // 간격 안에 또 바뀌면: 사라진 줄은 자리를 지키고(held) 새 줄은 기다린다 — 줄 수가 그대로다
    s = calmOrder(s, ["web", "soak-3", "db"], CALM_ADD_MS + 900);
    expect(s.order).toEqual(["web", "soak-2", "db"]);
    expect(s.held).toEqual(["soak-2"]);
    expect(s.wake).toBe(CALM_ADD_MS * 2);
    s = calmOrder(s, ["web", "soak-4", "db"], CALM_ADD_MS + 1_800);
    expect(s.order).toEqual(["web", "soak-2", "db"]);
    // 간격이 차면 한 번에 바꾼다
    s = calmOrder(s, ["web", "soak-5", "db"], CALM_ADD_MS * 2);
    expect(s.order).toEqual(["web", "soak-5", "db"]);
    expect(s.held).toEqual([]);
  });

  it("holds new rows while the user reads the table and counts them", () => {
    const s = start(["t2", "t1"], 0);
    const held = calmOrder(s, ["t4", "t3", "t2", "t1"], CALM_ADD_MS * 3, { busy: true });
    expect(held.order).toEqual(["t2", "t1"]);
    expect(held.pending).toBe(2);
    // 사용자가 누르면(또는 표를 떠나면) 곧바로
    expect(
      calmOrder(held, ["t4", "t3", "t2", "t1"], CALM_ADD_MS * 3 + 10, { busy: true, urgent: true })
        .order,
    ).toEqual(["t4", "t3", "t2", "t1"]);
    expect(calmOrder(held, ["t4", "t3", "t2", "t1"], CALM_ADD_MS * 3 + 10).pending).toBe(0);
  });

  it("applies a change the user caused at once", () => {
    const s = start(["a"], 0);
    expect(calmOrder(s, ["new", "a"], 10, { urgent: true }).order).toEqual(["new", "a"]);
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
      get scrollWidth() {
        return Math.max(
          box,
          widths().reduce((a, b) => a + b, 0),
        );
      },
      style,
      box: { clientWidth: box },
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

  it("measures afresh when the columns or the box change, and does nothing without layout", () => {
    const { table, content, widths } = fakeTable(1000, [200, 100, 100]);
    const pins = pinColumns(table, null, "k");
    content[0] = 50;
    pinColumns(table, pins, "other-columns");
    expect(widths()[0]).toBeCloseTo(50 + 750 / 3);
    const none = fakeTable(0, [1]);
    expect(pinColumns(none.table, null, "k")).toBeNull();
  });
});
