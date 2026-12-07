// 만들기 판(만들기 개편 설계 §8): 머리줄 "+"와 `c`가 여는 늦게 받는 팝오버(좁은 화면은 아래 전체 시트). 맨 위 검색 칸에 바로
// 치고, 묶음별 전체 종류(권한 있는 것만)·최근에 만든 것의 "비슷하게"·도우미 "말로 만들기"를 ↑↓·Enter로 고른다. 고르면 그 목록 화면
// `?create=1`이나 만들기 화면으로 간다.
import { cn } from "cn";
import { type RefObject, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ACTION_ICONS } from "@/components/icons";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import {
  allowedEntries,
  CATALOG,
  CREATE_GROUPS,
  type CatalogEntry,
  similarHref,
} from "@/composer/catalog";
import { readCreated } from "@/composer/recent";
import { useClusterFeature } from "@/flows/feature";
import { openAssistant, useAssistantAllowed } from "@/layout/assistantEntry";

/** 도우미가 만들기 초안을 낼 수 있는지(서버 기능 — CX-12). 없으면 "말로 만들기"가 없다. */
export const AI_CREATE_DRAFT = "ai-create-draft";

const NARROW = "(max-width: 639px)";

type Section = "recent" | (typeof CREATE_GROUPS)[number] | "assistant" | "results";

interface Item {
  id: string;
  section: Section;
  label: string;
  detail?: string;
  run(): void;
}

/**
 * 찾는 글이 얼마나 맞는지(0은 안 맞음): 같음 > 앞부분 > 낱말 앞부분 > 어디든. 팔레트(`palette/rank.ts`)와 같은 차례지만 그 모듈을
 * 부르면 첫 화면 조각이 쪼개져 첫 화면 바이트가 늘어 따로 둔다.
 */
export function matchScore(query: string, text: string): number {
  const q = query.trim().toLowerCase();
  const s = text.toLowerCase();
  if (!q) {
    return 0;
  }
  if (s === q) {
    return 4;
  }
  if (s.startsWith(q)) {
    return 3;
  }
  if (s.split(/[\s\-_./:]+/).some((word) => word.startsWith(q))) {
    return 2;
  }
  return s.includes(q) ? 1 : 0;
}

function useNarrow() {
  const [narrow, setNarrow] = useState(() => window.matchMedia(NARROW).matches);
  useEffect(() => {
    const media = window.matchMedia(NARROW);
    const change = () => setNarrow(media.matches);
    media.addEventListener?.("change", change);
    return () => media.removeEventListener?.("change", change);
  }, []);
  return narrow;
}

function useItems(query: string, close: (moved: boolean) => void): Item[] {
  const { t } = useTranslation();
  const perms = usePermissions();
  const me = usePrincipal();
  const navigate = useNavigate();
  const assistant = useAssistantAllowed();
  const drafts = useClusterFeature(AI_CREATE_DRAFT) === "yes";
  // 판을 연 때의 최근 목록(열린 동안은 바뀌지 않는다)
  const [created] = useState(() => readCreated(me.user));
  return useMemo(() => {
    const go = (to: string) => () => {
      close(true);
      void navigate(to);
    };
    const entries = allowedEntries(perms);
    const kindLabel = (e: CatalogEntry) => t(`composer.kind.${e.id}`);
    const recent: Item[] = created.flatMap((ref) => {
      const entry = entries.find((e) => e.id === ref.kind);
      const to = entry && similarHref(entry, ref.key);
      return to
        ? [
            {
              id: `recent:${ref.kind}:${ref.key}`,
              section: "recent" as const,
              label: t("composer.launcher.similar", { name: ref.name }),
              detail: kindLabel(entry),
              run: go(to),
            },
          ]
        : [];
    });
    const kinds: Item[] = entries.map((e) => ({
      id: e.id,
      section: e.group,
      label: kindLabel(e),
      run: go(e.to),
    }));
    const q = query.trim();
    const describe: Item[] =
      assistant && drafts
        ? [
            {
              id: "describe",
              section: "assistant",
              label: t("composer.launcher.describe"),
              run: () => {
                close(true);
                openAssistant(q ? { question: q } : undefined);
              },
            },
          ]
        : [];
    if (!q) {
      return [
        ...recent,
        ...CREATE_GROUPS.flatMap((g) => kinds.filter((k) => k.section === g)),
        ...describe,
      ];
    }
    const terms = (item: Item) => CATALOG.find((e) => e.id === item.id)?.terms ?? "";
    const scored = [...recent, ...kinds]
      .map((item, order) => ({
        item,
        order,
        score: Math.max(
          matchScore(q, item.label),
          matchScore(q, item.id),
          matchScore(q, terms(item)),
          item.detail ? matchScore(q, item.detail) : 0,
        ),
      }))
      .filter((s) => s.score > 0)
      .sort((a, b) => b.score - a.score || a.order - b.order)
      .map(({ item }) => ({ ...item, section: "results" as const }));
    return [...scored, ...describe];
  }, [query, created, perms, t, navigate, close, assistant, drafts]);
}

function LauncherBody({ close }: { close(moved: boolean): void }) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const items = useItems(query, close);
  const listId = useId();
  const optionId = (i: number) => `${listId}-o${i}`;
  const current = items.length > 0 ? Math.min(active, items.length - 1) : -1;
  const move = (to: number) => {
    const next = (to + items.length) % items.length;
    setActive(next);
    document.getElementById(optionId(next))?.scrollIntoView?.({ block: "nearest" });
  };
  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    // 한글 입력의 마지막 글자를 끝내는 Enter는 고르지 않는다(팔레트와 같다)
    if (items.length === 0 || e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) {
      return;
    }
    switch (e.key) {
      case "ArrowDown":
        e.preventDefault();
        move(current + 1);
        break;
      case "ArrowUp":
        e.preventDefault();
        move(current - 1);
        break;
      case "Home":
      case "End":
        if (e.ctrlKey || !query) {
          e.preventDefault();
          move(e.key === "Home" ? 0 : items.length - 1);
        }
        break;
      case "Enter":
        e.preventDefault();
        items[current]?.run();
        break;
    }
  };
  const sections = [...new Set(items.map((i) => i.section))];
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 border-b px-3">
        <ACTION_ICONS.search className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <Input
          role="combobox"
          aria-expanded={items.length > 0}
          aria-controls={listId}
          aria-autocomplete="list"
          aria-activedescendant={current >= 0 ? optionId(current) : undefined}
          aria-label={t("composer.launcher.search")}
          placeholder={t("composer.launcher.placeholder")}
          autoComplete="off"
          spellCheck={false}
          autoFocus
          className="h-11 flex-1 rounded-none border-0 px-0 focus-visible:ring-0 dark:bg-transparent"
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setActive(0);
          }}
          onKeyDown={onKeyDown}
        />
      </div>
      {items.length === 0 && (
        <p role="status" className="px-3 py-6 text-center text-sm text-muted-foreground">
          {t("composer.launcher.empty", { query: query.trim() })}
        </p>
      )}
      <div
        id={listId}
        role="listbox"
        hidden={items.length === 0}
        aria-label={t("composer.launcher.results")}
        className="min-h-0 flex-1 overflow-y-auto p-1 sm:max-h-[min(60vh,28rem)]"
      >
        {sections.map((section) => {
          const headId = `${listId}-${section}`;
          const members = items.flatMap((item, i) =>
            item.section === section ? [{ item, i }] : [],
          );
          const heading =
            section === "results"
              ? null
              : section === "recent" || section === "assistant"
                ? t(`composer.launcher.${section}`)
                : t(`composer.group.${section}`);
          return (
            <div
              key={section}
              role="group"
              aria-labelledby={heading ? headId : undefined}
              aria-label={heading ? undefined : t("composer.launcher.results")}
              className="py-1"
            >
              {heading && (
                <div
                  id={headId}
                  role="presentation"
                  className="px-2 py-1 text-xs font-medium text-muted-foreground"
                >
                  {heading}
                </div>
              )}
              {members.map(({ item, i }) => (
                <div
                  key={item.id}
                  id={optionId(i)}
                  role="option"
                  aria-selected={i === current}
                  className={cn(
                    "flex min-h-9 cursor-default items-center gap-2 rounded-md px-2 py-1.5 text-sm",
                    i === current && "bg-accent text-accent-foreground",
                  )}
                  onMouseMove={() => i !== current && setActive(i)}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => item.run()}
                >
                  <span className="truncate">{item.label}</span>
                  {item.detail && (
                    <span className="truncate text-xs text-muted-foreground">{item.detail}</span>
                  )}
                </div>
              ))}
            </div>
          );
        })}
      </div>
      <div
        aria-hidden
        className="hidden flex-wrap gap-x-3 gap-y-1 border-t px-3 py-2 text-xs text-muted-foreground sm:flex"
      >
        {(
          [
            ["↑↓", "select"],
            ["↵", "open"],
            ["esc", "close"],
          ] as const
        ).map(([key, hint]) => (
          <span key={hint}>
            {/* `ui/kbd`를 부르면 첫 화면 조각이 쪼개진다 — 같은 모양의 글자 상자 */}
            <kbd className="rounded-sm bg-muted px-1 font-sans font-medium">{key}</kbd>{" "}
            {t(`composer.launcher.hint.${hint}`)}
          </span>
        ))}
      </div>
    </div>
  );
}

/**
 * 만들기 판. `anchor`는 머리줄 "+" 단추다 — 판은 그 아래에 붙고, 닫으면(다른 화면으로 가지 않았으면) 포커스가 그리로 돌아간다.
 */
export function Launcher({
  open,
  onOpenChange,
  anchor,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  anchor: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const narrow = useNarrow();
  // 골라서 다른 곳으로 가면 포커스를 "+"로 돌리지 않는다(새 화면·열린 만들기 창이 가져간다)
  const moved = useRef(false);
  const close = useCallback(
    (went: boolean) => {
      moved.current = went;
      onOpenChange(false);
    },
    [onOpenChange],
  );
  const returnFocus = (e: Event) => {
    e.preventDefault();
    if (!moved.current) {
      anchor.current?.focus();
    }
    moved.current = false;
  };
  const title = t("composer.launcher.title");
  if (narrow) {
    return (
      <Sheet open={open} onOpenChange={onOpenChange}>
        <SheetContent
          side="bottom"
          aria-describedby={undefined}
          className="gap-0 pt-10 data-[side=bottom]:h-[100svh]"
          onCloseAutoFocus={returnFocus}
        >
          <SheetTitle className="sr-only">{title}</SheetTitle>
          <LauncherBody close={close} />
        </SheetContent>
      </Sheet>
    );
  }
  // 넓은 화면: "+" 바로 아래 오른쪽 끝에 붙은 판(모양은 팝오버, 포커스는 대화상자처럼 가둔다)
  const rect = anchor.current?.getBoundingClientRect();
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        size="sm"
        showCloseButton={false}
        aria-describedby={undefined}
        data-launcher=""
        className="left-auto translate-x-0 translate-y-0 gap-0 overflow-hidden p-0"
        style={{
          top: (rect?.bottom ?? 48) + 4,
          right: Math.max(8, window.innerWidth - (rect?.right ?? window.innerWidth - 16)),
        }}
        onCloseAutoFocus={returnFocus}
        // 다른 곳을 눌러 닫았으면 포커스를 "+"로 끌어오지 않는다
        onPointerDownOutside={() => {
          moved.current = true;
        }}
      >
        <DialogTitle className="sr-only">{title}</DialogTitle>
        <LauncherBody close={close} />
      </DialogContent>
    </Dialog>
  );
}
