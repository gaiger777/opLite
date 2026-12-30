import { cn } from "cn";
import type { LucideIcon } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";

import { Hint, HINT_TEXT } from "@/components/Hint";

/** 상태의 뜻. 색은 `index.css`의 상태 토큰(`--{tone}`·`-soft`·`-fg`)으로만 쓴다. */
export type StatusTone = "success" | "warning" | "danger" | "info" | "neutral";

const CHIP: Record<StatusTone, string> = {
  success: "bg-success-soft text-success-fg",
  warning: "bg-warning-soft text-warning-fg",
  danger: "bg-danger-soft text-danger-fg",
  info: "bg-info-soft text-info-fg",
  neutral: "bg-muted text-muted-foreground",
};

const DOT: Record<StatusTone, string> = {
  success: "bg-success",
  warning: "bg-warning",
  danger: "bg-danger",
  info: "bg-info",
  neutral: "bg-muted-foreground",
};

/** 바뀐 칩을 강조하는 시간(설계 §5.5) */
export const CHANGED_MS = 600;

/** 값이 바뀐 뒤(처음 그릴 때는 빼고) `CHANGED_MS` 동안 참이다. */
export function useChanged(value: string): boolean {
  const [last, setLast] = useState(value);
  const [changed, setChanged] = useState(false);
  if (last !== value) {
    setLast(value);
    setChanged(true);
  }
  useEffect(() => {
    if (!changed) {
      return;
    }
    const timer = setTimeout(() => setChanged(false), CHANGED_MS);
    return () => clearTimeout(timer);
  }, [changed, last]);
  return changed;
}

/**
 * 상태 칩: 색 + 점(또는 아이콘) + 글. 색만으로 뜻을 전하지 않도록 글은 늘 있다(설계 §5.3).
 * `busy`는 바뀌는 중(시작·옮기기 …)인 상태이고 점이 깜박인다(움직임 줄이기면 멈춤).
 * watch로 상태(색·글)가 바뀌면 잠깐 `data-changed`로 강조한다(움직임 줄이기면 꺼짐).
 * `hint`는 이 상태인 까닭과 할 일이다: 있으면 점선 밑줄을 긋고 올리거나 초점을 두면 보인다. 단추·링크 안의 칩에는 쓰지 않는다.
 */
export function StatusChip({
  tone,
  icon: Icon,
  busy = false,
  hint,
  className,
  children,
  ...props
}: React.ComponentProps<"span"> & {
  tone: StatusTone;
  hint?: ReactNode;
  /** 점 대신 보일 아이콘 */
  icon?: LucideIcon;
  busy?: boolean;
}) {
  const changed = useChanged(`${tone}|${typeof children === "string" ? children : ""}`);
  const chip = (about?: React.ComponentProps<"span">) => (
    <span
      data-slot="status-chip"
      data-tone={tone}
      data-changed={changed ? "" : undefined}
      className={cn(
        "inline-flex h-5 w-fit shrink-0 items-center gap-1.5 rounded-full px-2 text-xs font-medium whitespace-nowrap",
        CHIP[tone],
        about && "cursor-help outline-none focus-visible:ring-2 focus-visible:ring-ring",
        className,
      )}
      {...about}
      {...props}
    >
      {Icon ? (
        <Icon aria-hidden className="size-3" />
      ) : (
        <span
          aria-hidden
          className={cn("size-1.5 shrink-0 rounded-full", DOT[tone], busy && "animate-pulse")}
        />
      )}
      {about ? <span className={HINT_TEXT}>{children}</span> : children}
    </span>
  );
  return hint ? <Hint hint={hint}>{chip}</Hint> : chip();
}

/**
 * 상태 칩의 고정 자리(작업 목록의 `TaskStateSlot`과 같은 수): 자리의 폭은 `labels` 가운데 가장 긴 글의 칩 폭이다 — 글들을
 * 보이지 않게 겹쳐 두어 언어·글꼴과 상관없이 맞는다. 상태가 바뀌어도 열이 넓어지거나 옆 칸이 밀리지 않는다.
 */
export function ChipSlot({ labels, children }: { labels: readonly string[]; children: ReactNode }) {
  return (
    <span data-state-slot className="inline-grid shrink-0 justify-items-start">
      {/* 보이는 칩이 먼저 — 칸의 글 기준선이 칩의 것이 되게(보이지 않는 높이 0 자리가 먼저면 칩이 아래로 처진다) */}
      <span className="col-start-1 row-start-1">{children}</span>
      {labels.map((label) => (
        <span
          key={label}
          aria-hidden
          data-label={label}
          className="invisible col-start-1 row-start-1 inline-flex h-0 min-w-max gap-1.5 overflow-hidden px-2 text-xs font-medium whitespace-nowrap before:size-1.5 before:shrink-0 after:content-[attr(data-label)]"
        />
      ))}
    </span>
  );
}
