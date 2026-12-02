// 저장한 보기 탭(계획 80-6, 설계 §4): 표 위에 "모두 N · 실행 N · … · 저장한 보기 · + 보기 저장". 0개인 기본 보기는 숨긴다. 탭은 거름만 바꾸고 지금
// 정렬은 둔다(보기에 정렬이 없으면). 수는 그 보기의 거름·검색에 맞는 행 수다. 저장·지우기는 "+ 보기 저장" 안에서.
import { cn } from "cn";
import { Plus, X } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { usePrincipal } from "@/auth/AuthProvider";
import { readViews, type TableState, type View, writeViews } from "@/components/data-table/state";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { undoToast } from "@/lib/undo";

/** 정렬을 뺀 쿼리(보기가 지금 보기인지 견줄 때 — 정렬은 보기와 따로 둔다) */
export function withoutSort(query: string): string {
  const params = new URLSearchParams(query);
  params.delete("sort");
  params.sort();
  return params.toString();
}

/** 보기를 고를 때 보낼 쿼리: 보기에 정렬이 없으면 지금 정렬을 이어 간다. */
export function viewQuery(view: string, current: string): string {
  const params = new URLSearchParams(view);
  const sort = new URLSearchParams(current).get("sort");
  if (!params.has("sort") && sort) {
    params.set("sort", sort);
  }
  return params.toString();
}

export function ViewTabs({
  table,
  state,
  defaults,
  count,
}: {
  table: string;
  state: TableState;
  defaults: View[];
  /** 그 보기 쿼리에 맞는 행 수 */
  count(query: string): number;
}) {
  const { t } = useTranslation();
  const { user } = usePrincipal();
  const [saved, setSaved] = useState(() => readViews(user, table));
  const [name, setName] = useState("");
  const inputId = useId();
  const store = (next: View[]) => {
    setSaved(next);
    writeViews(user, table, next);
  };
  const now = withoutSort(state.query);
  const views = [{ name: t("table.allRows"), query: "" }, ...defaults, ...saved];
  // 같은 쿼리의 보기가 여럿이면 앞의 것만 지금 보기로 칠한다.
  const current = views.findIndex((v) => withoutSort(v.query) === now);
  return (
    <div className="flex min-w-0 items-end gap-1 overflow-x-auto border-b [scrollbar-width:none]">
      <ul aria-label={t("table.views")} className="flex items-end gap-1">
        {views.map((view, i) => {
          const n = count(view.query);
          // 기본 보기 가운데 0개인 것은 숨긴다(지금 보기면 둔다 — 리뷰 1 작음 6). "모두"와 저장한 보기는 늘 보인다.
          if (i > 0 && i <= defaults.length && n === 0 && i !== current) return null;
          return (
            <li key={`${i < defaults.length + 1 ? "d" : "s"}-${view.name}`}>
              <button
                type="button"
                aria-pressed={i === current}
                onClick={() => state.apply(viewQuery(view.query, state.query))}
                className={cn(
                  "-mb-px flex h-9 items-center gap-1.5 border-b-2 border-transparent px-2 text-sm whitespace-nowrap text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
                  i === current && "border-brand font-medium text-foreground",
                )}
              >
                {view.name}{" "}
                <span className="min-w-[2ch] text-xs text-muted-foreground tabular-nums">{n}</span>
              </button>
            </li>
          );
        })}
      </ul>
      <Popover>
        <PopoverTrigger asChild>
          <Button variant="ghost" size="sm" className="mb-1 shrink-0 text-muted-foreground">
            <Plus />
            {t("table.saveView")}
          </Button>
        </PopoverTrigger>
        <PopoverContent align="start" className="flex w-64 flex-col gap-2">
          {saved.length > 0 && (
            <ul aria-label={t("table.savedViews")} className="flex flex-col gap-1">
              {saved.map((view) => (
                <li key={view.name} className="flex items-center gap-1 text-sm">
                  <span className="min-w-0 flex-1 truncate">{view.name}</span>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t("table.deleteView", { name: view.name })}
                    onClick={() => {
                      store(saved.filter((v) => v.name !== view.name));
                      // 10초 동안 되돌린다(그 사이 같은 이름으로 저장했으면 그것을 둔다).
                      undoToast(t, t("table.viewDeleted", { name: view.name }), () => {
                        const latest = readViews(user, table);
                        if (!latest.some((v) => v.name === view.name)) {
                          store([...latest, view]);
                        }
                      });
                    }}
                  >
                    <X />
                  </Button>
                </li>
              ))}
            </ul>
          )}
          <form
            className={cn("flex items-end gap-2", saved.length > 0 && "border-t pt-2")}
            onSubmit={(e) => {
              e.preventDefault();
              const trimmed = name.trim();
              if (trimmed) {
                store([
                  ...saved.filter((v) => v.name !== trimmed),
                  { name: trimmed, query: state.query },
                ]);
                setName("");
              }
            }}
          >
            <div className="flex min-w-0 flex-1 flex-col gap-1">
              <Label htmlFor={inputId}>{t("table.viewName")}</Label>
              <Input id={inputId} value={name} onChange={(e) => setName(e.target.value)} />
            </div>
            <Button type="submit" size="sm" disabled={!name.trim()}>
              {t("common.save")}
            </Button>
          </form>
        </PopoverContent>
      </Popover>
    </div>
  );
}
