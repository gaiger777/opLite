// 빠른 카드(만들기 개편 설계 §5): 작은 만들기의 틀. 목록 위 제자리에서 "만들기" 단추가 카드로 펼쳐지고, 칸 1~4개(첫 칸에 포커스)와
// 기본값이 채운 칸의 "자동" 칩 줄, Enter 한 번이면 만든다. 만든 뒤 카드는 새 기본값으로 비워져 다음 것을 기다린다("하나 더").
// Esc·닫기는 접기다 — 값은 카드에 남아 다시 펼치면 그대로다. "자세히…"는 같은 값을 들고 그 흐름의 서랍으로 넘긴다.
import { cn } from "cn";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";

/** "자동" 칩 하나: 기본값이 채운 칸. 누르면 그 칸(`field`)이 카드 안에 펼쳐진다. */
export interface QuickChip {
  id: string;
  label: string;
  /** 지금 값(보이는 글) */
  value: string;
  /** 왜 이 값인지(번역한 글). 사람이 고친 칸은 비운다 — 칩이 "자동"을 떼고 값만 보인다. */
  why?: string;
  field: ReactNode;
}

export interface QuickCreateProps<V extends object> {
  /** 카드 제목("새 볼륨") */
  title: string;
  /** 접힌 단추의 글("볼륨 만들기") */
  openLabel: string;
  /** 첫 값(똑똑한 기본값). 만든 뒤 다시 불러 새 값을 셈한다. */
  initial(): V;
  /** 보이는 칸들(1~4개). 첫 입력 칸이 포커스를 받는다. */
  fields(v: V, set: (patch: Partial<V>) => void): ReactNode;
  chips?(v: V, set: (patch: Partial<V>) => void): QuickChip[];
  /** 만들 수 없는 까닭(번역한 글). 있으면 Enter가 만들지 않고 까닭을 보인다. */
  problem?(v: V): string | null;
  /** 만든다. 입력 오류로 만들지 않았으면 false, 알릴 글이 있으면 그 글. 실패하면 던진다. */
  onCreate(v: V): Promise<boolean | string | void>;
  /** "자세히…": 같은 값을 들고 그 흐름의 서랍으로 */
  onMore?(v: V): void;
  /** 만들기 단추의 글(없으면 "만들기" — "복제"·"받기"처럼 그 흐름의 동사) */
  submitLabel?: string;
  /** 펼친 채로 시작(`?create=1`) */
  defaultOpen?: boolean;
  /**
   * 바깥이 펼침을 쥔다(목록 머리의 "만들기" 단추·동작 단추에 붙은 팝오버). 주면 접힌 카드는 아무것도 그리지 않고(값은 남음),
   * 펼쳐질 때 첫 칸에 초점, 접기·Esc는 `onOpenChange(false)` — 초점은 바깥이 연 단추로 돌린다.
   */
  open?: boolean;
  onOpenChange?(open: boolean): void;
  className?: string;
}

const FIRST_INPUT =
  "input:not([type=hidden]):not(:disabled), select:not(:disabled), textarea:not(:disabled)";

export function QuickCreate<V extends object>({
  title,
  openLabel,
  initial,
  fields,
  chips,
  problem,
  onCreate,
  onMore,
  submitLabel,
  defaultOpen = false,
  open: held,
  onOpenChange,
  className,
}: QuickCreateProps<V>) {
  const { t } = useTranslation();
  const titleId = useId();
  const [own, setOwn] = useState(defaultOpen);
  const open = held ?? own;
  const [values, setValues] = useState<V>(initial);
  const [shownChip, setShownChip] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState("");
  const inFlight = useRef(false);
  const form = useRef<HTMLFormElement>(null);
  const opener = useRef<HTMLButtonElement>(null);

  const set = (patch: Partial<V>) => {
    setValues((v) => ({ ...v, ...patch }));
    setError(null);
  };
  const focusFirst = () =>
    setTimeout(() => form.current?.querySelector<HTMLElement>(FIRST_INPUT)?.focus());
  const expand = () => {
    setOwn(true);
    focusFirst();
  };
  const collapse = () => {
    setError(null);
    if (held !== undefined) {
      onOpenChange?.(false);
      return;
    }
    setOwn(false);
    setTimeout(() => opener.current?.focus());
  };
  // 바깥이 펼치면 첫 칸으로
  useEffect(() => {
    if (held) {
      setTimeout(() => form.current?.querySelector<HTMLElement>(FIRST_INPUT)?.focus());
    }
  }, [held]);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    e.stopPropagation();
    if (inFlight.current) {
      return;
    }
    const why = problem?.(values) ?? null;
    if (why) {
      setError(why);
      return;
    }
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      const result = await onCreate(values);
      if (result !== false) {
        // 하나 더: 새 기본값으로 비우고 첫 칸으로
        setValues(initial());
        setShownChip(null);
        setSaid(typeof result === "string" ? result : t("composer.quick.created"));
        focusFirst();
      }
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }

  const announcer = (
    <p role="status" className="sr-only">
      {said}
    </p>
  );
  if (!open) {
    if (held !== undefined) {
      return announcer;
    }
    return (
      <>
        <Button ref={opener} className={className} onClick={expand}>
          {openLabel}
        </Button>
        {announcer}
      </>
    );
  }
  const chipList = chips?.(values, set) ?? [];
  const shown = chipList.find((c) => c.id === shownChip);
  return (
    <form
      ref={form}
      aria-labelledby={titleId}
      data-quick-create
      className={cn(
        "flex w-full flex-col gap-3 rounded-lg border bg-card p-3 shadow-xs",
        className,
      )}
      onSubmit={(e) => void submit(e)}
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.defaultPrevented) {
          e.preventDefault();
          collapse();
        }
      }}
    >
      <h2 id={titleId} className="text-sm font-medium">
        {title}
      </h2>
      <div className="flex flex-wrap items-start gap-2 [&>*]:min-w-40 [&>*]:flex-1">
        {fields(values, set)}
      </div>
      {chipList.length > 0 && (
        <ul className="flex flex-wrap gap-1.5" aria-label={t("composer.quick.autoList")}>
          {chipList.map((chip) => (
            <li key={chip.id}>
              <button
                type="button"
                aria-expanded={chip.id === shownChip}
                aria-label={t(chip.why ? "composer.quick.chipAuto" : "composer.quick.chip", {
                  label: chip.label,
                  value: chip.value,
                  why: chip.why,
                })}
                className={cn(
                  "inline-flex max-w-full items-center gap-1 rounded-full border px-2.5 py-0.5 text-xs hover:bg-accent",
                  chip.id === shownChip && "bg-accent",
                )}
                title={chip.why}
                onClick={() => setShownChip(chip.id === shownChip ? null : chip.id)}
              >
                <span className="text-muted-foreground">{chip.label}</span>
                <span className="truncate font-medium">{chip.value}</span>
                {chip.why && (
                  <span className="rounded bg-muted px-1 text-[0.7rem] text-muted-foreground">
                    {t("composer.quick.auto")}
                  </span>
                )}
              </button>
            </li>
          ))}
        </ul>
      )}
      {shown && (
        <div className="flex flex-wrap gap-2 [&>*]:min-w-40 [&>*]:flex-1">{shown.field}</div>
      )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-center justify-end gap-2">
        {onMore && (
          <Button type="button" variant="ghost" className="mr-auto" onClick={() => onMore(values)}>
            {t("composer.quick.more")}
          </Button>
        )}
        <Button type="button" variant="outline" onClick={collapse}>
          {t("composer.quick.close")}
        </Button>
        <Button type="submit" disabled={busy} aria-keyshortcuts="Enter">
          {submitLabel ?? t("composer.quick.create")}
          <span aria-hidden className="text-xs opacity-70">
            ↵
          </span>
        </Button>
      </div>
      {announcer}
    </form>
  );
}
