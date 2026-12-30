// 실시간 값이 바뀌어도 표가 움직이지 않게 하는 두 가지(계획 85 — 사용자: "표가 떨려서 보기 불편하다").
// ① 줄의 차례와 드나듦을 차분하게(`useCalmRows`) ② 열 폭을 내용에 따라 줄였다 늘렸다 하지 않게(`useStableColumns`).
// 값 자체는 늦추지 않는다 — 보이는 줄은 늘 새 자료로 그린다.
import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { lastOwnWrite } from "@/api/client";

/** 줄이 드나드는 가장 짧은 간격(한가할 때의 첫 바뀜은 곧바로). 사라진 줄이 흐리게 남는 가장 긴 시간이기도 하다. */
export const CALM_ADD_MS = 5_000;
/** 실시간 값으로 정렬된 표의 차례를 다시 맞추는 가장 짧은 간격 */
export const CALM_SORT_MS = 10_000;
/** 줄 영역을 마지막으로 만진(포인터·키·휠·터치) 뒤 이만큼은 "읽는 중"이다 */
export const CALM_BUSY_MS = 5_000;
/** 읽는 중이어도 이만큼 지나면 밀린 줄·차례를 따른다(멈춘 포인터·벽 화면이 표를 얼리지 않게) */
export const CALM_BUSY_CAP_MS = 30_000;
/** 화면을 열거나 보기를 바꾼 뒤 이 시간 동안은 차례를 곧바로 따른다(목록·실시간 값이 차례로 도착한다) */
export const CALM_SETTLE_MS = 3_000;
/** 이 표 밖에서 누르거나 친 뒤 이 시간 안에 온 줄 바뀜은 사용자가 부른 것으로 본다(화면의 거름 체크·대화상자의 "만들기") */
export const USER_ACTION_MS = 1_500;
/** 이 사용자가 보낸 바꾸는 요청(만들기·지우기·동작) 뒤 이 시간 안에 온 줄 바뀜도 사용자가 부른 것이다 */
export const OWN_WRITE_MS = 10_000;

export interface CalmState {
  /** 지금 보이는 줄의 id 차례(사라졌지만 잠깐 남긴 줄 포함) */
  order: string[];
  /** 자료에서 사라졌지만 남긴 줄 → 사라진 때(ms). `CALM_ADD_MS`를 넘겨 남지 않는다. */
  departed: Record<string, number>;
  /** 마지막으로 줄이 드나든 때·차례를 다시 맞춘 때(ms) */
  lastBatch: number;
  lastSort: number;
  /** 이어서 읽는 중이 된 때(상한을 센다) */
  busySince?: number;
  /** 다시 볼 때(ms). 기다리는 일이 없으면 없다 */
  wake?: number;
  /** 읽는 중이라 끼우지 않고 기다리는 새 줄("새 줄 n개 보기") */
  pending: string[];
  /** 보이는 차례가 정렬보다 뒤처졌다(열 머리에 "곧 다시 정렬") */
  behind: boolean;
  /** 방금 사용자가 불러(`force`) 끼운 줄 — 포커스를 옮길 곳 */
  inserted?: string[];
}

export const CALM_START: CalmState = {
  order: [],
  departed: {},
  lastBatch: -Infinity,
  lastSort: -Infinity,
  pending: [],
  behind: false,
};

export interface CalmInput {
  now: number;
  /** 줄 영역을 마지막으로 만진 때(ms) */
  lastTouch?: number;
  /** 포커스가 줄이나 줄의 단추에 있거나 줄의 메뉴가 열려 있다 */
  focused?: boolean;
  /** 사용자가 방금 이 표 밖에서 무언가를 했다(또는 바꾸는 요청을 보냈다) — 새 줄을 기다리게 하지 않는다 */
  urgent?: boolean;
  /** 화면을 막 열었거나 보기를 막 바꿨다 — 차례를 곧바로 따른다 */
  settling?: boolean;
  /** "새 줄 n개 보기"를 눌렀다 */
  force?: boolean;
}

/**
 * 새 자료의 차례(`fresh` — 정렬·거름을 마친 id들)를 화면의 차례로 옮긴다.
 * - **읽는 중**(줄 영역을 만진 지 `CALM_BUSY_MS` 안, 또는 포커스가 줄에 있음)에는 줄을 끼우지도 차례를 바꾸지도 않는다 — 읽던 줄이
 *   밀리거나 누르려던 줄이 바뀌지 않게. 기다리는 새 줄은 `pending`으로 알린다. 다만 `CALM_BUSY_CAP_MS`를 넘겨 미루지 않는다.
 * - 읽는 중이 아니면: 줄의 드나듦은 통틀어 `CALM_ADD_MS`에 한 번(한가할 때는 곧바로), 차례 다시 맞추기는 `CALM_SORT_MS`에 한 번.
 * - 사라진 줄은 다음 드나듦 때까지 자리를 지키지만(줄 수가 1초마다 늘었다 줄지 않게) 읽는 중이어도 `CALM_ADD_MS`를 넘겨 남지 않는다.
 * - `urgent`·`settling`·`force`면 드나듦을 곧바로 따른다(간격을 쓰지 않는다).
 */
export function calmOrder(prev: CalmState, fresh: readonly string[], input: CalmInput): CalmState {
  const { now, lastTouch = -Infinity, focused = false, urgent, settling, force } = input;
  if (prev.order.length === 0) {
    // 처음 채워질 때(목록을 다 읽었다)는 그대로 — 간격은 세지 않는다
    return {
      ...prev,
      order: [...fresh],
      departed: {},
      pending: [],
      behind: false,
      wake: undefined,
    };
  }
  const has = new Set(fresh);
  const shown = new Set(prev.order);
  const added = fresh.filter((id) => !shown.has(id));
  const departed: Record<string, number> = {};
  for (const id of prev.order) {
    if (!has.has(id)) {
      departed[id] = prev.departed[id] ?? now;
    }
  }
  const reading = focused || now - lastTouch < CALM_BUSY_MS;
  let busySince = reading ? (prev.busySince ?? now) : undefined;
  const capped = busySince !== undefined && now - busySince >= CALM_BUSY_CAP_MS;
  const busy = reading && !capped;
  if (capped) {
    busySince = now; // 밀린 것을 따르고 상한을 다시 센다
  }
  /** 읽는 중이 끝날 때(다시 볼 때) */
  const busyEnd =
    busySince === undefined
      ? now
      : Math.min(focused ? Infinity : lastTouch + CALM_BUSY_MS, busySince + CALM_BUSY_CAP_MS);
  const immediate = urgent || settling || force;
  let { lastBatch, lastSort } = prev;
  let order = prev.order;
  let pending: string[] = [];
  let inserted: string[] | undefined;
  const wakes: number[] = [];
  const anyDeparted = Object.keys(departed).length > 0;
  if (
    (added.length > 0 || anyDeparted) &&
    (immediate || (!busy && now - lastBatch >= CALM_ADD_MS))
  ) {
    // 사라진 줄을 빼고 새 줄을 제 자리(새 차례에서 바로 앞에 있는, 이미 보이는 줄 뒤)에 끼운다
    const addedSet = new Set(added);
    const head: string[] = [];
    const after = new Map<string, string[]>();
    let anchor: string | null = null;
    for (const id of fresh) {
      if (!addedSet.has(id)) {
        anchor = id;
      } else if (anchor === null) {
        head.push(id);
      } else {
        const list = after.get(anchor);
        if (list) {
          list.push(id);
        } else {
          after.set(anchor, [id]);
        }
      }
    }
    const next = head;
    for (const id of prev.order) {
      if (has.has(id)) {
        next.push(id);
        const more = after.get(id);
        if (more) {
          next.push(...more);
        }
      }
    }
    order = next;
    for (const id of Object.keys(departed)) {
      delete departed[id];
    }
    // 사용자가 부른 바뀜은 간격을 쓰지 않는다
    lastBatch = immediate ? lastBatch : now;
    inserted = force && added.length > 0 ? added : undefined;
  } else {
    // 사라진 줄은 읽는 중이어도 한 간격을 넘겨 남지 않는다
    const expired = new Set(
      Object.keys(departed).filter((id) => now - departed[id]! >= CALM_ADD_MS),
    );
    if (expired.size > 0) {
      order = order.filter((id) => !expired.has(id));
      for (const id of expired) {
        delete departed[id];
      }
    }
    for (const since of Object.values(departed)) {
      wakes.push(since + CALM_ADD_MS);
    }
    pending = added;
    if (added.length > 0 || Object.keys(departed).length > 0) {
      wakes.push(busy ? busyEnd : lastBatch + CALM_ADD_MS);
    }
  }
  // 차례 다시 맞추기: 살아 있는 줄의 차례가 새 차례와 다르면
  const live = order.filter((id) => has.has(id));
  const liveSet = new Set(live);
  const want = fresh.filter((id) => liveSet.has(id));
  let behind = false;
  if (live.some((id, i) => id !== want[i])) {
    if (settling || (!busy && now - lastSort >= CALM_SORT_MS)) {
      // 남긴 줄은 제자리에 둔 채 나머지만 새 차례로
      let i = 0;
      order = order.map((id) => (has.has(id) ? want[i++]! : id));
      lastSort = settling ? lastSort : now;
    } else {
      behind = true;
      wakes.push(busy ? busyEnd : lastSort + CALM_SORT_MS);
    }
  }
  const wake = wakes.length > 0 ? Math.max(Math.min(...wakes), now + 50) : undefined;
  return { order, departed, lastBatch, lastSort, busySince, wake, pending, behind, inserted };
}

/** 화면 어디서든 마지막으로 누르거나 친 곳과 때 — 표마다 "내 밖에서 한 일"인지 가린다 */
let lastInput: { at: number; target: EventTarget | null } = { at: -Infinity, target: null };
if (typeof document !== "undefined") {
  const mark = (e: Event) => {
    // 어디에도 포커스가 없을 때의 키(목록 단축키 j·k)는 "밖에서 한 일"이 아니다
    if (e.type === "keydown" && (e.target === document.body || e.target === document)) {
      return;
    }
    lastInput = { at: Date.now(), target: e.target };
  };
  document.addEventListener("pointerdown", mark, true);
  document.addEventListener("keydown", mark, true);
  document.addEventListener("click", mark, true);
}

const TOUCH_EVENTS = ["pointermove", "pointerdown", "keydown", "wheel", "touchstart"] as const;

interface Shown<T> extends CalmState {
  view: string;
  /**
   * 보이는 줄의 자료(차례가 마지막으로 바뀐 때의 것). 자료에서 줄이 사라진 바로 그 그리기에서도 그 줄을 그대로 그리는 데 쓴다 —
   * 차례는 그린 뒤에(layout effect) 맞추므로, 이것이 없으면 사라진 줄이 한 번 지워졌다가 다시 생긴다.
   */
  known: Map<string, T>;
  /** `inserted`가 바뀔 때마다 오른다 */
  flushes: number;
}

export interface CalmRows<T> {
  /** 그릴 줄(남긴 줄 포함) */
  rows: T[];
  /** 자료에서 사라졌지만 잠깐 남긴 줄의 id — 흐리게, 누를 수 없게 그리고 고르기·동작에서 뺀다 */
  departed: ReadonlySet<string>;
  /** 읽는 중이라 기다리는 새 줄의 id */
  pending: readonly string[];
  /** 보이는 차례가 정렬보다 뒤처졌다 */
  behind: boolean;
  /** "새 줄 보기": 기다리는 줄을 곧바로 끼운다 */
  flush(): void;
  /** 방금 `flush`로 끼운 줄(포커스를 옮길 곳). `n`은 끼울 때마다 오른다 */
  flushed: { ids: readonly string[]; n: number };
}

/**
 * 표에 그릴 줄: `rows`(정렬·거름을 마친 것)를 차분한 차례로(`calmOrder`). `view`(찾기·거름·정렬 — 사용자가 바꾸는 것)가 바뀌면
 * 곧바로 새 차례다. `area`는 줄 영역(tbody·ul) — 그 안을 만지거나 포커스가 그 안에 있는 동안이 "읽는 중"이다(도구 줄·열 머리는
 * 아니다). `root`는 표 전체 — 그 **밖**에서 한 입력만 "사용자가 부른 바뀜"으로 본다(표 안에서 체크하는 동안 온 줄은 끼우지 않는다).
 * `resolve`는 남긴 줄의 새 자료(목록에서는 빠졌지만 다른 곳에 있는 것 — 끝난 작업)다.
 */
export function useCalmRows<T>(
  rows: readonly T[],
  rowId: (row: T) => string,
  view: string,
  area: HTMLElement | null,
  options: {
    root?: HTMLElement | null;
    resolve?(id: string): T | undefined;
    /** 거짓이면 포커스는 "읽는 중"으로 치지 않는다(포커스가 늘 안에 갇힌 서랍 — 만진 지 얼마 안 됐는지만 본다) */
    focus?: boolean;
    /** 참이면 아무것도 하지 않고 `rows`를 그대로 돌려준다(바깥에서 이미 차분하게 만든 줄을 받는 표) */
    off?: boolean;
  } = {},
): CalmRows<T> {
  const fresh = rows.map(rowId);
  const [shown, setShown] = useState<Shown<T>>(() => ({
    ...CALM_START,
    order: fresh,
    // 실시간 값 정렬의 간격은 화면을 연 때부터 센다
    lastSort: Date.now(),
    view,
    known: new Map(rows.map((row) => [rowId(row), row])),
    flushes: 0,
  }));
  const [tick, setTick] = useState(0);
  // 지난 그리기의 자료(사라진 줄을 남길 때 쓴다)
  const last = useRef(new Map<string, T>());
  // 화면을 열었거나 보기를 바꾼 때
  const since = useRef(0);
  const seenView = useRef<string | null>(null);
  const lastTouch = useRef(-Infinity);
  const force = useRef(false);
  const root = options.root ?? null;
  useEffect(() => {
    if (!area) {
      return;
    }
    // 다시 그리지 않는다 — 때만 적어 두고 다음에 볼 때 쓴다
    const touch = () => {
      lastTouch.current = Date.now();
    };
    for (const type of TOUCH_EVENTS) {
      area.addEventListener(type, touch, { passive: true });
    }
    return () => {
      for (const type of TOUCH_EVENTS) {
        area.removeEventListener(type, touch);
      }
    };
  }, [area]);
  const freshKey = fresh.join("\n");
  const off = options.off === true;
  useLayoutEffect(() => {
    if (off) {
      return;
    }
    const now = Date.now();
    if (seenView.current !== view) {
      seenView.current = view;
      since.current = now;
    }
    const focused =
      options.focus !== false &&
      area !== null &&
      (area.contains(area.ownerDocument.activeElement) ||
        area.querySelector('[aria-haspopup="menu"][aria-expanded="true"]') !== null);
    const outside =
      !(lastInput.target instanceof Node) || root === null || !root.contains(lastInput.target);
    const within = (at: number, ms: number) => now >= at && now - at < ms;
    const urgent =
      (outside && within(lastInput.at, USER_ACTION_MS)) || within(lastOwnWrite(), OWN_WRITE_MS);
    const forced = force.current;
    force.current = false;
    // 지난 그리기의 자료(갱신 함수는 나중에 돈다 — 그때는 `last`가 이미 새 자료다)
    const before = last.current;
    const nowRows = new Map(rows.map((row) => [rowId(row), row]));
    setShown((prev) => {
      const next: CalmState =
        prev.view !== view
          ? // 사용자가 보기를 바꿨다: 새 차례 그대로
            { ...CALM_START, order: fresh, lastBatch: prev.lastBatch, lastSort: now }
          : calmOrder(prev, fresh, {
              now,
              lastTouch: lastTouch.current,
              focused,
              urgent,
              settling: now - since.current < CALM_SETTLE_MS,
              force: forced,
            });
      const same =
        prev.view === view &&
        prev.wake === next.wake &&
        prev.behind === next.behind &&
        prev.pending.join("\n") === next.pending.join("\n") &&
        prev.order.join("\n") === next.order.join("\n") &&
        !next.inserted;
      if (same) {
        return prev;
      }
      const known = new Map<string, T>();
      for (const id of next.order) {
        const row = nowRows.get(id) ?? prev.known.get(id) ?? before.get(id);
        if (row !== undefined) {
          known.set(id, row);
        }
      }
      return {
        ...next,
        view,
        known,
        inserted: next.inserted ?? prev.inserted,
        flushes: prev.flushes + (next.inserted ? 1 : 0),
      };
    });
    last.current = nowRows;
    // `fresh`·`rows`는 `freshKey`가 대신한다(같은 줄이면 다시 보지 않는다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [freshKey, view, tick, area, root, off]);
  const wake = shown.wake;
  useEffect(() => {
    if (wake === undefined) {
      return;
    }
    const timer = setTimeout(() => setTick((n) => n + 1), Math.max(0, wake - Date.now()));
    return () => clearTimeout(timer);
  }, [wake, tick]);
  // 보기가 바뀐 그 그리기에서는 새 차례를 그대로 쓴다(옛 차례가 한 번 그려지지 않게 — `onPageRows`도 한 번만)
  const current = shown.view === view && !off;
  const order = current ? shown.order : fresh;
  const byId = new Map(rows.map((row) => [rowId(row), row]));
  const out: T[] = [];
  const departed = new Set<string>();
  for (const id of order) {
    const live = byId.get(id);
    if (live !== undefined) {
      out.push(live);
      continue;
    }
    const gone = options.resolve?.(id) ?? shown.known.get(id);
    if (gone !== undefined) {
      out.push(gone);
      departed.add(id);
    }
  }
  return {
    rows: out,
    departed,
    pending: current ? shown.pending : [],
    behind: current && shown.behind,
    flush: () => {
      force.current = true;
      setTick((n) => n + 1);
    },
    flushed: { ids: shown.inserted ?? [], n: shown.flushes },
  };
}

interface Pins {
  key: string;
  /** 잴 때의 표 상자 안쪽 폭 */
  box: number;
  /** 열마다 지금까지 본 가장 넓은 내용 폭(px) */
  needs: number[];
  /** 고정한 뒤의 표 폭 — 이보다 넓어지면 어느 열의 내용이 고정 폭을 넘은 것이다 */
  total: number;
}

/**
 * 이보다 넓어지면 넘친 것이다(px). 정수로 반올림된 `scrollWidth`·`clientWidth`로는 1px보다 작게 넘친 것이 보이지 않는데, 2배율
 * 화면은 0.25px만, 확대한 화면은 0.1px만 넘쳐도 가로 스크롤바를 그린다. 배치의 가장 작은 단위(1/64px)보다 작게.
 */
const PIN_SLACK = 0.01;

/** `pinColumns`가 만지는 표의 모양(시험은 가짜 표로 돈다). 폭은 모두 소수까지의 실제 폭이다. */
export interface PinTable {
  width(): number;
  style: { width: string };
  /** 표 상자의 안쪽(테두리를 뺀) 폭 */
  box: { width(): number };
  heads: { style: { minWidth: string }; width(): number }[];
  /** 재는 동안 펼친 "자세히" 줄을 감춘다(그 긴 글이 열 폭을 정하지 않게) */
  hideDetails?(hidden: boolean): void;
}

/**
 * 열 폭을 지금 폭으로 고정한다(열 머리의 `min-width`). 그 뒤로는 내용이 짧아져도(줄이 사라지거나 "실행 중" → "정지")
 * 열이 줄지 않고, 고정 폭 안에서 길어져도 그대로다. 내용이 고정 폭을 넘어 표가 넓어졌을 때만 다시 잰다 — 그때는 지금까지
 * 본 가장 넓은 내용 폭(`needs`)을 열마다 먼저 주고 남는 폭을 나눠, 같은 값이 다시 와도 또 움직이지 않는다.
 * 표 상자의 폭이나 열 구성(`key`)이 바뀌면 처음부터 다시 잰다. 돌려주는 값이 다음 호출의 `pins`다.
 */
export function pinColumns(table: PinTable, pins: Pins | null, key: string): Pins | null {
  const box = table.box.width();
  if (box === 0) {
    return pins; // 배치가 없는 환경(jsdom)·숨은 표
  }
  const fresh = !pins || pins.key !== key || pins.box !== box;
  if (!fresh && table.width() <= pins.total + PIN_SLACK) {
    return pins; // 고정 폭을 넘은 열이 없다
  }
  const heads = table.heads;
  const clear = () => heads.forEach((h) => (h.style.minWidth = ""));
  // ① 지금 내용의 자연 폭(줄 바꿈 없이)을 재어 지금까지의 최대와 합친다
  clear();
  table.hideDetails?.(true);
  table.style.width = "max-content";
  const natural = heads.map((h) => h.width());
  table.style.width = "";
  const needs = natural.map((w, i) => Math.max(w, fresh ? 0 : (pins.needs[i] ?? 0)));
  // ② 그 폭을 먼저 주고 남는 폭을 표가 나누게 한다. 다 들어가지 않으면(긴 글이 줄을 바꾸는 표) 지금 내용대로만.
  heads.forEach((h, i) => (h.style.minWidth = `${Math.ceil(needs[i]!)}px`));
  if (table.width() > box + PIN_SLACK) {
    // 상자보다 넓은 표(가로로 미는 표·긴 글이 줄을 바꾸는 표)는 고정하지 않는다 — 고정하면 쪽을 넘기거나 값이 바뀔 때마다
    // 최소 폭만 커진다. 열 구성·쪽(`key`)이나 상자 폭이 바뀔 때 다시 본다.
    clear();
    table.hideDetails?.(false);
    return { key, box, needs, total: Infinity };
  }
  // ③ 그려진 폭으로 고정한다(합은 상자 폭을 넘지 않는다)
  const widths = heads.map((h) => h.width());
  heads.forEach((h, i) => (h.style.minWidth = `${widths[i]}px`));
  table.hideDetails?.(false);
  return { key, box, needs, total: table.width() };
}

/** 상자의 안쪽 폭(소수까지). 배치가 없는 환경(jsdom)에서는 0 */
function innerWidth(box: HTMLElement): number {
  const { borderLeftWidth, borderRightWidth } = getComputedStyle(box);
  const outer = box.getBoundingClientRect().width;
  return outer && outer - parseFloat(borderLeftWidth) - parseFloat(borderRightWidth);
}

/**
 * 표의 열 폭을 고정한다(`pinColumns`). 그릴 때마다 본다 — 넘친 열이 없으면 폭 하나 읽고 끝난다. 표 상자의 크기가 바뀌거나
 * 웹 글꼴이 다 실리면(대체 글꼴로 잰 폭은 틀리다) 새로 잰다. `el`은 표 요소(상태로 둔 ref — 휴대폰 카드 ↔ 표가 바뀌면 다시 건다).
 */
export function useStableColumns(el: HTMLTableElement | null, key: string) {
  const pins = useRef<Pins | null>(null);
  const [, redraw] = useState(0);
  useLayoutEffect(() => {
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
        width: () => el.getBoundingClientRect().width,
        style: el.style,
        box: { width: () => innerWidth(box) },
        heads,
        hideDetails: (hidden) =>
          el
            .querySelectorAll<HTMLElement>("tr[data-detail-row]")
            .forEach((tr) => (tr.style.display = hidden ? "none" : "")),
      },
      pins.current,
      key,
    );
  });
  useEffect(() => {
    const box = el?.parentElement;
    if (!el || !box) {
      return;
    }
    let alive = true;
    const again = () => {
      if (alive) {
        pins.current = null;
        redraw((n) => n + 1);
      }
    };
    void document.fonts?.ready.then(again);
    if (typeof ResizeObserver === "undefined") {
      return () => {
        alive = false;
      };
    }
    let width = innerWidth(box);
    // 표 자체의 폭도 본다: 칸 안의 부품이 제 자료를 늦게 받아(네트워크 목록의 서브넷 사용 막대) 표만 다시 그리지 않고
    // 넓어지면, 표를 다시 그리지 않는 한 고정 폭을 넘은 채(표 안 가로 스크롤) 남았다(계획 85-5).
    let table = el.getBoundingClientRect().width;
    const observer = new ResizeObserver(() => {
      const [nextWidth, nextTable] = [innerWidth(box), el.getBoundingClientRect().width];
      if (nextWidth !== width || nextTable !== table) {
        width = nextWidth;
        table = nextTable;
        redraw((n) => n + 1);
      }
    });
    observer.observe(box);
    observer.observe(el);
    return () => {
      alive = false;
      observer.disconnect();
    };
  }, [el]);
}
