import { cn } from "cn";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";

/**
 * `items`를 `pageSize`개씩 나눈다. `page`는 0부터 센다. 항목이 줄어 지금 페이지가 없어지면 마지막
 * 페이지로 옮긴다. `view`(검색·거름·정렬)가 바뀌면 첫 페이지로 돌아간다 — 3쪽에서 검색해 맞는 행이 1~2쪽에
 * 숨지 않게. `pageSize`가 바뀌면 보던 첫 항목이 든 페이지로 옮긴다.
 */
export function usePage<T>(items: readonly T[], pageSize: number, view: string = "") {
  const [page, setPage] = useState(0);
  const [seenView, setSeenView] = useState(view);
  const [seenSize, setSeenSize] = useState(pageSize);
  const pageCount = Math.ceil(items.length / pageSize);
  const last = Math.max(pageCount - 1, 0);
  if (seenView !== view) {
    // 렌더 중에 상태를 맞춘다(React가 바로 다시 그린다).
    setSeenView(view);
    setSeenSize(pageSize);
    setPage(0);
  } else if (seenSize !== pageSize) {
    // 쪽 크기가 바뀌면(창 높이에 맞춘 표) 보던 첫 줄이 든 쪽으로 간다 — 창을 키웠다고 다른 줄로 튀지 않게
    setSeenSize(pageSize);
    setPage(Math.floor((page * seenSize) / pageSize));
  } else if (page > last) {
    setPage(last);
  }
  const current = Math.min(page, last);
  return {
    page: current,
    pageItems: items.slice(current * pageSize, (current + 1) * pageSize),
    pageCount,
    setPage,
  };
}

/**
 * "이전/다음" 버튼과 지금 보이는 범위. 항목이 없으면 그리지 않는다. 끝에 닿은 버튼은 `disabled` 대신
 * `aria-disabled`로 막아 누른 버튼이 포커스를 잃지 않게 한다. `compact`는 표 위 도구 줄의 작은 것(범위 + ‹ › — 계획 85:
 * 긴 목록에서 아래까지 내려가지 않고 넘긴다)이고 이름이 다르다("위쪽 페이지", "이전 쪽").
 */
export function Pager({
  page,
  pageCount,
  setPage,
  pageSize,
  total,
  compact = false,
}: {
  page: number;
  pageCount: number;
  setPage(page: number): void;
  pageSize: number;
  total: number;
  compact?: boolean;
}) {
  const { t } = useTranslation();
  if (total === 0) {
    return null;
  }
  const from = page * pageSize + 1;
  const to = Math.min((page + 1) * pageSize, total);
  const first = page === 0;
  const last = page >= pageCount - 1;
  if (compact) {
    return (
      <nav aria-label={t("pager.labelTop")} className="flex items-center gap-1">
        <span className="mr-1 text-xs whitespace-nowrap text-muted-foreground tabular-nums">
          {t("pager.range", { from, to, total })}
        </span>
        <Button
          variant="outline"
          size="icon-sm"
          aria-label={t("pager.previousPage")}
          aria-disabled={first || undefined}
          className={cn(first && "opacity-50")}
          onClick={() => !first && setPage(page - 1)}
        >
          <ChevronLeft />
        </Button>
        <Button
          variant="outline"
          size="icon-sm"
          aria-label={t("pager.nextPage")}
          aria-disabled={last || undefined}
          className={cn(last && "opacity-50")}
          onClick={() => !last && setPage(page + 1)}
        >
          <ChevronRight />
        </Button>
      </nav>
    );
  }
  return (
    <nav aria-label={t("pager.label")} className="flex items-center justify-end gap-2">
      <span className="text-sm text-muted-foreground">{t("pager.range", { from, to, total })}</span>
      <Button
        variant="outline"
        size="sm"
        aria-disabled={first || undefined}
        className={cn(first && "opacity-50")}
        onClick={() => !first && setPage(page - 1)}
      >
        {t("pager.previous")}
      </Button>
      <Button
        variant="outline"
        size="sm"
        aria-disabled={last || undefined}
        className={cn(last && "opacity-50")}
        onClick={() => !last && setPage(page + 1)}
      >
        {t("pager.next")}
      </Button>
    </nav>
  );
}
