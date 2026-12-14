// 거르기 칩(계획 80-6, 설계 §4): 고르지 않은 거름은 점선 칩("노드"), 누르면 값 목록이 뜬다. 고른 거름은 브랜드 바탕 칩
// ("노드: svc01")과 지우기 ×. 값은 하나다(주소 쿼리 `node=…` 그대로 — 저장 보기·링크와 같다).
import { cn } from "cn";
import { Check, ListFilter, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { TableState } from "@/components/data-table/state";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";

export interface ChipFilter {
  id: string;
  label: string;
  options: { value: string; label: string }[];
  /**
   * 값이 없을 때 쓰는 값(기간의 기본 "지난 24시간"처럼 늘 켜진 거름). 칩은 그 값으로 보이고 지우기 ×가 없으며, 그 값을 고르면
   * 주소에서 지운다.
   */
  fallback?: string;
  /**
   * 주면 값 목록 위에 직접 쳐 넣는 칸이 있다(이 글이 칸의 이름·자리 글) — 목록이 읽은 줄에서 모은 값뿐이라 빠진 값(더 오래된
   * 줄의 사용자)도 고를 수 있게. Enter로 정한다.
   */
  custom?: string;
}

function Chip({ filter, state }: { filter: ChipFilter; state: TableState }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const value = state.get(filter.id) || (filter.fallback ?? "");
  const chosen = filter.options.find((o) => o.value === value);
  const on = value !== "";
  const choose = (next: string) => state.set(filter.id, next === filter.fallback ? "" : next);
  return (
    <span
      className={cn(
        "inline-flex h-8 items-center rounded-full border text-[13px]",
        on ? "border-brand/30 bg-brand-soft text-brand-fg" : "border-dashed text-muted-foreground",
      )}
    >
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <button
            type="button"
            aria-label={on ? undefined : t("table.filterBy", { name: filter.label })}
            className={cn(
              "inline-flex h-full items-center gap-1.5 rounded-full px-3 whitespace-nowrap outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
              on && "font-medium hover:text-brand-fg",
              // × 단추가 붙을 때만 오른쪽을 좁힌다(기본값 칩은 × 없이 가운데)
              on && value !== filter.fallback && "pr-1",
            )}
          >
            {!on && <ListFilter aria-hidden className="size-3.5" />}
            {on ? `${filter.label}: ${chosen?.label ?? value}` : filter.label}
          </button>
        </PopoverTrigger>
        <PopoverContent align="start" className="flex w-max max-w-72 min-w-44 flex-col gap-0.5 p-1">
          {filter.custom && (
            <form
              className="p-1"
              onSubmit={(e) => {
                e.preventDefault();
                const typed = new FormData(e.currentTarget).get("value");
                choose(typeof typed === "string" ? typed.trim() : "");
                setOpen(false);
              }}
            >
              <Input
                name="value"
                aria-label={filter.custom}
                placeholder={filter.custom}
                defaultValue={chosen ? "" : value}
                className="h-8"
              />
            </form>
          )}
          <ul aria-label={filter.label} className="flex max-h-72 flex-col overflow-y-auto">
            {filter.options.map((o) => (
              <li key={o.value}>
                <button
                  type="button"
                  aria-pressed={o.value === value}
                  onClick={() => {
                    choose(o.value === value ? "" : o.value);
                    setOpen(false);
                  }}
                  className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-sm outline-none hover:bg-muted focus-visible:bg-muted"
                >
                  <Check
                    aria-hidden
                    className={cn("size-3.5", o.value === value ? "opacity-100" : "opacity-0")}
                  />
                  <span className="min-w-0 truncate">{o.label}</span>
                </button>
              </li>
            ))}
          </ul>
        </PopoverContent>
      </Popover>
      {on && value !== filter.fallback && (
        <button
          type="button"
          aria-label={t("table.clearFilter", { name: filter.label })}
          onClick={() => state.set(filter.id, "")}
          className="mr-1 inline-flex size-6 items-center justify-center rounded-full outline-none hover:bg-brand/10 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <X aria-hidden className="size-3.5" />
        </button>
      )}
    </span>
  );
}

/** 고를 값이 없는 거름(고정·템플릿만)이 켜졌을 때의 칩: 이름과 지우기 ×만(보기 탭으로 켜도 표 위에 보이고 지울 수 있게) */
function OnlyChip({ filter, state }: { filter: ChipFilter; state: TableState }) {
  const { t } = useTranslation();
  return (
    <span className="inline-flex h-8 items-center gap-1 rounded-full border border-brand/30 bg-brand-soft pl-3 text-[13px] font-medium text-brand-fg">
      {filter.label}
      <button
        type="button"
        aria-label={t("table.clearFilter", { name: filter.label })}
        onClick={() => state.set(filter.id, "")}
        className="mr-1 inline-flex size-6 items-center justify-center rounded-full outline-none hover:bg-brand/10 focus-visible:ring-2 focus-visible:ring-ring"
      >
        <X aria-hidden className="size-3.5" />
      </button>
    </span>
  );
}

export function FilterChips({ filters, state }: { filters: ChipFilter[]; state: TableState }) {
  return (
    <>
      {filters.map((f) =>
        f.options.length > 0 || f.custom ? (
          <Chip key={f.id} filter={f} state={state} />
        ) : (
          state.get(f.id) !== "" && <OnlyChip key={f.id} filter={f} state={state} />
        ),
      )}
    </>
  );
}
