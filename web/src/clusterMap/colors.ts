// 클러스터 지도의 색(계획 70 §7.4): 모두 디자인 토큰(`var(--…)`)과 `color-mix`라 밝음·어둠 테마가 같은 코드다. 면 밝기는
// 그리는 쪽이 `shade()`로 셈한다. 대비 시험(`colors.test.ts`)이 이 표를 두 테마의 `--card` 위에서 잰다.
import type { BarTone, TileTone } from "@/clusterMap/layout";
import type { Heat, PoolTone, Severity, Uplink } from "@/clusterMap/model";

/** VM 타일·요약 막대(§7.2). 옮기는 중·유령·이중화의 대기 VM은 테두리로 그린다(`TILE_STROKE`). */
export const TILE_COLOR: Record<TileTone | BarTone, string> = {
  running: "var(--success)",
  stopped: "var(--muted-foreground)",
  busy: "var(--info)",
  failed: "var(--danger)",
  migrating: "color-mix(in oklab, var(--info) 22%, var(--card))",
  more: "color-mix(in oklab, var(--muted-foreground) 75%, var(--card))",
  hidden: "color-mix(in oklab, var(--muted-foreground) 75%, var(--card))",
  copy: "color-mix(in oklab, var(--success) 18%, var(--card))",
  ghost: "none",
  // 꺼진 VM 덩어리(계획 77-8): 꺼짐 색을 옅게 — 글이 그 위에 올라간다
  fold: "color-mix(in oklab, var(--muted-foreground) 45%, var(--card))",
};

/** 테두리로 그리는 타일(옮기는 중의 원본 자리, 대상의 유령, 이중화의 대기 VM) */
export const TILE_STROKE: Partial<Record<TileTone, string>> = {
  migrating: "var(--info)",
  ghost: "var(--info)",
  copy: "var(--success)",
};

/** 블록 윗면의 부하 열 색(§7.1). `unknown`은 빗금 무늬(그리는 쪽의 `pattern`). */
export const HEAT_COLOR: Record<Exclude<Heat, "unknown">, string> = {
  cool: "color-mix(in oklab, var(--brand) 22%, var(--card))",
  warm: "var(--warning)",
  hot: "var(--danger)",
};

/** 부하 레이어를 끄거나 부하를 모를 때의 블록 색 */
export const NEUTRAL = "color-mix(in oklab, var(--muted-foreground) 30%, var(--card))";
/** 오프라인 블록(빛 바램) */
export const FADED = "color-mix(in oklab, var(--muted-foreground) 14%, var(--card))";
/** 채움 면(옆면)의 채운 부분: 같은 문턱의 색, 조용할 때는 브랜드 색 */
export const GAUGE_COLOR: Record<Exclude<Heat, "unknown">, string> = {
  cool: "var(--brand)",
  warm: "var(--warning)",
  hot: "var(--danger)",
};

/** 바닥 판 */
export const SLAB_COLOR = "color-mix(in oklab, var(--muted-foreground) 10%, var(--card))";
export const TRAY_COLOR = "color-mix(in oklab, var(--warning) 14%, var(--card))";

/** 스토리지 받침(§7.3). `bad`는 빨간 빗금. */
export const POOL_COLOR: Record<PoolTone, string> = {
  cool: "var(--chart-2)",
  warm: "var(--warning)",
  hot: "var(--danger)",
  bad: "var(--danger)",
};

/** 네트워크 띠 */
export const UPLINK_COLOR: Record<Uplink | "unknown", string> = {
  up: "var(--success)",
  degraded: "var(--warning)",
  down: "var(--danger)",
  /** 레일 선의 "모름"(계획 75 리뷰 1) */
  unknown: "var(--muted-foreground)",
};

/**
 * 꼬리표(알약) 뜻 → 토큰. 상태 꼬리표는 `--{tone}-soft` 바탕·`--{tone}-fg` 글(4.5:1), **리더는 꽉 찬 브랜드 색**(`brand` — 바탕
 * `--brand`·글 `--brand-foreground`)이다: 중립 회색 알약(`--muted`)은 밝은 테마에서 바닥 판(`SLAB_COLOR`)과 색이 같아 보이지
 * 않았다(대시보드 2차 — 사용자). 옅은 바탕의 알약은 모두 글 색의 테두리(`tagStroke`)를 둘러 어느 바닥(판·받침·카드·블록 면) 위에서도
 * 가장자리가 3:1 이상으로 보인다. 대비는 `colors.test.ts`가 두 테마에서 잰다.
 */
export type TagTone = "danger" | "warning" | "info" | "success" | "neutral" | "brand";

export const SEVERITY_TONE: Record<Severity, TagTone> = {
  info: "info",
  warning: "warning",
  critical: "danger",
};

export function tagFill(tone: TagTone): string {
  if (tone === "brand") return "var(--brand)";
  return tone === "neutral" ? "var(--muted)" : `var(--${tone}-soft)`;
}

export function tagText(tone: TagTone): string {
  if (tone === "brand") return "var(--brand-foreground)";
  return tone === "neutral" ? "var(--muted-foreground)" : `var(--${tone}-fg)`;
}

/** 알약의 테두리: 옅은 바탕의 알약은 글 색, 꽉 찬 브랜드 알약은 제 색(테두리가 따로 필요 없다) */
export function tagStroke(tone: TagTone): string {
  return tone === "brand" ? "var(--brand)" : tagText(tone);
}

/** 마이그레이션·추천 화살표 */
export const LINK_COLOR = {
  migration: "var(--info)",
  recommendation: "var(--muted-foreground)",
} as const;

/** 네트워크 층(계획 75): 포트·본딩 테두리·레일 선의 상태 색(업링크 띠와 같은 뜻). 저하는 빗금·점선, 끊김은 ×가 함께다. */
export const PORT_COLOR = UPLINK_COLOR;

/**
 * 레일 색(계획 134): 레일(브리지·physnet·underlay)마다 하나 — 레일 띠·선·포트 윗면 줄무늬가 같은 색. 모델의 레일 차례대로
 * 고정(돌려 쓰지 않음 — 판마다 레일은 많아야 8). 두 테마의 값은 `index.css`의 `--rail-1..8`(이웃끼리 색약 ΔE ≥ 8로 검증).
 */
export const RAIL_COLORS: readonly string[] = Array.from(
  { length: 8 },
  (_, i) => `var(--rail-${i + 1})`,
);
