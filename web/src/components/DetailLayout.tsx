import { cn } from "cn";
import type { ReactNode } from "react";

import { useSideColumn } from "@/components/resize";

/**
 * 상세 화면 본문(계획 85 틀 T2): 주 칸 2/3 + 옆 칸 1/3, 본문 최대 1440px(1920에서 왼쪽 맞춤 — 값 사이가 벌어지지 않게),
 * 1280px 아래는 한 칸(옆 칸이 아래로). `aside`가 없으면 주 칸만 같은 최대 폭으로 둔다. 옆 칸에는 미리 보기·최근 작업·
 * 관계처럼 "지금 어떤가"의 곁 정보를 둔다(`asideLabel`은 그 칸의 읽어 주기 이름).
 *
 * 한 칸일 때의 차례: 기본은 주 칸 다음 옆 칸이다. `stack`이면 두 칸의 구획이 한 줄로 풀리고(`display: contents`)
 * `DetailSlot`의 `stack` 번호가 작은 것부터 온다 — "사용 타일 → 최근 작업 → 하드웨어 → 설정"처럼 옆 칸의 구획을 주 칸 구획
 * 사이에 끼울 때 쓴다(번호 없는 구획은 그 뒤, 쓴 차례대로). 두 칸일 때는 번호를 보지 않는다.
 */
export function DetailLayout({
  aside,
  asideLabel,
  stack = false,
  className,
  children,
}: {
  aside?: ReactNode;
  asideLabel?: string;
  /** 한 칸일 때 `DetailSlot`의 번호로 구획을 섞어 놓는다 */
  stack?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const side = useSideColumn("detail", { gap: 16, className: "hidden xl:flex" });
  return (
    <div
      data-slot="detail-layout"
      className={cn(
        "relative grid w-full max-w-[1440px] grid-cols-1 gap-(--gap)",
        // 옆 칸의 원래 폭은 셋 가운데 하나다
        aside &&
          "[--side:calc((100%-2*var(--gap))/3)] xl:grid-cols-[minmax(0,1fr)_var(--side-w,var(--side))]",
        className,
      )}
      style={side.style}
    >
      <div className={cn("flex min-w-0 flex-col gap-(--gap)", stack && "max-xl:contents")}>
        {children}
      </div>
      {aside && side.edge}
      {aside && (
        // `<aside>`는 `<main>` 안에서 랜드마크 규칙에 걸린다 — 이름 있는 묶음으로 둔다.
        <div
          role={asideLabel ? "group" : undefined}
          aria-label={asideLabel}
          data-slot="detail-aside"
          className={cn("flex min-w-0 flex-col gap-(--gap)", stack && "max-xl:contents")}
        >
          {aside}
        </div>
      )}
    </div>
  );
}

const STACK = { 1: "max-xl:order-1", 2: "max-xl:order-2", 3: "max-xl:order-3" } as const;

/**
 * `DetailLayout stack`의 구획 하나. `stack`(1~3)은 한 칸일 때의 자리 — 작은 번호가 먼저, 번호 없는 구획은 그 뒤다.
 */
export function DetailSlot({
  stack,
  className,
  children,
}: {
  stack?: keyof typeof STACK;
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      data-slot="detail-slot"
      className={cn("min-w-0", stack ? STACK[stack] : "max-xl:order-4", className)}
    >
      {children}
    </div>
  );
}
