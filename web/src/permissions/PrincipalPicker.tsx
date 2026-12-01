import { cn } from "cn";
import { Search, User, Users, X } from "lucide-react";
import { useEffect, useId, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

import { ApiError, NetworkError } from "@/api/client";
import type { components } from "@/api/schema";
import { usePrincipalSearch } from "@/inventory/api";

export type PrincipalMatch = components["schemas"]["PrincipalMatch"];

/** 주체 아바타: 사용자는 원형, 그룹은 각진 브랜드 바탕(설계 §9) */
export function PrincipalAvatar({ type, name }: { type: string; name: string }) {
  const initials = name
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim()
    .split(/\s+/)
    .map((w) => [...w][0] ?? "")
    .join("")
    .slice(0, 2)
    .toUpperCase();
  return (
    <span
      aria-hidden
      className={cn(
        "flex size-7 shrink-0 items-center justify-center text-[11px] font-semibold",
        type === "group"
          ? "rounded-md bg-brand-soft text-brand-fg"
          : "rounded-full bg-muted text-muted-foreground",
      )}
    >
      {initials || "?"}
    </span>
  );
}

/** 찾기가 실패한 까닭을 사용자 말로: 권한(403 — 어디에도 권한을 줄 수 없음), 너무 짧음(400), 연결, 그 밖은 서버 글 */
function searchError(t: TFunction, err: unknown): string {
  if (err instanceof ApiError) {
    if (err.status === 403) {
      return t("inventory.grant.searchForbidden");
    }
    if (err.status === 400) {
      return t("inventory.grant.typeMore");
    }
    return t("inventory.grant.searchFailed", { message: err.message });
  }
  if (err instanceof NetworkError) {
    return t("inventory.grant.searchOffline");
  }
  return t("inventory.grant.searchFailed", { message: String(err) });
}

/**
 * 사용자·그룹 찾기(설계 §6.2 1 — 2자 이상, 그룹이 위, 위임자도 `GET /principals`로 찾는다). `multiple`이면 여러 명을
 * 칩으로 모으고, 아니면 고른 하나다. 입력은 `combobox`, 결과는 `listbox`(↑↓·Enter).
 */
export function PrincipalPicker({
  id,
  label,
  chosen,
  onChange,
  multiple = true,
  usersOnly = false,
}: {
  id: string;
  label: string;
  chosen: readonly PrincipalMatch[];
  onChange(next: PrincipalMatch[]): void;
  multiple?: boolean;
  usersOnly?: boolean;
}) {
  const { t } = useTranslation();
  const [text, setText] = useState("");
  const [q, setQ] = useState("");
  useEffect(() => {
    const timer = setTimeout(() => setQ(text), 200);
    return () => clearTimeout(timer);
  }, [text]);
  const found = usePrincipalSearch(q);
  const options = (found.data ?? []).filter(
    (p) => (!usersOnly || p.type === "user") && !chosen.some((c) => c.id === p.id),
  );
  const [active, setActive] = useState(0);
  const listId = useId();
  const short = [...text.trim()].length < 2;
  // 실패한 찾기는 "맞는 사람 없음"이 아니다(지난 결과가 남아 있어도 까닭을 보인다).
  const failed = found.isError && !found.isFetching;
  const open = !short && text.trim() === q.trim();

  const pick = (p: PrincipalMatch) => {
    onChange(multiple ? [...chosen, p] : [p]);
    setText("");
    setQ("");
    setActive(0);
  };

  return (
    <div className="flex flex-col gap-2">
      {chosen.length > 0 && (
        <ul className="flex flex-wrap gap-1.5" aria-label={t("inventory.grant.chosen")}>
          {chosen.map((p) => (
            <li
              key={p.id}
              className="flex items-center gap-1 rounded-full bg-brand-soft py-0.5 pr-1 pl-2 text-sm font-medium text-brand-fg"
            >
              {p.type === "group" ? (
                <Users className="size-3.5" aria-hidden />
              ) : (
                <User className="size-3.5" aria-hidden />
              )}
              {p.name}
              <button
                type="button"
                className="flex size-5 items-center justify-center rounded-full hover:bg-background/60"
                aria-label={t("inventory.grant.unchoose", { name: p.name })}
                onClick={() => onChange(chosen.filter((c) => c.id !== p.id))}
              >
                <X className="size-3" aria-hidden />
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="relative">
        <Search
          className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
          aria-hidden
        />
        <input
          id={id}
          role="combobox"
          aria-label={label}
          aria-expanded={open && options.length > 0}
          aria-controls={listId}
          aria-autocomplete="list"
          aria-activedescendant={open && options[active] ? `${listId}-${active}` : undefined}
          autoComplete="off"
          placeholder={t("inventory.grant.searchPlaceholder")}
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            setActive(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") {
              setActive((a) => Math.min(a + 1, options.length - 1));
            } else if (e.key === "ArrowUp") {
              setActive((a) => Math.max(a - 1, 0));
            } else if (e.key === "Enter" && open && options[active]) {
              pick(options[active]);
            } else {
              return;
            }
            e.preventDefault();
          }}
          className="h-(--control-h) w-full rounded-lg border border-input bg-transparent pr-2.5 pl-8 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30"
        />
      </div>
      <ul
        id={listId}
        role="listbox"
        aria-label={t("inventory.grant.results")}
        className={cn(
          "flex max-h-48 flex-col overflow-y-auto rounded-lg border",
          (!open || options.length === 0) && "hidden",
        )}
      >
        {open &&
          options.map((p, i) => (
            <li
              key={p.id}
              id={`${listId}-${i}`}
              role="option"
              aria-selected={i === active}
              className="flex cursor-pointer items-center gap-2 px-2.5 py-1.5 text-sm aria-selected:bg-muted"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => pick(p)}
            >
              <PrincipalAvatar type={p.type} name={p.name} />
              <span className="min-w-0 truncate font-medium">{p.name}</span>
              <span className="ml-auto shrink-0 text-xs text-muted-foreground">
                {p.type === "group"
                  ? [
                      t("inventory.grant.groupMembers", { count: p.members ?? 0 }),
                      p.external ? t("inventory.grant.external") : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")
                  : t("inventory.grant.localUser")}
              </span>
            </li>
          ))}
      </ul>
      <p
        className={cn("text-xs", failed ? "text-danger-fg" : "text-muted-foreground")}
        aria-live="polite"
      >
        {short
          ? t("inventory.grant.typeMore")
          : failed
            ? searchError(t, found.error)
            : open && options.length === 0 && !found.isFetching
              ? t("inventory.grant.noneFound")
              : ""}
      </p>
    </div>
  );
}
