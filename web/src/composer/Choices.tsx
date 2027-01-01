// 고르기 창의 내용 꼴(만들기 개편 설계 §4.3): 목록 `ChoiceList`(VM 빌더에서 옮김)·카드 `ChoiceCards`·작은 폼 `PickerForm`·여럿
// `MultiPick`. 목록은 리스트박스 — ↑·↓·Home·End로 옮기고 Enter·Space로 고르며, 글자를
// 치면 그 글자로 시작하는 항목으로 간다. 길면 위에 찾기 칸(↓로 목록, Enter로 첫 항목, 목록에서 `/`로 돌아옴)이 있다. 못 고르는
// 것도 까닭과 함께 흐리게 보인다(숨기면 "왜 없지?").
import { Check } from "lucide-react";
import { type KeyboardEvent, type ReactNode, type RefObject, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { ComposerStyle } from "@/composer/style";
import { cn } from "@/lib/utils";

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

/** 글자 먼저 치기: 이 시간 안에 친 글자는 이어 붙여 찾는다. */
const TYPEAHEAD_MS = 600;

/**
 * 리스트박스의 키(목록 `list` 안 `[role=option]`): ↑↓·Home/End(`grid`면 ←→도), Enter·Space는 `pick`, 글자는 그 글자로 시작하는
 * 다음 항목(`labelOf`), `/`는 `search`(찾기 칸)로.
 */
function useOptionKeys({
  list,
  pick,
  search,
  grid = false,
}: {
  list: RefObject<HTMLElement | null>;
  /** 초점 있는 항목(요소 id)을 고른다. */
  pick(id: string): void;
  /** 찾기 칸 id(있을 때만) */
  search?: string;
  grid?: boolean;
}) {
  const typed = useRef({ text: "", at: 0 });
  return (e: KeyboardEvent<HTMLElement>) => {
    const all = [...(list.current?.querySelectorAll<HTMLElement>("[role=option]") ?? [])];
    const at = all.indexOf(document.activeElement as HTMLElement);
    const back = e.key === "ArrowUp" || (grid && e.key === "ArrowLeft");
    const next = e.key === "ArrowDown" || (grid && e.key === "ArrowRight");
    const to = next
      ? at + 1
      : back
        ? at - 1
        : e.key === "Home"
          ? 0
          : e.key === "End"
            ? all.length - 1
            : null;
    if (to !== null) {
      e.preventDefault();
      typed.current.text = "";
      if (to < 0 && search) {
        document.getElementById(search)?.focus();
      } else {
        all[Math.max(0, Math.min(all.length - 1, to))]?.focus();
      }
    } else if ((e.key === "Enter" || e.key === " ") && at !== -1) {
      e.preventDefault();
      pick(all[at]!.id);
    } else if (e.key === "/" && search) {
      e.preventDefault();
      document.getElementById(search)?.focus();
    } else if (e.key.length === 1 && !e.metaKey && !e.ctrlKey && !e.altKey) {
      const now = Date.now();
      const text = (now - typed.current.at < TYPEAHEAD_MS ? typed.current.text : "") + e.key;
      typed.current = { text, at: now };
      // 같은 글자를 거듭 치면 그 글자로 시작하는 다음 것으로(지금 항목 다음부터 한 바퀴)
      const same = [...text].every((c) => c === text[0]);
      const needle = (same ? text[0]! : text).toLowerCase();
      const from = same ? at + 1 : Math.max(at, 0);
      const order = [...all.slice(from), ...all.slice(0, from)];
      const hit = order.find((el) =>
        (el.dataset.label ?? el.textContent ?? "").toLowerCase().startsWith(needle),
      );
      if (hit) {
        e.preventDefault();
        hit.focus();
      }
    }
  };
}

/** 찾기 칸(목록 위 — ↓로 목록 첫 항목, Enter로 첫 고를 수 있는 것) */
function SearchBox({
  id,
  label,
  value,
  onChange,
  controls,
  focus,
  onDown,
  onEnter,
}: {
  id: string;
  label: string;
  value: string;
  onChange(v: string): void;
  controls: string;
  focus: boolean;
  onDown(): void;
  onEnter(): void;
}) {
  const { t } = useTranslation();
  return (
    <Input
      id={id}
      type="search"
      value={value}
      aria-label={t("composer.pick.search", { what: label })}
      placeholder={t("composer.pick.search", { what: label })}
      aria-controls={controls}
      data-autofocus={focus ? "" : undefined}
      autoComplete="off"
      onChange={(e) => onChange(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          onDown();
        } else if (e.key === "Enter") {
          e.preventDefault();
          onEnter();
        }
      }}
    />
  );
}

/** 찾기 칸·찾은 것(공통) */
function useFilter<C extends { label: string; detail?: string }>(
  choices: readonly C[],
  more: (c: C) => string = () => "",
) {
  const [q, setQ] = useState("");
  const needle = q.trim().toLowerCase();
  const shown = needle
    ? choices.filter((c) =>
        `${c.label} ${c.detail ?? ""} ${more(c)}`.toLowerCase().includes(needle),
      )
    : choices;
  return { q, setQ, needle, shown };
}

/**
 * 고를 것 목록(리스트박스). 지금 값은 ✓과 `aria-selected`. 막힌 것도 보이고(까닭과 함께) 고르지 않는다. `focus`면 창을 열 때
 * 초점을 받는다(찾기 칸이 있으면 그것, 없으면 지금 값이나 첫 항목).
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
  const list = useRef<HTMLDivElement>(null);
  const search = choices.length >= SEARCH_MIN;
  const { q, setQ, needle, shown } = useFilter(choices);
  const first = shown.find((c) => c.current && !c.reason) ?? shown.find((c) => !c.reason);
  const [active, setActive] = useState<string | null>(null);
  const current = shown.some((c) => c.id === active) ? active : (first?.id ?? shown[0]?.id);
  const optionId = (c: Choice) => `${base}-${c.id.replace(/[^\w-]/g, "_")}`;
  const pick = (c: Choice) => {
    if (!c.reason) {
      c.onChoose();
    }
  };
  const keys = useOptionKeys({
    list,
    search: search ? `${base}-q` : undefined,
    pick: (id) => {
      const c = shown.find((x) => optionId(x) === id);
      if (c) {
        pick(c);
      }
    },
  });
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
      data-label={c.label}
      onFocus={() => setActive(c.id)}
      onClick={() => pick(c)}
      className="cx-opt"
    >
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate font-medium">{c.label}</span>
        {(c.reason ?? c.warn ?? c.detail) && (
          <span className="cx-opt-detail" data-level={c.reason || c.warn ? "warn" : undefined}>
            {c.reason ?? c.warn ?? c.detail}
          </span>
        )}
      </span>
      {c.current && <Check aria-hidden className="size-4 shrink-0 text-brand" />}
    </div>
  );
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <ComposerStyle />
      {search && (
        <SearchBox
          id={`${base}-q`}
          label={label}
          value={q}
          onChange={setQ}
          controls={`${base}-list`}
          focus={focus}
          onDown={() => list.current?.querySelector<HTMLElement>("[role=option]")?.focus()}
          onEnter={() => {
            const c = shown.find((x) => !x.reason);
            if (c) {
              pick(c);
            }
          }}
        />
      )}
      {shown.length === 0 ? (
        <p className="px-1 text-xs text-muted-foreground">
          {needle ? t("composer.pick.noMatch") : (empty ?? t("composer.pick.none"))}
        </p>
      ) : (
        <div
          ref={list}
          id={`${base}-list`}
          role="listbox"
          aria-label={label}
          className="cx-list"
          onKeyDown={keys}
        >
          {groups.map((g, i) =>
            g.name ? (
              <div key={i} role="group" aria-labelledby={`${base}-g${i}`}>
                <div id={`${base}-g${i}`} role="presentation" className="cx-opt-group">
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

/** 카드 하나(뜻이 큰 고르기 — 종류) */
export interface CardChoice {
  id: string;
  label: string;
  /** 한 줄 설명 */
  description?: string;
  /** "이럴 때" */
  when?: string;
  icon?: ReactNode;
  /** 카드 위 그림(풀 종류의 도식 — 계획 116) */
  picture?: ReactNode;
  current?: boolean;
  reason?: string;
  onChoose(): void;
}

/**
 * 카드 고르기(설계 §4.3 꼴 2): 풀 종류·네트워크 종류처럼 뜻이 큰 것 — 그림·한 줄 설명·"이럴 때". 리스트박스(카드 격자)이고
 * 키는 목록과 같다(←→도).
 */
export function ChoiceCards({
  label,
  choices,
  focus = true,
}: {
  label: string;
  choices: readonly CardChoice[];
  focus?: boolean;
}) {
  const base = useId();
  const list = useRef<HTMLDivElement>(null);
  const first = choices.find((c) => c.current && !c.reason) ?? choices.find((c) => !c.reason);
  const [active, setActive] = useState<string | null>(null);
  const current = choices.some((c) => c.id === active) ? active : first?.id;
  const optionId = (c: CardChoice) => `${base}-${c.id.replace(/[^\w-]/g, "_")}`;
  const pick = (c: CardChoice) => {
    if (!c.reason) {
      c.onChoose();
    }
  };
  const keys = useOptionKeys({
    list,
    grid: true,
    pick: (id) => {
      const c = choices.find((x) => optionId(x) === id);
      if (c) {
        pick(c);
      }
    },
  });
  return (
    <>
      <ComposerStyle />
      <div
        ref={list}
        role="listbox"
        aria-label={label}
        // 그림 속 글이 읽히게 그림이 있는 카드는 넓게 둔다.
        className={cn("cx-cards", choices.some((c) => c.picture) && "cx-cards-pic")}
        onKeyDown={keys}
      >
        {choices.map((c) => (
          <div
            key={c.id}
            id={optionId(c)}
            role="option"
            aria-selected={c.current === true}
            aria-disabled={c.reason ? true : undefined}
            tabIndex={c.id === current ? 0 : -1}
            data-autofocus={focus && c.id === current ? "" : undefined}
            data-label={c.label}
            onFocus={() => setActive(c.id)}
            onClick={() => pick(c)}
            className="cx-card"
          >
            {/* 그림은 꾸밈 — 이름은 종류 이름과 설명이 맡는다 */}
            {c.picture && <span aria-hidden>{c.picture}</span>}
            <span className="flex items-center gap-2 font-medium">
              {c.icon}
              <span className="min-w-0 flex-1 truncate">{c.label}</span>
              {c.current && <Check aria-hidden className="size-4 shrink-0 text-brand" />}
            </span>
            {c.description && <span className="cx-opt-detail">{c.description}</span>}
            {(c.reason ?? c.when) && (
              <span
                className={cn("cx-opt-detail", !c.reason && "italic")}
                data-level={c.reason ? "warn" : undefined}
              >
                {c.reason ?? c.when}
              </span>
            )}
          </div>
        ))}
      </div>
    </>
  );
}

/** 여럿 고르기의 하나 */
export interface MultiItem {
  id: string;
  label: string;
  detail?: string;
}

/**
 * 여럿 고르기(설계 §4.3 꼴 4): VM·노드·멤버 — 고른 것은 위에 칩(빼기 단추), 아래는 찾기 + 여럿 고르는 리스트박스(Enter·Space로
 * 넣고 빼기 — 창은 닫히지 않음). `all`을 주면 "모두" 스위치(켜면 목록 대신 모두).
 */
export function MultiPick({
  label,
  items,
  value,
  onChange,
  all,
  onAll,
  focus = true,
}: {
  label: string;
  items: readonly MultiItem[];
  value: readonly string[];
  onChange(next: string[]): void;
  all?: boolean;
  onAll?(on: boolean): void;
  focus?: boolean;
}) {
  const { t } = useTranslation();
  const base = useId();
  const list = useRef<HTMLDivElement>(null);
  const search = items.length >= SEARCH_MIN;
  const { q, setQ, needle, shown } = useFilter(items);
  const [active, setActive] = useState<string | null>(null);
  const current = shown.some((c) => c.id === active) ? active : shown[0]?.id;
  const optionId = (c: MultiItem) => `${base}-${c.id.replace(/[^\w-]/g, "_")}`;
  const chosen = new Set(value);
  const toggle = (id: string) =>
    onChange(chosen.has(id) ? value.filter((x) => x !== id) : [...value, id]);
  const keys = useOptionKeys({
    list,
    search: search ? `${base}-q` : undefined,
    pick: (el) => {
      const c = shown.find((x) => optionId(x) === el);
      if (c) {
        toggle(c.id);
      }
    },
  });
  const nameOf = (id: string) => items.find((x) => x.id === id)?.label ?? id;
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <ComposerStyle />
      {onAll && (
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            role="switch"
            checked={all === true}
            onChange={(e) => onAll(e.target.checked)}
          />
          {t("composer.pick.all")}
        </label>
      )}
      {!all && (
        <>
          {value.length > 0 && (
            <ul
              aria-label={t("composer.pick.chosen", { count: value.length })}
              className="flex flex-wrap gap-1"
            >
              {value.map((id) => (
                <li key={id} className="cx-tag">
                  {nameOf(id)}
                  <button
                    type="button"
                    aria-label={t("composer.pick.remove", { name: nameOf(id) })}
                    onClick={() => toggle(id)}
                  >
                    ×
                  </button>
                </li>
              ))}
            </ul>
          )}
          {search && (
            <SearchBox
              id={`${base}-q`}
              label={label}
              value={q}
              onChange={setQ}
              controls={`${base}-list`}
              focus={focus}
              onDown={() => list.current?.querySelector<HTMLElement>("[role=option]")?.focus()}
              onEnter={() => shown[0] && toggle(shown[0].id)}
            />
          )}
          {shown.length === 0 ? (
            <p className="px-1 text-xs text-muted-foreground">
              {needle ? t("composer.pick.noMatch") : t("composer.pick.none")}
            </p>
          ) : (
            <div
              ref={list}
              id={`${base}-list`}
              role="listbox"
              aria-label={label}
              aria-multiselectable
              className="cx-list"
              onKeyDown={keys}
            >
              {shown.map((c) => (
                <div
                  key={c.id}
                  id={optionId(c)}
                  role="option"
                  aria-selected={chosen.has(c.id)}
                  tabIndex={c.id === current ? 0 : -1}
                  data-autofocus={focus && !search && c.id === current ? "" : undefined}
                  data-label={c.label}
                  onFocus={() => setActive(c.id)}
                  onClick={() => toggle(c.id)}
                  className="cx-opt"
                >
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className="truncate font-medium">{c.label}</span>
                    {c.detail && <span className="cx-opt-detail">{c.detail}</span>}
                  </span>
                  {chosen.has(c.id) && <Check aria-hidden className="size-4 shrink-0 text-brand" />}
                </div>
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}

/**
 * 작은 폼(설계 §4.3 꼴 3): 칸 1~4개(이름, CIDR + 게이트웨이, 시각). Enter·"적용"이 `onApply`(값은 부르는 쪽이 창 안에 들고 있다가
 * 적용 때 넣는다 — Esc로 닫으면 버려짐). 칸 검사는 부르는 쪽이 칸마다(`Field`).
 */
export function PickerForm({
  children,
  onApply,
  applyLabel,
}: {
  children: ReactNode;
  onApply(): void;
  applyLabel?: string;
}) {
  const { t } = useTranslation();
  return (
    <form
      data-autofocus-first=""
      className="flex flex-col gap-3"
      onSubmit={(e) => {
        e.preventDefault();
        onApply();
      }}
    >
      {children}
      <Button type="submit" size="sm" className="self-end">
        {applyLabel ?? t("composer.pick.apply")}
      </Button>
    </form>
  );
}
