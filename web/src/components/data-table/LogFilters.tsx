import { cn } from "cn";
import { Search } from "lucide-react";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { type ChipFilter, FilterChips } from "@/components/data-table/FilterChips";
import type { TableState } from "@/components/data-table/state";
import { Input } from "@/components/ui/input";

/** 상태 칩 하나(수와 함께). `value`가 ""이면 "모두"다. */
export interface LogStatus {
  value: string;
  label: string;
  /** 모르면(다 읽기 전) 수를 보이지 않는다 */
  count?: number;
  /** 수가 0보다 클 때의 강조(실패 = danger). `success`는 수와 상관없이 글을 초록으로("실패 없음") */
  tone?: "danger" | "warning" | "success";
}

const TONE = {
  danger: "text-danger-fg",
  warning: "text-warning-fg",
  success: "text-success-fg",
} as const;

/**
 * 거르기 줄(계획 85 — "한 줄·이름은 칸 안"): 기록 화면(틀 T5 — 작업·변경 기록·감사 로그·보낸 알림)과 표가 아닌 화면의 거르기
 * (네트워크 구성도)가 같은 부품: 위 줄은 상태 칩(수 포함,
 * 하나만 고름), 아래 줄은 찾기 + 거르기 칩(켠 조건은 칩으로 보이고 ×로 지운다) + 오른쪽 `children`(기간·묶기 스위치).
 * "적용" 단추는 없다 — 고르는 대로 `state`(주소 쿼리 또는 화면 안)가 바뀌고, 거르는 일(행 고르기·서버 질의 인자)은
 * 부르는 쪽이 `state.q`·`state.get(id)`로 한다.
 */
export function LogFilters({
  label,
  state,
  statuses,
  statusKey = "status",
  searchLabel,
  searchPlaceholder,
  filters = [],
  children,
}: {
  /** 막대의 읽어 주기 이름("작업 거르기") */
  label: string;
  state: TableState;
  statuses?: readonly LogStatus[];
  /** 상태 칩이 쓰는 쿼리 키 */
  statusKey?: string;
  /** 주면 찾기 칸이 있다(칸의 이름 — 읽어 주기에, 자리 글이 따로 없으면 자리 글로도) */
  searchLabel?: string;
  /** 찾기 칸의 자리 글(무엇으로 찾는지 — "VM·IP·네트워크") */
  searchPlaceholder?: string;
  filters?: ChipFilter[];
  /** 오른쪽 끝(기간 고르기·"같은 작업 묶기") */
  children?: ReactNode;
}) {
  const { t } = useTranslation();
  const current = state.get(statusKey);
  return (
    <div role="search" aria-label={label} data-slot="log-filters" className="flex flex-col gap-2">
      {statuses && statuses.length > 0 && (
        <ul aria-label={t("logFilters.status")} className="flex flex-wrap items-center gap-1.5">
          {statuses.map((s) => {
            const on = s.value === current;
            return (
              <li key={s.value}>
                <button
                  type="button"
                  aria-pressed={on}
                  onClick={() => state.set(statusKey, s.value)}
                  className={cn(
                    "inline-flex h-8 items-center gap-1.5 rounded-full border px-3 text-[13px] whitespace-nowrap outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
                    on
                      ? "border-brand/30 bg-brand-soft font-medium text-brand-fg hover:text-brand-fg"
                      : s.tone === "success"
                        ? TONE.success
                        : "text-muted-foreground",
                  )}
                >
                  {s.label}
                  {s.count !== undefined && (
                    <span
                      className={cn(
                        "tabular-nums",
                        s.tone && s.count > 0 && !on && `font-semibold ${TONE[s.tone]}`,
                      )}
                    >
                      {s.count}
                    </span>
                  )}
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {(searchLabel || filters.length > 0 || children) && (
        <div className="flex flex-wrap items-center gap-2">
          {searchLabel && (
            <div className="relative w-full sm:w-64">
              <Search
                aria-hidden
                className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
              />
              <Input
                type="search"
                data-list-search=""
                className="w-full pl-8"
                placeholder={searchPlaceholder ?? searchLabel}
                aria-label={searchLabel}
                value={state.q}
                onChange={(e) => state.set("q", e.target.value)}
              />
            </div>
          )}
          <FilterChips filters={filters} state={state} />
          {children && (
            <div className="ml-auto flex flex-wrap items-center gap-x-4 gap-y-2">{children}</div>
          )}
        </div>
      )}
    </div>
  );
}
