import { cn } from "cn";
import type { ReactNode } from "react";

/**
 * 상세 화면 본문(계획 85 틀 T2): 주 칸 2/3 + 옆 칸 1/3, 본문 최대 1440px(1920에서 왼쪽 맞춤 — 값 사이가 벌어지지 않게),
 * 1280px 아래는 한 칸(옆 칸이 아래로). `aside`가 없으면 주 칸만 같은 최대 폭으로 둔다. 옆 칸에는 미리 보기·최근 작업·
 * 관계처럼 "지금 어떤가"의 곁 정보를 둔다(`asideLabel`은 그 칸의 읽어 주기 이름).
 */
export function DetailLayout({
  aside,
  asideLabel,
  className,
  children,
}: {
  aside?: ReactNode;
  asideLabel?: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      data-slot="detail-layout"
      className={cn(
        "grid w-full max-w-[1440px] grid-cols-1 gap-(--gap)",
        aside && "xl:grid-cols-3",
        className,
      )}
    >
      <div className={cn("flex min-w-0 flex-col gap-(--gap)", aside && "xl:col-span-2")}>
        {children}
      </div>
      {aside && (
        // `<aside>`는 `<main>` 안에서 랜드마크 규칙에 걸린다 — 이름 있는 묶음으로 둔다.
        <div
          role={asideLabel ? "group" : undefined}
          aria-label={asideLabel}
          data-slot="detail-aside"
          className="flex min-w-0 flex-col gap-(--gap)"
        >
          {aside}
        </div>
      )}
    </div>
  );
}
