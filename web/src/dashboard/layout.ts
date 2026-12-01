// 홈 화면 구성(계획 80-5): 위젯 목록·프리셋·사용자별 저장(`{user}.home.layout`, 브라우저 — 서버 사용자 설정은 범위 밖).
// 그리기와 떨어진 순수 함수다.
import { readUserPref, writeUserPref } from "@/lib/prefs";

/** 위젯(보이는 순서의 기본). 이름·설명 문구는 `home.widget.<id>`·`home.widgetHint.<id>`. */
export const WIDGETS = [
  "summary",
  "nodes",
  "vmUsage",
  "alerts",
  "tasks",
  "pools",
  "clusterCharts",
  "favorites",
  "capacity",
] as const;
export type WidgetId = (typeof WIDGETS)[number];

/**
 * 위젯 자리: `full`은 한 줄 전체, 나머지는 넓은 화면에서 두 열(`main` 왼쪽 넓게, `side` 오른쪽 고정 폭 기둥)로 이어 쌓는다.
 * 노드별 현황도 왼쪽이다 — 오른쪽 기둥(경보·작업)이 요약 숫자 바로 아래, 노드별 현황과 같은 높이에서 시작한다(사용자 피드백:
 * 기둥이 VM별 사용량 줄에서 시작해 노드 카드 옆이 비었다). 좁은 화면·휴대폰은 한 열이다.
 */
export const PLACE: Record<WidgetId, "full" | "main" | "side"> = {
  summary: "full",
  nodes: "main",
  vmUsage: "main",
  clusterCharts: "main",
  alerts: "side",
  tasks: "side",
  pools: "side",
  favorites: "side",
  // 용량 여유(계획 81): 왼쪽 열 끝 — 오른쪽 기둥(경보·작업)과 노드 카드 자리는 그대로다
  capacity: "main",
};

export const PRESETS = {
  // 즐겨찾기는 지난 홈에 늘 있었다 — 고정한 것을 잃지 않게 기본으로 켠다(시안은 끔).
  // 클러스터 부하 차트(1시간~1년 고르기)도 켠다 — 꺼 두니 사용자가 긴 기간을 볼 곳을 잃었다(사용자 피드백).
  // 용량 여유(계획 81)는 끝에 — 저장한 배치가 있는 사용자에게 붙는 자리(`parseLayout`)와 같아 기본 배치가 흔들리지 않는다
  operator: [
    "summary",
    "nodes",
    "vmUsage",
    "clusterCharts",
    "alerts",
    "tasks",
    "favorites",
    "capacity",
  ],
  // 용량 여유는 여기서도 끝 — 이 프리셋을 저장한 사용자에게 붙는 자리와 같아 "사용자 지정"으로 바뀌어 보이지 않는다(리뷰 1 S6)
  capacity: ["summary", "nodes", "pools", "clusterCharts", "vmUsage", "capacity"],
  minimal: ["summary", "alerts", "tasks"],
} as const satisfies Record<string, readonly WidgetId[]>;
export type PresetName = keyof typeof PRESETS;

/**
 * 저장 판. 판이 오르며 새로 기본이 된 위젯은 그보다 옛 판으로 저장된 배치에서 한 번 켜 준다(사용자가 다시 끄면 새 판으로
 * 저장되므로 그 뒤로는 존중한다). 판 1(표시 없음) → 2: 클러스터 부하 차트. 판 3: 오른쪽 맵 축소판(`map`)을 뺐다 —
 * 맵은 노드별 현황의 "맵" 보기와 큰 맵 서랍 하나다(사용자 피드백 — 겹침). 옛 배치의 `map`은 모르는 위젯이라 버린다.
 * 용량 여유(`capacity`, 계획 81)는 판을 올리지 않는다 — 저장 뒤에 생긴 위젯이라 `parseLayout`이 끝에 켜진 채 붙인다.
 */
export const LAYOUT_VERSION = 3;
const NEWLY_DEFAULT: Record<number, readonly WidgetId[]> = { 2: ["clusterCharts"] };

export interface HomeLayout {
  /** 모든 위젯의 순서(켜지 않은 것도 자리를 기억한다) */
  order: WidgetId[];
  hidden: WidgetId[];
}

/** 프리셋: 켠 위젯을 그 순서로 앞에, 나머지는 기본 순서로 뒤에 끈 채 */
export function presetLayout(name: PresetName): HomeLayout {
  const on: readonly WidgetId[] = PRESETS[name];
  const off = WIDGETS.filter((w) => !on.includes(w));
  return { order: [...on, ...off], hidden: off };
}

export const DEFAULT_LAYOUT = presetLayout("operator");

const isWidget = (v: unknown): v is WidgetId => WIDGETS.includes(v as WidgetId);

/**
 * 저장한 글을 읽는다. 모르는 위젯은 버리고(옛 판·손댄 값), 저장 뒤에 생긴 위젯은 끝에 기본 켜짐 여부대로 붙인다. 읽을 수 없으면
 * 기본값이다.
 */
export function parseLayout(raw: string | null): HomeLayout {
  if (!raw) return DEFAULT_LAYOUT;
  try {
    const v = JSON.parse(raw) as Partial<HomeLayout> & { v?: unknown };
    if (!Array.isArray(v.order)) return DEFAULT_LAYOUT;
    const order = [...new Set(v.order.filter(isWidget))];
    const hidden = new Set((Array.isArray(v.hidden) ? v.hidden : []).filter(isWidget));
    const saved = typeof v.v === "number" ? v.v : 1;
    for (let n = saved + 1; n <= LAYOUT_VERSION; n += 1) {
      for (const w of NEWLY_DEFAULT[n] ?? []) {
        hidden.delete(w);
        // 운영자 프리셋에서 앞에 오는 위젯 바로 뒤로(옛 기본 순서에서는 맨 뒤쪽이었다)
        const preset: readonly WidgetId[] = PRESETS.operator;
        const before = preset[preset.indexOf(w) - 1];
        if (order.includes(w) && before && order.includes(before)) {
          order.splice(order.indexOf(w), 1);
          order.splice(order.indexOf(before) + 1, 0, w);
        }
      }
    }
    for (const w of WIDGETS) {
      if (!order.includes(w)) {
        order.push(w);
        if (DEFAULT_LAYOUT.hidden.includes(w)) hidden.add(w);
      }
    }
    return { order, hidden: order.filter((w) => hidden.has(w)) };
  } catch {
    return DEFAULT_LAYOUT;
  }
}

export const LAYOUT_KEY = "home.layout";

export function readLayout(user: string): HomeLayout {
  return parseLayout(readUserPref(user, LAYOUT_KEY));
}

export function writeLayout(user: string, layout: HomeLayout) {
  writeUserPref(user, LAYOUT_KEY, JSON.stringify({ ...layout, v: LAYOUT_VERSION }));
}

/** 켜고 끄기 */
export function toggle(layout: HomeLayout, id: WidgetId, on: boolean): HomeLayout {
  const hidden = layout.hidden.filter((w) => w !== id);
  return {
    ...layout,
    hidden: on ? hidden : layout.order.filter((w) => hidden.includes(w) || w === id),
  };
}

/** `id`를 `to` 자리(순서 안의 번호)로 옮긴다. 범위를 넘으면 끝에 맞춘다. */
export function moveTo(layout: HomeLayout, id: WidgetId, to: number): HomeLayout {
  const rest = layout.order.filter((w) => w !== id);
  const at = Math.max(0, Math.min(rest.length, to));
  const order = [...rest.slice(0, at), id, ...rest.slice(at)];
  return { order, hidden: order.filter((w) => layout.hidden.includes(w)) };
}

/** 고른 프리셋과 같으면 그 이름 */
export function presetOf(layout: HomeLayout): PresetName | undefined {
  return (Object.keys(PRESETS) as PresetName[]).find((name) => {
    const p = presetLayout(name);
    const shown = (l: HomeLayout) => l.order.filter((w) => !l.hidden.includes(w)).join();
    return shown(p) === shown(layout);
  });
}

export type Row =
  { kind: "full"; id: WidgetId } | { kind: "split"; main: WidgetId[]; side: WidgetId[] };

/**
 * 보이는 위젯을 줄로: `full`은 혼자, 그 사이에 이어진 `main`·`side`는 한 줄의 두 열이다(넓은 화면). 한쪽 열만 있으면 그 열이
 * 줄 전체를 쓴다(`DashboardPage`).
 */
export function rowsOf(visible: readonly WidgetId[]): Row[] {
  const rows: Row[] = [];
  for (const id of visible) {
    const place = PLACE[id];
    if (place === "full") {
      rows.push({ kind: "full", id });
      continue;
    }
    let last = rows.at(-1);
    if (last?.kind !== "split") {
      last = { kind: "split", main: [], side: [] };
      rows.push(last);
    }
    last[place].push(id);
  }
  return rows;
}
