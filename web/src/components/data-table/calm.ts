// 실시간 값이 바뀌어도 표가 움직이지 않게 하는 두 가지(계획 85 — 사용자: "표가 떨려서 보기 불편하다").
// ① 줄의 차례와 드나듦을 차분하게(`useCalmRows`) ② 열 폭을 내용에 따라 줄였다 늘렸다 하지 않게(`useStableColumns`).
// 값 자체는 늦추지 않는다 — 보이는 줄은 늘 새 자료로 그린다.
import { type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";

/** 새 줄을 끼워 넣는 가장 짧은 간격. 한가할 때의 첫 줄은 곧바로 보인다(만들자마자 보여야 한다). */
export const CALM_ADD_MS = 5_000;
/** 실시간 값으로 정렬된 표의 차례를 다시 맞추는 가장 짧은 간격 */
export const CALM_SORT_MS = 10_000;

export interface CalmState {
  /** 지금 보이는 줄의 id 차례(사라졌지만 잠깐 붙들어 둔 줄 포함) */
  order: string[];
  /** 붙들어 둔 줄(자료에서는 사라졌다) */
  held: string[];
  /** 마지막으로 줄을 끼워 넣은 때·차례를 다시 맞춘 때(ms) */
  lastAdd: number;
  lastSort: number;
  /** 다시 볼 때(ms). 기다리는 일이 없으면 없다 */
  wake?: number;
  /** 사용자가 표를 보고 있어 끼우지 않고 기다리는 새 줄 수("새 줄 n개 보기") */
  pending?: number;
}

export const CALM_START: CalmState = {
  order: [],
  held: [],
  lastAdd: -Infinity,
  lastSort: -Infinity,
};

/** 화면을 열거나 보기를 바꾼 뒤 이 시간 동안은 차례를 곧바로 따른다(목록·실시간 값이 차례로 도착한다) */
export const CALM_SETTLE_MS = 3_000;
/** 사용자가 누르거나 친 뒤 이 시간 안에 온 줄 바뀜은 사용자가 부른 것으로 본다(기다리게 하지 않는다) */
export const USER_ACTION_MS = 1_500;
let lastInput = -Infinity;
if (typeof document !== "undefined") {
  const mark = () => {
    lastInput = Date.now();
  };
  // 화면 어디서든: 표 밖의 거름 체크·쪽 넘기기·대화상자의 "만들기"도 사용자 동작이다
  document.addEventListener("pointerdown", mark, true);
  document.addEventListener("keydown", mark, true);
  document.addEventListener("click", mark, true);
}

/**
 * 새 자료의 차례(`fresh` — 정렬·거름을 마친 id들)를 화면의 차례로 옮긴다.
 * - 남아 있는 줄끼리의 차례는 그대로 둔다. 새 차례(실시간 값으로 정렬된 표)는 `CALM_SORT_MS`에 한 번, 사용자가 표를
 *   만지고 있지 않을 때(`busy`가 아님)만 따른다.
 * - 새 줄은 제 정렬 자리에 끼우되 `CALM_ADD_MS`에 한 번(한가할 때는 곧바로). 기다리는 새 줄이 있는 동안 사라진 줄은
 *   자리를 지키다가(`held`) 새 줄과 한 번에 바뀐다 — 몇 초마다 생겼다 지워지는 줄이 표를 위아래로 흔들지 않는다.
 * - 줄이 드나드는 것은 통틀어 `CALM_ADD_MS`에 한 번이다: 한가할 때 사라진 줄은 곧바로 빼고, 방금 바뀐 표에서는 다음 때까지
 *   흐리게 남긴다.
 * - `urgent`(사용자가 방금 무언가를 눌렀다 — 화면의 거름·쪽 넘기기·만들기·지우기)면 새 줄도 곧바로 보인다.
 */
export interface CalmHints {
  /** 포인터나 포커스가 표 안에 있다 — 차례를 다시 맞추지 않는다 */
  busy?: boolean;
  /** 사용자가 방금 무언가를 눌렀다 — 새 줄을 기다리게 하지 않는다 */
  urgent?: boolean;
  /** 화면을 막 열었거나 보기를 막 바꿨다 — 정렬 값이 아직 도착하는 중이라 차례를 곧바로 따른다 */
  settling?: boolean;
}

export function calmOrder(
  prev: CalmState,
  fresh: readonly string[],
  now: number,
  { busy = false, urgent = false, settling = false }: CalmHints = {},
): CalmState {
  if (prev.order.length === 0) {
    // 처음 채워질 때(목록을 다 읽었다)는 그대로 — 끼워 넣기 간격은 세지 않는다
    return { ...prev, order: [...fresh], held: [], wake: undefined };
  }
  const has = new Set(fresh);
  const shown = new Set(prev.order);
  const added = fresh.filter((id) => !shown.has(id));
  const gone = prev.order.filter((id) => !has.has(id));
  let { lastAdd, lastSort } = prev;
  let order = prev.order;
  let held: string[] = [];
  let wake: number | undefined;
  let pending = 0;
  if (added.length > 0 && busy && !urgent && !settling) {
    // 사용자가 표를 읽는 중(포인터·포커스가 표 안): 줄을 끼우지 않는다 — 읽던 줄이 밀리지 않게. "새 줄 n개 보기"로 알린다.
    held = gone;
    pending = added.length;
    wake = now + 1_000;
  } else if (added.length > 0 && (urgent || now - lastAdd >= CALM_ADD_MS)) {
    // 사라진 줄을 빼고 새 줄을 제 자리(새 차례에서 바로 앞에 있는, 이미 보이는 줄 뒤)에 끼운다
    const kept = order.filter((id) => has.has(id));
    const next = [...kept];
    let anchor = -1;
    for (const id of fresh) {
      const at = next.indexOf(id);
      if (at >= 0 && !added.includes(id)) {
        anchor = at;
      } else if (added.includes(id)) {
        next.splice(anchor + 1, 0, id);
        anchor += 1;
      }
    }
    order = next;
    // 사용자가 부른 바뀜은 간격을 쓰지 않는다(바로 뒤의 실시간 줄도 한 번은 곧바로)
    lastAdd = urgent ? lastAdd : now;
  } else if (added.length > 0) {
    // 새 줄은 다음 때까지 기다리고, 그동안 사라진 줄은 자리를 지킨다
    held = gone;
    wake = lastAdd + CALM_ADD_MS;
  } else if (gone.length > 0 && (urgent || settling || now - lastAdd >= CALM_ADD_MS)) {
    // 한가할 때 사라진 줄은 곧바로 뺀다(그 위의 줄은 움직이지 않는다)
    order = order.filter((id) => has.has(id));
    lastAdd = urgent || settling ? lastAdd : now;
  } else if (gone.length > 0) {
    // 방금 줄이 바뀌었다: 사라진 줄도 다음 때까지 자리를 지킨다(줄 수가 1초마다 늘었다 줄었다 하지 않게)
    held = gone;
    wake = lastAdd + CALM_ADD_MS;
  }
  // 차례 다시 맞추기: 보이는 줄(붙든 줄 빼고)의 차례가 새 차례와 다르면
  const live = order.filter((id) => has.has(id));
  const want = fresh.filter((id) => live.includes(id));
  if (live.some((id, i) => id !== want[i])) {
    if (settling || (!busy && now - lastSort >= CALM_SORT_MS)) {
      // 붙든 줄은 제자리에 둔 채 나머지만 새 차례로
      let i = 0;
      order = order.map((id) => (has.has(id) ? want[i++]! : id));
      lastSort = settling ? lastSort : now;
    } else {
      // 간격이 찰 때(이미 찼는데 사용자가 표를 보고 있으면 1초 뒤에 다시)
      const due = lastSort + CALM_SORT_MS;
      const at = due > now ? due : now + 1_000;
      wake = wake === undefined ? at : Math.min(wake, at);
    }
  }
  return { order, held, lastAdd, lastSort, wake, pending };
}

interface Shown<T> extends CalmState {
  view: string;
  /** 붙든 줄을 그릴 마지막 자료 */
  heldRows: Map<string, T>;
}

/**
 * 표에 그릴 줄: `rows`(정렬·거름을 마친 것)를 차분한 차례로. `view`(찾기·거름·정렬 — 사용자가 바꾸는 것)가 바뀌면 곧바로
 * 새 차례다. 포인터나 포커스가 `within` 안에 있는 동안은 차례를 다시 맞추지 않는다. 돌려주는 `held`는 자료에서 사라졌지만
 * 잠깐 붙들어 둔 줄의 id다(흐리게 그린다). 차례는 그리기 전에(layout effect) 맞추므로 낡은 차례가 화면에 나가지 않는다.
 */
export function useCalmRows<T>(
  rows: readonly T[],
  rowId: (row: T) => string,
  view: string,
  within: RefObject<HTMLElement | null>,
): { rows: T[]; held: ReadonlySet<string>; pending: number; flush(): void } {
  const [shown, setShown] = useState<Shown<T>>(() => ({
    ...CALM_START,
    order: rows.map(rowId),
    view,
    heldRows: new Map(),
  }));
  const [tick, setTick] = useState(0);
  // 지난 그리기의 자료(사라진 줄을 붙들 때 쓴다)
  const last = useRef(new Map<string, T>());
  // 화면을 열었거나 보기를 바꾼 때(정렬 값이 도착하는 동안은 차례를 곧바로 따른다)
  const since = useRef(0);
  const seenView = useRef<string | null>(null);
  const fresh = rows.map(rowId);
  const freshKey = fresh.join("\n");
  useLayoutEffect(() => {
    const now = Date.now();
    if (seenView.current !== view) {
      seenView.current = view;
      since.current = now;
    }
    const el = within.current;
    const busy =
      el !== null && (el.matches(":hover") || el.contains(el.ownerDocument.activeElement));
    setShown((prev) => {
      const next: CalmState =
        prev.view !== view
          ? // 사용자가 보기를 바꿨다: 새 차례 그대로. 실시간 값 정렬의 간격도 여기서부터 센다.
            { order: fresh, held: [], lastAdd: -Infinity, lastSort: now }
          : calmOrder(prev, fresh, now, {
              busy,
              urgent: now - lastInput < USER_ACTION_MS,
              settling: now - since.current < CALM_SETTLE_MS,
            });
      const same =
        prev.view === view &&
        prev.wake === next.wake &&
        (prev.pending ?? 0) === (next.pending ?? 0) &&
        prev.order.join("\n") === next.order.join("\n") &&
        prev.held.join("\n") === next.held.join("\n");
      if (same) {
        return prev;
      }
      const heldRows = new Map<string, T>();
      for (const id of next.held) {
        const row = prev.heldRows.get(id) ?? last.current.get(id);
        if (row !== undefined) {
          heldRows.set(id, row);
        }
      }
      return { ...next, view, heldRows };
    });
    last.current = new Map(rows.map((row) => [rowId(row), row]));
    // `fresh`·`rows`는 `freshKey`가 대신한다(같은 줄이면 다시 보지 않는다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [freshKey, view, tick]);
  const wake = shown.wake;
  useEffect(() => {
    if (wake === undefined) {
      return;
    }
    const timer = setTimeout(() => setTick((n) => n + 1), Math.max(0, wake - Date.now()));
    return () => clearTimeout(timer);
  }, [wake, tick]);
  const byId = new Map(rows.map((row) => [rowId(row), row]));
  const out: T[] = [];
  for (const id of shown.order) {
    const row = byId.get(id) ?? shown.heldRows.get(id);
    if (row !== undefined) {
      out.push(row);
    }
  }
  return {
    rows: out,
    held: new Set(shown.held),
    pending: shown.pending ?? 0,
    // "새 줄 보기"를 누름(그 누름이 사용자 동작으로 잡혀 곧바로 끼운다)
    flush: () => setTick((n) => n + 1),
  };
}

interface Pins {
  key: string;
  /** 잴 때의 표 상자 폭 */
  box: number;
  /** 열마다 지금까지 본 가장 넓은 내용 폭(px) */
  needs: number[];
  /** 고정한 뒤의 표 폭 — 이보다 넓어지면 어느 열의 내용이 고정 폭을 넘은 것이다 */
  total: number;
}

/** `pinColumns`가 만지는 표의 모양(시험은 가짜 표로 돈다) */
export interface PinTable {
  scrollWidth: number;
  style: { width: string };
  box: { clientWidth: number };
  heads: { style: { minWidth: string }; width(): number }[];
}

/**
 * 열 폭을 지금 폭으로 고정한다(열 머리의 `min-width`). 그 뒤로는 내용이 짧아져도(줄이 사라지거나 "실행 중" → "정지")
 * 열이 줄지 않고, 고정 폭 안에서 길어져도 그대로다. 내용이 고정 폭을 넘어 표가 넓어졌을 때만 다시 잰다 — 그때는 지금까지
 * 본 가장 넓은 내용 폭(`needs`)을 열마다 먼저 주고 남는 폭을 나눠, 같은 값이 다시 와도 또 움직이지 않는다.
 * 표 상자의 폭이나 열 구성(`key`)이 바뀌면 처음부터 다시 잰다. 돌려주는 값이 다음 호출의 `pins`다.
 */
export function pinColumns(table: PinTable, pins: Pins | null, key: string): Pins | null {
  const box = table.box.clientWidth;
  if (box === 0) {
    return pins; // 배치가 없는 환경(jsdom)·숨은 표
  }
  const fresh = !pins || pins.key !== key || pins.box !== box;
  if (!fresh && table.scrollWidth <= pins.total + 0.5) {
    return pins; // 고정 폭을 넘은 열이 없다
  }
  const heads = table.heads;
  const clear = () => heads.forEach((h) => (h.style.minWidth = ""));
  // ① 지금 내용의 자연 폭(줄 바꿈 없이)을 재어 지금까지의 최대와 합친다
  clear();
  table.style.width = "max-content";
  const natural = heads.map((h) => h.width());
  table.style.width = "";
  const needs = natural.map((w, i) => Math.max(w, fresh ? 0 : (pins.needs[i] ?? 0)));
  // ② 그 폭을 먼저 주고 남는 폭을 표가 나누게 한다. 다 들어가지 않으면(긴 글이 줄을 바꾸는 표) 지금 내용대로만.
  heads.forEach((h, i) => (h.style.minWidth = `${Math.ceil(needs[i]!)}px`));
  if (table.scrollWidth > box + 0.5) {
    clear();
  }
  // ③ 그려진 폭으로 고정한다
  const widths = heads.map((h) => h.width());
  heads.forEach((h, i) => (h.style.minWidth = `${widths[i]}px`));
  return { key, box, needs, total: table.scrollWidth };
}

/**
 * 표의 열 폭을 고정한다(`pinColumns`). 그릴 때마다 본다 — 넘친 열이 없으면 폭 하나 읽고 끝난다. 표 상자의 크기가 바뀌면
 * 다시 그려 새로 잰다.
 */
export function useStableColumns(table: RefObject<HTMLTableElement | null>, key: string) {
  const pins = useRef<Pins | null>(null);
  const [, redraw] = useState(0);
  useLayoutEffect(() => {
    const el = table.current;
    const box = el?.parentElement;
    if (!el || !box) {
      pins.current = null;
      return;
    }
    const heads = [...el.querySelectorAll<HTMLElement>("thead tr:last-child > *")].map((th) => ({
      style: th.style,
      width: () => th.getBoundingClientRect().width,
    }));
    pins.current = pinColumns(
      {
        get scrollWidth() {
          return el.scrollWidth;
        },
        style: el.style,
        box,
        heads,
      },
      pins.current,
      key,
    );
  });
  useEffect(() => {
    const box = table.current?.parentElement;
    if (!box || typeof ResizeObserver === "undefined") {
      return;
    }
    let width = box.clientWidth;
    const observer = new ResizeObserver(() => {
      if (box.clientWidth !== width) {
        width = box.clientWidth;
        redraw((n) => n + 1);
      }
    });
    observer.observe(box);
    return () => observer.disconnect();
    // 표가 생기고 사라질 때(휴대폰 카드 ↔ 표, 빈 상태) 다시 건다
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [table.current]);
}
