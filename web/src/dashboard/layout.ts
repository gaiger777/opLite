// 홈 화면 구성(계획 80-5): 위젯 목록·프리셋·사용자별 저장(`{user}.home.layout`, 브라우저 — 서버 사용자 설정은 범위 밖).
// 그리기와 떨어진 순수 함수다.
import { readUserPref, writeUserPref } from "@/lib/prefs";

/** 위젯(보이는 순서의 기본). 이름·설명 문구는 `home.widget.<id>`·`home.widgetHint.<id>`. */
export type Column = "main" | "side";

export const WIDGETS = [
  "health",
  "resources",
  "nodes",
  "vmUsage",
  "alerts",
  "tasks",
  "pools",
  "clusterCharts",
  "favorites",
  "capacity",
] as const;
/**
 * 에너지 카드(계획 93-7)는 전력 원천이 있는 클러스터에서만 나오는 위젯이라 `WIDGETS`(늘 있는 위젯 — 프리셋·옛 배치 옮기기의
 * 기준)에 넣지 않는다. 저장한 배치에 없으면 `withEnergy`가 용량 여유 뒤에 켜진 채 끼운다. 사용자가 끄거나 옮기면 그 배치에
 * 남는다(`parseLayout`이 버리지 않는다).
 */
export const ENERGY = "energy";
/** GPU 카드(계획 94-8b): 에너지 카드처럼 GPU를 알린 노드가 있는 클러스터에서만 나온다(`withGpuCard`). */
export const GPU = "gpu";
export type WidgetId = (typeof WIDGETS)[number] | typeof ENERGY | typeof GPU;

/**
 * 위젯 자리: `full`은 한 줄 전체, 나머지는 넓은 화면에서 두 열(`main` 왼쪽 넓게, `side` 오른쪽 고정 폭 기둥)로 이어 쌓는다.
 * 노드별 현황도 왼쪽이다 — 오른쪽 기둥(경보·작업)이 상태 띠·자원 줄 바로 아래, 노드별 현황과 같은 높이에서 시작한다(사용자
 * 피드백: 기둥이 VM별 사용량 줄에서 시작해 노드 카드 옆이 비었다). 좁은 화면·휴대폰은 한 열이다.
 */
export const PLACE: Record<WidgetId, "full" | Column> = {
  health: "full",
  resources: "full",
  nodes: "main",
  vmUsage: "main",
  clusterCharts: "main",
  alerts: "side",
  tasks: "side",
  pools: "side",
  favorites: "side",
  // 용량 여유(계획 81): 오른쪽 기둥의 좁은 카드 — 왼쪽 열 전체 폭의 긴 막대였던 것을 줄였다(클러스터 대시보드)
  capacity: "side",
  energy: "side",
  gpu: "side",
};

export const PRESETS = {
  // 클러스터 대시보드: 상태 띠 → 자원 줄(CPU·메모리·스토리지·네트워크와 작은 추세) → 왼쪽 노드·VM, 오른쪽 기둥 경보·작업·
  // 용량 여유·즐겨찾기. 큰 클러스터 부하 차트는 자원 줄이 대신한다(끈 채 둔다 — 화면 구성에서 켠다).
  operator: ["health", "resources", "nodes", "vmUsage", "alerts", "tasks", "capacity", "favorites"],
  // 용량 여유는 끝 — 옛 용량 프리셋(요약 → 상태 띠·자원 줄)을 저장한 사용자가 그대로 "용량" 프리셋이다
  capacity: ["health", "resources", "nodes", "pools", "clusterCharts", "vmUsage", "capacity"],
  // 옛 "최소"의 요약 숫자(CPU·메모리 포함)를 잃지 않게 자원 줄도 둔다
  minimal: ["health", "resources", "alerts", "tasks"],
} as const satisfies Record<string, readonly WidgetId[]>;
export type PresetName = keyof typeof PRESETS;

/**
 * 저장 판. 판 1(표시 없음) → 2: 클러스터 부하 차트가 기본으로 켜졌다(판 4에서 다시 기본 꺼짐 — 옛 배치에서 억지로 켜지
 * 않는다, 사용자가 둔 대로다). 판 3: 오른쪽 맵 축소판(`map`)을 뺐다 —
 * 맵은 노드별 현황의 "맵" 보기와 큰 맵 서랍 하나다(사용자 피드백 — 겹침). 옛 배치의 `map`은 모르는 위젯이라 버린다.
 * 용량 여유(`capacity`, 계획 81)는 판을 올리지 않는다 — 저장 뒤에 생긴 위젯이라 `parseLayout`이 끝에 켜진 채 붙인다.
 * 판 4(클러스터 대시보드): 요약 숫자(`summary`)가 상태 띠(`health`)와 자원 줄(`resources`)로 나뉘었다 — 옛 배치의 `summary`
 * 자리에 둘을 넣는다. 옛 운영자 기본 그대로인 배치는 새 기본이 된다(클러스터 부하 차트 끔, 용량 여유는 오른쪽 기둥).
 * 판 5(대시보드에서 바로 편집): 위젯마다 열(`place` — 왼쪽 넓은 열·오른쪽 기둥)을 바꿀 수 있다. 판 4까지의 배치는 순서·켜짐
 * 그대로 모두 기본 열이다.
 */
export const LAYOUT_VERSION = 5;
/** 판 3까지의 운영자 기본에서 켜진 위젯(`summary`는 이미 둘로 바꾼 뒤, 클러스터 부하 차트는 빼고 견준다) */
const OLD_OPERATOR: readonly WidgetId[] = [
  "health",
  "resources",
  "nodes",
  "vmUsage",
  "alerts",
  "tasks",
  "favorites",
  "capacity",
];

export interface HomeLayout {
  /** 모든 위젯의 순서(켜지 않은 것도 자리를 기억한다) */
  order: WidgetId[];
  hidden: WidgetId[];
  /** 기본 자리(`PLACE`)와 다른 열로 옮긴 위젯(판 5 — 대시보드에서 바로 편집). 한 줄 전체 위젯은 열이 없다. */
  place: Partial<Record<WidgetId, Column>>;
}

/** 위젯이 그려질 자리: 한 줄 전체이거나, 옮긴 열이거나, 기본 열 */
export function placeOf(layout: HomeLayout, id: WidgetId): "full" | Column {
  return PLACE[id] === "full" ? "full" : (layout.place[id] ?? PLACE[id]);
}

/** 프리셋: 켠 위젯을 그 순서로 앞에, 나머지는 기본 순서로 뒤에 끈 채(열은 기본 자리) */
export function presetLayout(name: PresetName): HomeLayout {
  const on: readonly WidgetId[] = PRESETS[name];
  const off = WIDGETS.filter((w) => !on.includes(w));
  return { order: [...on, ...off], hidden: off, place: {} };
}

export const DEFAULT_LAYOUT = presetLayout("operator");

const isWidget = (v: unknown): v is WidgetId =>
  v === ENERGY || v === GPU || (WIDGETS as readonly unknown[]).includes(v);

/**
 * 저장한 글을 읽는다. 모르는 위젯은 버리고(옛 판·손댄 값), 저장 뒤에 생긴 위젯은 끝에 기본 켜짐 여부대로 붙인다. 읽을 수 없으면
 * 기본값이다.
 */
export function parseLayout(raw: string | null): HomeLayout {
  if (!raw) return DEFAULT_LAYOUT;
  try {
    const v = JSON.parse(raw) as {
      order?: unknown;
      hidden?: unknown;
      place?: unknown;
      v?: unknown;
    };
    if (!Array.isArray(v.order)) return DEFAULT_LAYOUT;
    const saved = typeof v.v === "number" ? v.v : 1;
    // 판 4 전의 `summary`는 그 자리의 상태 띠 + 자원 줄
    const split = (list: unknown[]): unknown[] =>
      saved < 4 ? list.flatMap((w) => (w === "summary" ? ["health", "resources"] : [w])) : list;
    const order = [...new Set(split(v.order).filter(isWidget))];
    const hidden = new Set(split(Array.isArray(v.hidden) ? v.hidden : []).filter(isWidget));
    for (const w of WIDGETS) {
      if (!order.includes(w)) {
        order.push(w);
        if (DEFAULT_LAYOUT.hidden.includes(w)) hidden.add(w);
      }
    }
    // 옛 운영자 기본을 그대로 쓰던 사용자는 새 기본으로(손댄 배치는 순서·켜짐을 그대로 둔다)
    // 큰 클러스터 부하 차트는 판 1의 기본에서 꺼져 있었고 판 2~3에서 켜져 있었다 — 어느 쪽이든 옛 기본이다
    const shown = order.filter((w) => !hidden.has(w) && w !== "clusterCharts");
    if (saved < 4 && shown.join() === OLD_OPERATOR.join()) {
      return DEFAULT_LAYOUT;
    }
    // 판 5의 열: 열이 있는 위젯의 다른 열만(기본 열·모르는 값은 버린다)
    const place: HomeLayout["place"] = {};
    if (saved >= 5 && typeof v.place === "object" && v.place) {
      for (const [w, col] of Object.entries(v.place)) {
        if (
          isWidget(w) &&
          PLACE[w] !== "full" &&
          PLACE[w] !== col &&
          (col === "main" || col === "side")
        ) {
          place[w] = col;
        }
      }
    }
    return { order, hidden: order.filter((w) => hidden.has(w)), place };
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

export type Row =
  { kind: "full"; id: WidgetId } | { kind: "split"; main: WidgetId[]; side: WidgetId[] };

/**
 * 보이는 위젯을 줄로: `full`은 혼자, 그 사이에 이어진 `main`·`side`는 한 줄의 두 열이다(넓은 화면). 한쪽 열만 있으면 그 열이
 * 줄 전체를 쓴다(`DashboardPage`). 자리는 `place`(옮긴 열 — `placeOf`)가 정한다.
 */
export function rowsOf(
  visible: readonly WidgetId[],
  place: (id: WidgetId) => "full" | Column = (id) => PLACE[id],
): Row[] {
  const rows: Row[] = [];
  for (const id of visible) {
    const at = place(id);
    if (at === "full") {
      rows.push({ kind: "full", id });
      continue;
    }
    let last = rows.at(-1);
    if (last?.kind !== "split") {
      last = { kind: "split", main: [], side: [] };
      rows.push(last);
    }
    last[at].push(id);
  }
  return rows;
}

/**
 * 그릴 배치(계획 93-7): 에너지 카드를 쓸 수 있으면(`on`) 배치에 없을 때 용량 여유 뒤(없으면 끝)에 켜진 채 끼우고, 쓸 수 없으면
 * 뺀다(편집 목록에도 없게). 저장한 배치는 그대로다 — 편집으로 바꾸면 이 배치가 저장된다.
 */
export function withEnergy(layout: HomeLayout, on: boolean): HomeLayout {
  const has = layout.order.includes(ENERGY);
  if (!on) {
    return has
      ? {
          ...layout,
          order: layout.order.filter((w) => w !== ENERGY),
          hidden: layout.hidden.filter((w) => w !== ENERGY),
        }
      : layout;
  }
  if (has) return layout;
  const at = layout.order.indexOf("capacity");
  const order = [...layout.order];
  order.splice(at < 0 ? order.length : at + 1, 0, ENERGY);
  return { ...layout, order };
}

/** GPU 카드(계획 94-8b)를 `withEnergy`와 같은 규칙으로: 쓸 수 있으면 배치에 없을 때 용량 여유 뒤(없으면 끝)에 켜진 채, 아니면 뺀다. */
export function withGpuCard(layout: HomeLayout, on: boolean): HomeLayout {
  const has = layout.order.includes(GPU);
  if (!on || has) {
    return on || !has
      ? layout
      : {
          ...layout,
          order: layout.order.filter((w) => w !== GPU),
          hidden: layout.hidden.filter((w) => w !== GPU),
        };
  }
  const at = layout.order.indexOf("capacity");
  const order = [...layout.order];
  order.splice(at < 0 ? order.length : at + 1, 0, GPU);
  return { ...layout, order };
}
