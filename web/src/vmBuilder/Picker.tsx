// 고르기 창(VM 만들기 — 가운데 구성도에서 눌러 고름): 칸을 누르면 그 칸에 붙어 뜨는 창(넓은 화면은 팝오버, 640px 밑은 아래
// 서랍)이 열린다. 창은 대화상자(`role=dialog`, 제목)이고 안의 목록은 리스트박스다 — ↑·↓·Home·End로 옮기고 Enter·Space로
// 고르며, 길면 위에 찾기 칸(↓로 목록, Enter로 첫 항목)이 있다. 고르면 창이 닫히고 바뀐 칸이 잠깐 밝아진다(`BuilderApi.choose`).
import { Check, X } from "lucide-react";
import {
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { Popover } from "radix-ui";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import { useDismissFocus } from "@/components/ui/dismiss";
import { cn } from "@/lib/utils";
import { useBuilder } from "@/vmBuilder/context";

/** 휴대폰 폭(고르기 창이 아래 서랍이 됨) */
const PHONE = "(max-width: 639px)";

function usePhone(): boolean {
  const [phone, setPhone] = useState(() => window.matchMedia(PHONE).matches);
  useEffect(() => {
    const media = window.matchMedia(PHONE);
    const change = () => setPhone(media.matches);
    media.addEventListener("change", change);
    return () => media.removeEventListener("change", change);
  }, []);
  return phone;
}

/** 열 때 초점: 창 안의 `data-autofocus`(찾기 칸·지금 항목·제목), 없으면 Radix 기본(첫 초점 갈 곳) */
function autoFocus(e: Event) {
  const el = (e.currentTarget as HTMLElement | null)?.querySelector<HTMLElement>(
    "[data-autofocus]",
  );
  if (el) {
    e.preventDefault();
    el.focus();
  }
}

/**
 * 칸 하나의 고르기 창. `trigger`(단추 하나)를 누르면 열리고 열림은 `BuilderApi.selected === id`다(한 번에 하나).
 * `titleId`는 제목의 id(OS 고르기처럼 밖에서 초점을 주는 제목).
 */
export function Picker({
  id,
  title,
  trigger,
  children,
  wide = false,
  titleId,
  focusTitle = false,
}: {
  id: string;
  title: string;
  trigger: ReactElement;
  children: ReactNode;
  wide?: boolean;
  titleId?: string;
  /** 열 때 제목에 초점(설명을 먼저 읽게 — OS 고르기) */
  focusTitle?: boolean;
}) {
  const { t } = useTranslation();
  const b = useBuilder();
  const phone = usePhone();
  const auto = useId();
  const heading = titleId ?? auto;
  const open = b.selected === id;
  // 바깥을 눌러 닫으면 단추에 초점 테를 돌려 두지 않는다(`ui/popover`와 같음 — 그 조각을 가져오면 첫 화면 묶음이 나뉜다).
  const dismiss = useDismissFocus({});
  const set = (o: boolean) => {
    if (o) {
      b.select(id);
    } else if (b.selected === id) {
      b.select(null);
    }
  };
  if (phone) {
    return (
      <Sheet open={open} onOpenChange={set}>
        <SheetTrigger asChild>{trigger}</SheetTrigger>
        <SheetContent
          side="bottom"
          className="vb-sheet"
          aria-describedby={undefined}
          onOpenAutoFocus={autoFocus}
        >
          <SheetTitle
            tabIndex={-1}
            data-autofocus={focusTitle ? "" : undefined}
            className="pr-8 outline-none"
          >
            {title}
          </SheetTitle>
          {children}
        </SheetContent>
      </Sheet>
    );
  }
  return (
    <Popover.Root open={open} onOpenChange={set}>
      <Popover.Trigger asChild>{trigger}</Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          align="start"
          sideOffset={6}
          collisionPadding={12}
          aria-labelledby={heading}
          className={cn("vb-pop", wide && "vb-pop-wide")}
          onOpenAutoFocus={autoFocus}
          {...dismiss}
        >
          <div className="flex items-center justify-between gap-2">
            <h2
              id={heading}
              tabIndex={-1}
              data-autofocus={focusTitle ? "" : undefined}
              className="text-sm font-semibold outline-none"
            >
              {title}
            </h2>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("vmBuilder.pick.close")}
              onClick={() => set(false)}
            >
              <X />
            </Button>
          </div>
          {children}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** 고를 것 하나 */
export interface Choice {
  id: string;
  label: string;
  /** 작은 회색 정보(남은 용량 등) */
  detail?: string;
  /** 고를 수는 있으나 알릴 것(노란 글) */
  warn?: string;
  /** 고를 수 없는 까닭(흐리게, 고르지 않음) */
  reason?: string;
  /** 지금 값 */
  current?: boolean;
  /** 묶음 제목(같은 묶음은 이어서) */
  group?: string;
  onChoose(): void;
}

/** 이보다 많으면 찾기 칸을 보인다. */
const SEARCH_MIN = 7;

/**
 * 고를 것 목록(리스트박스). 지금 값은 ✓과 `aria-selected`. 막힌 것도 보이고(까닭과 함께 — 숨기면 "왜 없지?") 고르지
 * 않는다. `focus`면 창을 열 때 초점을 받는다(찾기 칸이 있으면 그것, 없으면 지금 값이나 첫 항목).
 */
export function ChoiceList({
  label,
  choices,
  empty,
  focus = true,
}: {
  label: string;
  choices: readonly Choice[];
  empty?: string;
  focus?: boolean;
}) {
  const { t } = useTranslation();
  const base = useId();
  const [q, setQ] = useState("");
  const list = useRef<HTMLDivElement>(null);
  const search = choices.length >= SEARCH_MIN;
  const needle = q.trim().toLowerCase();
  const shown = needle
    ? choices.filter((c) => `${c.label} ${c.detail ?? ""}`.toLowerCase().includes(needle))
    : choices;
  const first = shown.find((c) => c.current && !c.reason) ?? shown.find((c) => !c.reason);
  const [active, setActive] = useState<string | null>(null);
  const current = shown.some((c) => c.id === active) ? active : (first?.id ?? shown[0]?.id);
  const optionId = (c: Choice) => `${base}-${c.id.replace(/[^\w-]/g, "_")}`;
  const options = () => [...(list.current?.querySelectorAll<HTMLElement>("[role=option]") ?? [])];
  const pick = (c: Choice) => {
    if (!c.reason) {
      c.onChoose();
    }
  };
  const keys = (e: KeyboardEvent<HTMLDivElement>) => {
    const all = options();
    const at = all.indexOf(document.activeElement as HTMLElement);
    const to =
      e.key === "ArrowDown"
        ? at + 1
        : e.key === "ArrowUp"
          ? at - 1
          : e.key === "Home"
            ? 0
            : e.key === "End"
              ? all.length - 1
              : null;
    if (to !== null) {
      e.preventDefault();
      if (to < 0 && search) {
        document.getElementById(`${base}-q`)?.focus();
      } else {
        all[Math.max(0, Math.min(all.length - 1, to))]?.focus();
      }
    } else if ((e.key === "Enter" || e.key === " ") && at !== -1) {
      e.preventDefault();
      const c = shown.find((x) => optionId(x) === all[at]!.id);
      if (c) {
        pick(c);
      }
    }
  };
  // 묶음별로(차례를 지킴)
  const groups: { name: string | undefined; items: Choice[] }[] = [];
  for (const c of shown) {
    const last = groups.at(-1);
    if (last && last.name === c.group) {
      last.items.push(c);
    } else {
      groups.push({ name: c.group, items: [c] });
    }
  }
  const option = (c: Choice) => (
    <div
      key={c.id}
      id={optionId(c)}
      role="option"
      aria-selected={c.current === true}
      aria-disabled={c.reason ? true : undefined}
      tabIndex={c.id === current ? 0 : -1}
      data-autofocus={focus && !search && c.id === current ? "" : undefined}
      onFocus={() => setActive(c.id)}
      onClick={() => pick(c)}
      className="vb-opt"
    >
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate font-medium">{c.label}</span>
        {(c.reason ?? c.warn ?? c.detail) && (
          <span className="vb-opt-detail" data-level={c.reason || c.warn ? "warn" : undefined}>
            {c.reason ?? c.warn ?? c.detail}
          </span>
        )}
      </span>
      {c.current && <Check aria-hidden className="size-4 shrink-0 text-brand" />}
    </div>
  );
  return (
    <div className="flex min-w-0 flex-col gap-2">
      {search && (
        <Input
          id={`${base}-q`}
          type="search"
          value={q}
          aria-label={t("vmBuilder.pick.search", { what: label })}
          placeholder={t("vmBuilder.pick.search", { what: label })}
          aria-controls={`${base}-list`}
          data-autofocus={focus ? "" : undefined}
          autoComplete="off"
          onChange={(e) => setQ(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") {
              e.preventDefault();
              options()[0]?.focus();
            } else if (e.key === "Enter") {
              e.preventDefault();
              const c = shown.find((x) => !x.reason);
              if (c) {
                pick(c);
              }
            }
          }}
        />
      )}
      {shown.length === 0 ? (
        <p className="px-1 text-xs text-muted-foreground">
          {needle ? t("vmBuilder.pick.noMatch") : (empty ?? t("vmBuilder.pick.none"))}
        </p>
      ) : (
        <div
          ref={list}
          id={`${base}-list`}
          role="listbox"
          aria-label={label}
          className="vb-list"
          onKeyDown={keys}
        >
          {groups.map((g, i) =>
            g.name ? (
              <div key={i} role="group" aria-labelledby={`${base}-g${i}`}>
                <div id={`${base}-g${i}`} role="presentation" className="vb-opt-group">
                  {g.name}
                </div>
                {g.items.map(option)}
              </div>
            ) : (
              g.items.map(option)
            ),
          )}
        </div>
      )}
    </div>
  );
}
