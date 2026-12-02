// 사용량·할당 막대(사용자 — 한 줄에 사용·할당·전체를 겹친 가는 막대는 읽기 힘들었다): 값마다 한 줄. 줄마다 이름("할당"·"사용")과
// 크게 쓴 백분율, 절대값 글, 그 값만의 막대(전체 = 막대 끝). 넘치면(할당 > 전체) 막대가 빗금으로 꽉 차고 "×1.5 오버커밋" 글이 붙는다.
// 색은 수준(정상·주의 80 %·위험 95 %)이고 늘 글("주의"·"위험")이 같이 있다. 크기: 카드용 `lg`, 표 칸용 `sm`, 계획 80
// 대시보드의 할당(고정) 막대 `inline`(이름·막대·절대값 한 줄)과 `stack`(막대 아래 이름·절대값) — 이 둘은 정상이면 중립 회색
// `--alloc`이고 넘침 글이 짧다("×1.5").
import { cn } from "cn";
import { TriangleAlert } from "lucide-react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

export interface MeterRow {
  /** 보이는 줄 이름(예: "할당", "사용") */
  name: string;
  value: number;
  /** 100 %가 되는 값. 0 이하면 백분율을 모른다("—"). */
  total: number;
  /** 절대값 글(예: "512 MiB / 7.4 GiB") */
  text?: string;
  /** 이 배수까지는 넘쳐도 정상(공유 vCPU ×4). 주의·위험 선도 이 배수에 맞춘다. 기본 1. */
  limit?: number;
  /** 넘침 글(기본 "×{{times}} 오버커밋", 빈 글이면 넘침 글 없이 수준 글만 — 사용률처럼 100 %를 넘을 수 있는 값) */
  overText?: string;
}

export type MeterLevel = "ok" | "warn" | "danger";

/** 주의·위험이 되는 비율(한도 대비) */
export const WARN_RATIO = 0.8;
export const DANGER_RATIO = 0.95;

/** 값 ÷ 전체(전체가 0 이하면 값이 있을 때 무한, 없으면 0) */
export function ratioOf(value: number, total: number): number {
  if (total > 0) return value / total;
  return value > 0 ? Number.POSITIVE_INFINITY : 0;
}

export function meterLevel(row: Pick<MeterRow, "value" | "total" | "limit">): MeterLevel {
  const r = ratioOf(row.value, row.total) / (row.limit ?? 1);
  return r >= DANGER_RATIO ? "danger" : r >= WARN_RATIO ? "warn" : "ok";
}

/** "25 %", 0보다 크고 1 %가 안 되면 "<1 %", 모르면 "—" */
export function percentText(value: number, total: number): string {
  if (total <= 0) return "—";
  const p = (value / total) * 100;
  return p > 0 && p < 1 ? "<1 %" : `${Math.round(p)} %`;
}

/** 채움 색(수준): 대비 시험(`physical/colors.test.ts`)이 두 테마의 `--card` 위에서 3:1 이상인지 잰다 */
export const METER_TOKEN: Record<MeterLevel, string> = {
  ok: "--brand",
  warn: "--warning",
  danger: "--danger",
};

const TAG: Record<MeterLevel, string> = {
  ok: "text-muted-foreground",
  warn: "text-warning-fg",
  danger: "text-danger-fg",
};

/** 막대 하나(`UsageBar`도 쓴다) */
export function Bar({
  row,
  level,
  size,
}: {
  row: MeterRow;
  level: MeterLevel;
  size: "lg" | "sm" | "inline" | "stack";
}) {
  const ratio = ratioOf(row.value, row.total);
  const over = ratio > 1;
  const alloc = (size === "inline" || size === "stack") && level === "ok";
  const fill = alloc ? "var(--alloc)" : `var(${METER_TOKEN[level]})`;
  return (
    // 바탕은 채움과 같은 색의 옅은 단계: 막대 전체가 같은 수준으로 읽힌다(dataviz Meter).
    <div
      aria-hidden
      className={cn("w-full overflow-hidden rounded-full", size === "lg" ? "h-2.5" : "h-1.5")}
      style={{
        background: alloc ? "var(--alloc-track)" : `color-mix(in oklab, ${fill} 16%, transparent)`,
      }}
    >
      <div
        data-part={over ? "over" : "fill"}
        className="h-full rounded-full"
        style={{
          width: `${Math.min(100, ratio * 100)}%`,
          background: over
            ? `repeating-linear-gradient(135deg, ${fill} 0 4px, color-mix(in oklab, ${fill} 55%, transparent) 4px 7px)`
            : fill,
        }}
      />
    </div>
  );
}

/** 넘침 글(넘지 않았거나 `overText`가 빈 글이면 없음) */
function overText(t: TFunction, row: MeterRow): string | undefined {
  const ratio = ratioOf(row.value, row.total);
  if (!(ratio > 1 && Number.isFinite(ratio))) return undefined;
  return (row.overText ?? t("meter.over", { times: ratio.toFixed(1) })) || undefined;
}

/** 넘침·주의·위험 글(정상이고 넘치지 않으면 없음) */
export function Tag({ row, level, short }: { row: MeterRow; level: MeterLevel; short?: boolean }) {
  const { t } = useTranslation();
  const ratio = ratioOf(row.value, row.total);
  // 짧은 넘침 글: "×1.5"(뜻은 화면 읽기 `aria-valuetext`의 긴 글)
  const over =
    short && ratio > 1 && Number.isFinite(ratio) && row.overText !== ""
      ? `×${ratio.toFixed(1)}`
      : overText(t, row);
  const text = over ?? (level === "ok" ? undefined : t(`meter.${level}`));
  if (!text) return null;
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-0.5 text-xs font-medium whitespace-nowrap",
        TAG[level],
      )}
    >
      {level !== "ok" && <TriangleAlert aria-hidden className="size-3" />}
      {text}
    </span>
  );
}

export function valueText(t: TFunction, row: MeterRow, level: MeterLevel): string {
  return [
    `${row.name} ${percentText(row.value, row.total)}`,
    row.text,
    overText(t, row),
    level === "ok" ? undefined : t(`meter.${level}`),
  ]
    .filter(Boolean)
    .join(", ");
}

/**
 * 한 자원의 막대 묶음. `label`은 자원 이름(화면 읽기에는 늘, 눈에는 `hideLabel`이 아니면). `note`는 줄이지 않는 덧붙임
 * (예: "전용 2 / 4").
 */
export function UsageMeter({
  label,
  rows,
  note,
  size = "lg",
  hideLabel = false,
  hideName = false,
}: {
  label: string;
  rows: readonly MeterRow[];
  note?: string;
  size?: "lg" | "sm" | "inline" | "stack";
  hideLabel?: boolean;
  /** `stack`: 줄 이름("할당")을 눈에서 감춘다 — 열 머리가 이미 말하는 표 칸(읽어 주기는 그대로) */
  hideName?: boolean;
}) {
  const { t } = useTranslation();
  const meter = (
    row: MeterRow,
    level: MeterLevel,
    children: React.ReactNode,
    className: string,
  ) => (
    <div
      key={row.name}
      role="meter"
      aria-label={`${label} ${row.name}`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={row.total > 0 ? Math.min(100, Math.round((row.value / row.total) * 100)) : 0}
      aria-valuetext={valueText(t, row, level)}
      data-level={level}
      className={className}
    >
      {children}
    </div>
  );
  if (size === "inline" || size === "stack") {
    const stack = size === "stack";
    return (
      <div className="flex min-w-0 flex-col gap-0.5">
        {rows.map((row) => {
          const level = meterLevel(row);
          const text = (
            <span className="flex min-w-0 items-center justify-end gap-1.5 text-xs text-muted-foreground tabular-nums">
              <span className="truncate" title={row.text}>
                {row.text ?? percentText(row.value, row.total)}
              </span>
              <Tag row={row} level={level} short />
            </span>
          );
          return meter(
            row,
            level,
            stack ? (
              // 이름·값 줄이 먼저, 막대는 그 아래(요약 카드에서 큰 "사용 %" 바로 밑 막대가 사용으로 읽히지 않게 — 리뷰 1 중요 7)
              <>
                <span className="flex min-w-0 flex-wrap items-center gap-x-1.5">
                  <span
                    className={cn(
                      "text-xs whitespace-nowrap text-muted-foreground",
                      hideName && "sr-only",
                    )}
                  >
                    {row.name}
                  </span>
                  {text}
                </span>
                <Bar row={row} level={level} size={size} />
              </>
            ) : (
              <>
                <span className="text-xs text-muted-foreground">{row.name}</span>
                <Bar row={row} level={level} size={size} />
                {text}
              </>
            ),
            stack
              ? "flex flex-col gap-1.5"
              : "grid grid-cols-[minmax(2rem,auto)_minmax(2.5rem,1fr)_auto] items-center gap-x-2",
          );
        })}
        {note && <span className="text-xs text-muted-foreground tabular-nums">{note}</span>}
      </div>
    );
  }
  if (size === "sm") {
    const texts = rows.map((r) => (r.text ? `${r.name} ${r.text}` : undefined)).filter(Boolean);
    const line = [...texts, note].filter(Boolean).join(" · ");
    return (
      <div className="flex min-w-0 flex-col gap-1">
        {!hideLabel && <span className="text-sm font-medium">{label}</span>}
        {rows.map((row) => {
          const level = meterLevel(row);
          return meter(
            row,
            level,
            <>
              <span className="text-xs text-muted-foreground">{row.name}</span>
              <Bar row={row} level={level} size="sm" />
              <span className="text-right text-xs font-semibold tabular-nums">
                {percentText(row.value, row.total)}
              </span>
              <span className="col-span-3 empty:hidden">
                <Tag row={row} level={level} />
              </span>
            </>,
            "grid grid-cols-[minmax(2.5rem,auto)_1fr_3rem] items-center gap-x-2",
          );
        })}
        {line && (
          <span className="truncate text-xs text-muted-foreground tabular-nums" title={line}>
            {line}
          </span>
        )}
      </div>
    );
  }
  return (
    <div className="flex min-w-0 flex-col gap-2">
      {!hideLabel && <span className="text-sm font-medium">{label}</span>}
      {rows.map((row) => {
        const level = meterLevel(row);
        return meter(
          row,
          level,
          <>
            <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
              <span className="text-xs text-muted-foreground">{row.name}</span>
              <span className="text-xl leading-none font-semibold">
                {percentText(row.value, row.total)}
              </span>
              <Tag row={row} level={level} />
              {row.text && (
                <span className="ml-auto text-xs text-muted-foreground tabular-nums">
                  {row.text}
                </span>
              )}
            </div>
            <Bar row={row} level={level} size="lg" />
          </>,
          "flex flex-col gap-1",
        );
      })}
      {note && <span className="text-xs text-muted-foreground tabular-nums">{note}</span>}
    </div>
  );
}
