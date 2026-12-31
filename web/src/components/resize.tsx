// 끌어서 폭을 바꾸는 오른쪽 칸: 서랍(`ui/sheet` — 오른쪽 서랍 전부)과 화면에 붙은 오른쪽 열(만들기 요약, 대시보드, 공간, 표 옆 상세,
// 설정 도움말 …). 폭은 사용자마다 이름별로 기억한다. 한 칸으로 접히는 좁은 화면에서는 손잡이가 없다.
import { cn } from "cn";
import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { readPref, removePref, writePref } from "@/lib/prefs";

/** 키 한 번에 바꾸는 폭 */
const STEP = 40;

/** 끌어 바꾼 폭(바꾸지 않았으면 `null`)과 끄는 동안·놓을 때 부를 것 */
function useWidth(name: string) {
  const user = useOptionalPrincipal()?.user;
  const key = user ? `${user}.${name}` : name;
  const [width, onDrag] = useState(() => Number(readPref(key)) || null);
  const onSave = (next: number | null) => {
    onDrag(next);
    if (next === null) {
      removePref(key);
    } else {
      writePref(key, String(next));
    }
  };
  return { width, onDrag, onSave };
}

/** 폭을 바꿀 칸과, 그 폭의 한계 */
interface Panel {
  element: Element;
  min: number;
  max: number;
}

/** 칸의 왼쪽 가장자리: 끌기, 화살표 키, 두 번 누르면 원래 폭 */
function Edge({
  width,
  onDrag,
  onSave,
  panel,
  className,
  style,
}: ReturnType<typeof useWidth> & {
  panel(edge: HTMLElement): Panel;
  className: string;
  style?: React.CSSProperties;
}) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  /** 끄는 동안: 잡은 곳, 그때의 폭, 마지막 폭(움직이지 않았으면 `null`) */
  const drag = useRef<{ x: number; from: number; to: number | null } | null>(null);
  const measure = () => {
    const { element, min, max } = panel(ref.current!);
    const top = Math.max(min, Math.round(max));
    const clamp = (value: number) => Math.round(Math.min(top, Math.max(min, value)));
    return { now: element.getBoundingClientRect().width, min, max: top, clamp };
  };
  // 바꾸지 않은 폭은 화면이 정하므로 그린 뒤에 잰다.
  useLayoutEffect(() => {
    const { now, min, max, clamp } = measure();
    ref.current!.setAttribute("aria-valuemin", String(min));
    ref.current!.setAttribute("aria-valuemax", String(max));
    ref.current!.setAttribute("aria-valuenow", String(clamp(now)));
  });
  const end = () => {
    if (drag.current?.to) {
      onSave(drag.current.to);
    }
    drag.current = null;
  };
  return (
    <div
      ref={ref}
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-valuenow={width ?? 0}
      aria-label={t("common.resize")}
      title={t("common.resizeHint")}
      data-resize
      className={cn(
        "group inset-y-0 z-10 w-3 cursor-ew-resize touch-none justify-center outline-none select-none",
        className,
      )}
      style={style}
      onPointerDown={(e) => {
        if (e.button !== 0) {
          return;
        }
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { x: e.clientX, from: measure().now, to: null };
      }}
      onPointerMove={(e) => {
        const held = drag.current;
        if (held) {
          held.to = measure().clamp(held.from + held.x - e.clientX);
          onDrag(held.to);
        }
      }}
      onPointerUp={end}
      onPointerCancel={end}
      onDoubleClick={() => onSave(null)}
      onKeyDown={(e) => {
        const step = { ArrowLeft: STEP, ArrowRight: -STEP }[e.key];
        if (step) {
          e.preventDefault();
          const { now, clamp } = measure();
          onSave(clamp(now + step));
        }
      }}
    >
      {/* 화면보다 긴 칸에서도 손잡이는 보이는 높이의 가운데에 있다 */}
      <span
        aria-hidden
        className="sticky top-[45svh] bottom-[45svh] h-14 w-1.5 self-center rounded-full border border-background bg-muted-foreground/50 group-hover:bg-brand group-focus-visible:bg-brand group-focus-visible:ring-2 group-focus-visible:ring-ring group-active:bg-brand"
      />
    </div>
  );
}

const SHEET_MIN = 360;

/**
 * 오른쪽 서랍의 폭: `--sheet-w`에 줄 값과 손잡이. 뒤 화면을 조금 남겨 눌러 닫을 수 있게 한다. 손잡이는 서랍이 스크롤해도 제자리에
 * 있게 화면에 고정한다. 휴대폰에서는 늘 화면 폭이다.
 */
export function useSheetWidth(name: string) {
  const state = useWidth(`sheet.${name}`);
  return {
    width: state.width === null ? undefined : `${state.width}px`,
    edge: (
      <Edge
        {...state}
        panel={(edge) => ({
          element: edge.parentElement!,
          min: SHEET_MIN,
          max: window.innerWidth * 0.96,
        })}
        className="fixed right-[calc(min(var(--sheet-w),96vw)-6px)] hidden sm:flex"
      />
    ),
  };
}

const COLUMN_MIN = 240;

/**
 * 화면에 붙은 오른쪽 열의 폭. 두 열 그리드에 `style`을 주고 열 폭을 `var(--side-w,var(--side))`로, 원래 폭을 `--side`로 적은 뒤
 * `edge`를 오른쪽 열 **바로 앞**에 둔다(그리드는 `relative`). 왼쪽이 못 쓰게 좁아지지 않게 그리드의 60%까지만 넓어진다.
 */
export function useSideColumn(
  name: "create" | "dashboard" | "detail" | "diagnose" | "haCheck" | "help" | "inventory" | "peek",
  {
    gap,
    className,
  }: {
    /** 두 열 사이(px) — 손잡이를 그 가운데에 둔다 */
    gap: number;
    /** 두 열이 되는 폭에서만 보이게: `hidden xl:flex` */
    className: string;
  },
) {
  const state = useWidth(`side.${name}`);
  return {
    style:
      state.width === null
        ? undefined
        : ({ "--side-w": `min(${state.width}px,60%)` } as React.CSSProperties),
    edge: (
      <Edge
        {...state}
        panel={(edge) => ({
          element: edge.nextElementSibling!,
          min: COLUMN_MIN,
          max: edge.parentElement!.getBoundingClientRect().width * 0.6,
        })}
        className={cn("absolute", className)}
        style={{ right: `calc(var(--side-w,var(--side)) + ${gap / 2 - 6}px)` }}
      />
    ),
  };
}
