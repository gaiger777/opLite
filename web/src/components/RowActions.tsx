import { cn } from "cn";
import {
  Children,
  useCallback,
  useId,
  useMemo,
  useRef,
  type ReactNode,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";

import { ACTION_ICONS } from "@/components/icons";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";

/**
 * 행 동작이 연 대화상자·서랍이 닫힐 때 포커스를 돌려줄 단추를 기억한다(메뉴 항목은 닫히면 사라져 Radix가 돌려줄 곳이 없다).
 * - `from(el, open)`: `RowAction.onSelect(el)`·단추의 `onClick`에서 — 연 단추를 기억하고 연다.
 * - `ref`: `returnFocus`를 받는 그릇(`ConfirmDialog`·`FormDialog`·`CreateSheet`)에 준다.
 * - `back()`: `returnFocus`가 없는 서랍의 `onClose`에서 부른다(단추가 아직 화면에 있으면 그리로).
 */
export function useOpener(): {
  ref: RefObject<HTMLElement | null>;
  from(el: HTMLElement, open?: () => void): void;
  back(): void;
} {
  const ref = useRef<HTMLElement | null>(null);
  const from = useCallback((el: HTMLElement, open?: () => void) => {
    ref.current = el;
    open?.();
  }, []);
  const back = useCallback(() => {
    // 닫히는 그릇이 포커스를 놓은 뒤에
    setTimeout(() => {
      if (ref.current?.isConnected) {
        ref.current.focus();
      }
    });
  }, []);
  return useMemo(() => ({ ref, from, back }), [from, back]);
}

/** 행 동작 하나 */
export interface RowAction {
  id: string;
  label: string;
  /**
   * 고름. `opener`는 이 동작이 연 대화상자·서랍이 닫힐 때 포커스를 돌려줄 단추다(주 동작이면 그 단추, 메뉴 항목이면 ⋯ —
   * 메뉴 항목은 닫히면 사라진다).
   */
  onSelect(opener: HTMLElement): void;
  /** 지금 할 수 없는 까닭(보이는 글). 있으면 막되 키보드로 닿고 까닭을 읽어 준다. */
  reason?: string | null;
  /** 지우기처럼 되돌릴 수 없는 동작: 빨강, 메뉴 맨 아래 */
  destructive?: boolean;
}

/**
 * 목록 행의 동작(계획 85 틀 T1 규칙 3, 진단 C7): **이름 있는 주 동작 하나 + ⋯**. 나머지는 ⋯ 메뉴에, 지우기는 맨 아래
 * 빨강으로, 못 하는 동작은 흐리게 + 까닭(메뉴 항목 아래 글, 막힌 주 동작은 풍선). `items`에서 빈 값(권한 없음)은 건너뛰고, 보일 것이 없으면
 * 아무것도 그리지 않는다. `menu`는 뒤에 더할 `DropdownMenuItem`들(변경 기록·YAML — `useConfigMenu().items`)이다.
 * `DataTable`의 `actions: true` 열에 둔다(휴대폰 카드에서는 이름 줄 오른쪽).
 * `similar`를 주면(그 흐름이 "비슷하게 만들기"를 받을 때만 — 만들기 개편 설계 §7) ⋯ 메뉴 맨 위에 "비슷하게 만들기…"가 있다.
 */
export function RowActions({
  name,
  primary,
  items = [],
  menu,
  similar,
}: {
  /** 행 이름 — ⋯ 단추와 주 동작의 읽어 주기 이름에 넣는다("lan의 동작") */
  name: string;
  primary?: RowAction | null | false;
  items?: readonly (RowAction | null | false | undefined)[];
  menu?: ReactNode;
  /** "비슷하게 만들기…": 그 흐름의 `?create=1&from=<키>`로 간다 */
  similar?: ((opener: HTMLElement) => void) | null;
}) {
  const { t } = useTranslation();
  const reasonId = useId();
  const more = useRef<HTMLButtonElement>(null);
  const shown = [
    similar && { id: "similar", label: t("rowActions.similar"), onSelect: similar },
    ...items,
  ].filter((item): item is RowAction => !!item);
  const plain = shown.filter((item) => !item.destructive);
  const danger = shown.filter((item) => item.destructive);
  const More = ACTION_ICONS.more;
  const item = (action: RowAction) => (
    <DropdownMenuItem
      key={action.id}
      textValue={action.label}
      variant={action.destructive ? "destructive" : "default"}
      aria-disabled={action.reason ? true : undefined}
      aria-describedby={action.reason ? `${reasonId}-${action.id}` : undefined}
      // 까닭이 길면 이름을 조이지 않고 다음 줄로 내린다
      className={cn(action.reason && "flex-wrap opacity-60")}
      onSelect={(e) => {
        if (action.reason) {
          e.preventDefault();
          return;
        }
        action.onSelect(more.current!);
      }}
    >
      {action.label}
      {action.reason && (
        <span
          id={`${reasonId}-${action.id}`}
          aria-hidden
          className="basis-full text-xs text-muted-foreground"
        >
          {action.reason}
        </span>
      )}
    </DropdownMenuItem>
  );
  // 빈 `menu`(null·false·빈 배열)는 없는 것이다 — 항목 없는 ⋯를 그리지 않는다
  const extra = Children.toArray(menu).length > 0;
  const hasMenu = shown.length > 0 || extra;
  if (!primary && !hasMenu) {
    return null;
  }
  return (
    <span data-slot="row-actions" className="inline-flex items-center justify-end gap-1">
      {primary && !primary.reason && (
        <Button
          variant="outline"
          size="sm"
          aria-label={t("rowActions.named", { action: primary.label, name })}
          onClick={(e) => primary.onSelect(e.currentTarget)}
        >
          {primary.label}
        </Button>
      )}
      {primary && primary.reason && (
        // 막힌 주 동작: 탭 순서에 남고(aria-disabled) 올리거나 포커스하면 까닭이 풍선으로 보인다
        <TooltipProvider>
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                variant="outline"
                size="sm"
                aria-label={t("rowActions.named", { action: primary.label, name })}
                aria-disabled
                aria-describedby={`${reasonId}-primary`}
                className="opacity-50"
              >
                {primary.label}
              </Button>
            </TooltipTrigger>
            <TooltipContent>{primary.reason}</TooltipContent>
          </Tooltip>
          <span id={`${reasonId}-primary`} className="sr-only">
            {primary.reason}
          </span>
        </TooltipProvider>
      )}
      {hasMenu && (
        <DropdownMenu modal={false}>
          <DropdownMenuTrigger asChild>
            <Button
              ref={more}
              variant="ghost"
              size="icon-sm"
              aria-label={t("vms.actionsFor", { name })}
            >
              <More />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent
            align="end"
            className="max-w-72 min-w-44 [&>[role=separator]:first-child]:hidden"
          >
            {plain.map(item)}
            {menu}
            {danger.length > 0 && (plain.length > 0 || extra) && <DropdownMenuSeparator />}
            {danger.map(item)}
          </DropdownMenuContent>
        </DropdownMenu>
      )}
    </span>
  );
}
