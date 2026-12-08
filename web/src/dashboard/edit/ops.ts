// 대시보드에서 바로 편집(편집 모드)의 순수 함수: 켜고 끄기, 프리셋 알아보기, 놓을 칸과 놓기, 열 바꾸기. 편집 모드 조각과 함께
// 늦게 읽는다(첫 화면 묶음에 넣지 않는다 — 홈은 첫 화면이다).
//
// 칸(`Slot`)은 화면의 놓을 자리다. 넓은 화면(두 열):
//   `b:<id>`        그 위젯 앞(열 위젯이면 그 열 안, 한 줄 전체 위젯이면 그 줄 앞)
//   `e:<첫 위젯>:<열>` 두 열 줄의 그 열 끝(줄은 보이는 순서의 첫 위젯으로 부른다)
//   `r:<첫 위젯>`    두 열 줄 앞(한 줄 전체 위젯만)
//   `r:$`           맨 끝
// 좁은 화면(한 열)은 `b:<id>`와 `r:$`뿐이다. 칸 차례(`slotsOf`)는 화면의 문서 차례와 같다 — 키보드 화살표와 위·아래 단추가
// 이 차례로 옮긴다.
import {
  type Column,
  ENERGY,
  GPU,
  type HomeLayout,
  PLACE,
  placeOf,
  PRESETS,
  type PresetName,
  presetLayout,
  type Row,
  rowsOf,
  type WidgetId,
} from "@/dashboard/layout";

export type Slot = string;

/** 켜고 끄기(끈 위젯도 순서 안의 자리와 열을 기억한다) */
export function toggle(layout: HomeLayout, id: WidgetId, on: boolean): HomeLayout {
  const hidden = layout.hidden.filter((w) => w !== id);
  return {
    ...layout,
    hidden: on ? hidden : layout.order.filter((w) => hidden.includes(w) || w === id),
  };
}

const shownOf = (l: HomeLayout) => l.order.filter((w) => !l.hidden.includes(w));
// 프리셋 알아보기는 에너지 카드(있을 때만 나오는 위젯 — 계획 93-7)·GPU 카드(계획 94-8b)를 보지 않는다
const presetShown = (l: HomeLayout) => shownOf(l).filter((w) => w !== ENERGY && w !== GPU);

/** 고른 프리셋과 같으면 그 이름(보이는 위젯·순서가 같고, 보이는 위젯을 다른 열로 옮기지 않았다) */
export function presetOf(layout: HomeLayout): PresetName | undefined {
  const shown = presetShown(layout);
  if (shown.some((w) => layout.place[w])) return undefined;
  return (Object.keys(PRESETS) as PresetName[]).find(
    (name) => shownOf(presetLayout(name)).join() === shown.join(),
  );
}

export const rowsFor = (layout: HomeLayout, visible: readonly WidgetId[]): Row[] =>
  rowsOf(visible, (id) => placeOf(layout, id));

/** 두 열 줄의 위젯(보이는 순서) */
const members = (row: Row & { kind: "split" }, visible: readonly WidgetId[]) =>
  visible.filter((w) => row.main.includes(w) || row.side.includes(w));

/** 두 열 줄의 이름(첫 위젯) */
export const rowKey = (row: Row & { kind: "split" }, visible: readonly WidgetId[]) =>
  members(row, visible)[0]!;

/** 칸 차례(화면의 문서 차례) */
export function slotsOf(layout: HomeLayout, visible: readonly WidgetId[], wide: boolean): Slot[] {
  if (!wide) return [...visible.map((w) => `b:${w}`), "r:$"];
  const out: Slot[] = [];
  for (const row of rowsFor(layout, visible)) {
    if (row.kind === "full") {
      out.push(`b:${row.id}`);
      continue;
    }
    const key = rowKey(row, visible);
    out.push(`r:${key}`);
    for (const col of ["main", "side"] as const) {
      out.push(...row[col].map((w) => `b:${w}`), `e:${key}:${col}`);
    }
  }
  out.push("r:$");
  return out;
}

/** `id`를 `at` 앞(또는 뒤)으로, `col`이 있으면 그 열로 */
function put(
  layout: HomeLayout,
  id: WidgetId,
  at: { before: WidgetId } | { after: WidgetId } | null,
  col?: Column,
): HomeLayout {
  const rest = layout.order.filter((w) => w !== id);
  const i =
    at === null
      ? rest.length
      : "before" in at
        ? rest.indexOf(at.before)
        : rest.indexOf(at.after) + 1;
  const order = [...rest.slice(0, i), id, ...rest.slice(i)];
  const place = { ...layout.place };
  if (col && PLACE[id] !== "full") {
    if (col === PLACE[id]) delete place[id];
    else place[id] = col;
  }
  return { order, hidden: order.filter((w) => layout.hidden.includes(w)), place };
}

/** `slot`에 놓은 배치(`visible`은 지금 보이는 위젯 — 놓는 위젯이 꺼져 있었어도 된다) */
export function applyDrop(
  layout: HomeLayout,
  id: WidgetId,
  slot: Slot,
  visible: readonly WidgetId[],
  wide: boolean,
): HomeLayout {
  const [kind, a, col] = slot.split(":") as [string, string, Column | undefined];
  if (slot === `b:${id}`) return layout;
  if (kind === "b") {
    const x = a as WidgetId;
    const at = placeOf(layout, x);
    return put(layout, id, { before: x }, wide && at !== "full" ? at : undefined);
  }
  if (kind === "e") {
    const row = rowsFor(layout, visible).find(
      (r): r is Row & { kind: "split" } => r.kind === "split" && rowKey(r, visible) === a,
    );
    if (!row || !col) return layout;
    const anchor =
      row[col].filter((w) => w !== id).at(-1) ??
      members(row, visible)
        .filter((w) => w !== id)
        .at(-1);
    // 줄에 이 위젯뿐이면 자리는 그대로, 열만
    return anchor ? put(layout, id, { after: anchor }, col) : setColumn(layout, id, col);
  }
  // r:<첫 위젯>은 그 줄 앞, r:$는 맨 끝
  return a === "$" ? put(layout, id, null) : put(layout, id, { before: a as WidgetId });
}

/** 화면에 보이는 모양(같으면 옮겨도 달라지는 것이 없다) */
function shape(layout: HomeLayout, visible: readonly WidgetId[], wide: boolean): string {
  const shown = layout.order.filter((w) => visible.includes(w));
  return wide ? JSON.stringify(rowsFor(layout, shown)) : shown.join();
}

/**
 * 놓을 수 있는지: 한 줄 전체 위젯은 줄 사이에만, 열 위젯은 열 안과(두 열 줄에 붙지 않은) 줄 사이에. 놓아도 보이는 모양이
 * 같은 칸은 받지 않는다(제자리 `b:<id>`만 받는다 — 키보드로 든 처음 자리).
 */
export function canDrop(
  layout: HomeLayout,
  id: WidgetId,
  slot: Slot,
  visible: readonly WidgetId[],
  wide: boolean,
): boolean {
  if (slot === `b:${id}`) return visible.includes(id);
  if (wide) {
    const [kind, a] = slot.split(":") as [string, string];
    const columnSlot = kind === "e" || (kind === "b" && placeOf(layout, a as WidgetId) !== "full");
    if (PLACE[id] === "full") {
      if (columnSlot) return false;
    } else if (!columnSlot) {
      // 열 위젯을 줄 사이에: 앞뒤가 두 열 줄이면 그 줄에 붙을 뿐이다(열 칸과 같다)
      if (kind === "r" && a !== "$") return false;
      const rest = visible.filter((w) => w !== id);
      const rows = rowsFor(layout, rest);
      const i = a === "$" ? rows.length : rows.findIndex((r) => r.kind === "full" && r.id === a);
      if (rows[i - 1]?.kind === "split") return false;
    }
  }
  return (
    shape(applyDrop(layout, id, slot, visible, wide), visible, wide) !==
    shape(layout, visible, wide)
  );
}

/** 놓아도 그대로인 칸이면 제자리 칸으로(포인터가 제 카드 바로 아래 틈에 있을 때 "놓을 수 없음" 대신 "제자리") */
export function settle(
  layout: HomeLayout,
  id: WidgetId,
  slot: Slot,
  visible: readonly WidgetId[],
  wide: boolean,
): Slot {
  return slot !== `b:${id}` &&
    visible.includes(id) &&
    shape(applyDrop(layout, id, slot, visible, wide), visible, wide) ===
      shape(layout, visible, wide)
    ? `b:${id}`
    : slot;
}

/** 위·아래 단추(키보드 화살표와 같은 차례): 제자리에서 한 칸 앞·뒤의 놓을 수 있는 칸. 없으면 null */
export function stepSlot(
  layout: HomeLayout,
  id: WidgetId,
  dir: 1 | -1,
  visible: readonly WidgetId[],
  wide: boolean,
): Slot | null {
  const ok = slotsOf(layout, visible, wide).filter((s) => canDrop(layout, id, s, visible, wide));
  const at = ok.indexOf(`b:${id}`);
  return at === -1 ? null : (ok[at + dir] ?? null);
}

/** 열 바꾸기(같은 줄의 다른 열로 — 순서 안의 자리는 그대로) */
export function setColumn(layout: HomeLayout, id: WidgetId, col: Column): HomeLayout {
  const place = { ...layout.place };
  if (PLACE[id] === col) delete place[id];
  else place[id] = col;
  return { ...layout, place };
}
