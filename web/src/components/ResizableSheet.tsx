// 폭을 끌어 바꾸는 오른쪽 서랍(AI 도우미, 작업·알림, 작업 상세). 폭은 사용자마다 서랍별로 기억한다. 휴대폰에서는 늘 화면 폭이다.
import { cn } from "cn";
import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { usePrincipal } from "@/auth/AuthProvider";
import { SheetContent } from "@/components/ui/sheet";
import { readPref, removePref, writePref } from "@/lib/prefs";

const MIN = 360;
/** 키 한 번에 바꾸는 폭 */
const STEP = 40;
/** 뒤 화면을 조금 남겨 눌러 닫을 수 있게 한다. */
const maxWidth = () => Math.max(MIN, Math.round(window.innerWidth * 0.96));
const clamp = (width: number) => Math.round(Math.min(maxWidth(), Math.max(MIN, width)));

/** 끌어 바꾼 폭. 저장한 뒤 창이 좁아졌어도 화면을 넘지 않는다. */
const WIDTH = "sm:max-w-[min(var(--sheet-w),96vw)]";

export function ResizableSheetContent({
  name,
  className,
  ...props
}: Omit<React.ComponentProps<typeof SheetContent>, "side" | "style" | "edge"> & {
  /** 폭을 기억할 이름 */
  name: "assistant" | "center" | "task";
}) {
  const key = `${usePrincipal().user}.sheet.${name}`;
  const [width, setWidth] = useState(() => Number(readPref(key)) || null);
  const save = (next: number | null) => {
    setWidth(next);
    if (next === null) {
      removePref(key);
    } else {
      writePref(key, String(next));
    }
  };
  return (
    <SheetContent
      {...props}
      className={cn(className, width !== null && WIDTH)}
      style={width === null ? undefined : ({ "--sheet-w": `${width}px` } as React.CSSProperties)}
      edge={<Edge width={width} onDrag={setWidth} onSave={save} />}
    />
  );
}

/** 서랍의 왼쪽 가장자리: 끌기, 화살표 키, 두 번 누르면 원래 폭 */
function Edge({
  width,
  onDrag,
  onSave,
}: {
  width: number | null;
  onDrag(width: number): void;
  onSave(width: number | null): void;
}) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  /** 끄는 동안: 잡은 곳과 가장자리의 차이, 마지막 폭(움직이지 않았으면 `null`) */
  const drag = useRef<{ grab: number; width: number | null } | null>(null);
  const panel = () => ref.current!.parentElement!.getBoundingClientRect();
  // 바꾸지 않은 폭은 화면이 정하므로(크기 단계) 그린 뒤에 잰다.
  useLayoutEffect(() => {
    ref.current!.setAttribute("aria-valuenow", String(clamp(panel().width)));
  }, [width]);
  const end = () => {
    if (drag.current?.width) {
      onSave(drag.current.width);
    }
    drag.current = null;
  };
  return (
    <div
      ref={ref}
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label={t("common.resize")}
      aria-valuemin={MIN}
      aria-valuemax={maxWidth()}
      title={t("common.resizeHint")}
      data-sheet-resize
      className="group absolute inset-y-0 -left-1.5 z-10 hidden w-3 cursor-ew-resize touch-none items-center justify-center outline-none select-none sm:flex"
      onPointerDown={(e) => {
        if (e.button !== 0) {
          return;
        }
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { grab: e.clientX - panel().left, width: null };
      }}
      onPointerMove={(e) => {
        if (drag.current) {
          drag.current.width = clamp(panel().right - e.clientX + drag.current.grab);
          onDrag(drag.current.width);
        }
      }}
      onPointerUp={end}
      onPointerCancel={end}
      onDoubleClick={() => onSave(null)}
      onKeyDown={(e) => {
        const step = { ArrowLeft: STEP, ArrowRight: -STEP }[e.key];
        if (step) {
          e.preventDefault();
          onSave(clamp(panel().width + step));
        }
      }}
    >
      <span
        aria-hidden
        className="h-14 w-1.5 rounded-full border border-background bg-muted-foreground/50 group-hover:bg-brand group-focus-visible:bg-brand group-focus-visible:ring-2 group-focus-visible:ring-ring group-active:bg-brand"
      />
    </div>
  );
}
