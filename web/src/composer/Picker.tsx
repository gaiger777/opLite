// 붙은 고르기 창(만들기 개편 설계 §4.3 — VM 빌더에서 옮김): 패널을 누르면 그 패널에 붙어 뜨는 창(넓은 화면은 팝오버, 640px
// 밑은 아래 서랍). 창은 대화상자(`role=dialog`, 제목)이고, 고르면 닫히며 초점은 누른 단추로 돌아온다. 한 번에 하나만 열린다
// (열림은 작성기가 쥠 — 창 안에서 또 창을 열지 않는다). 작성기 서랍 안에서는 팝오버를 서랍 몸에 붙여(`PickerContainer`) 서랍의
// 포커스 가둠 안에 둔다.
import { X } from "lucide-react";
import { createContext, type ReactElement, type ReactNode, useContext, useId } from "react";
import { useTranslation } from "react-i18next";
import { Popover } from "radix-ui";

import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import { useDismissFocus } from "@/components/ui/dismiss";
import { usePhone } from "@/composer/useNarrow";
import { cn } from "@/lib/utils";

/** 팝오버를 붙일 곳(작성기 서랍의 몸). 없으면 문서 몸 */
export const PickerContainer = createContext<HTMLElement | null>(null);

/**
 * 열 때 초점: 부른 쪽이 준 칸(`focus` — 첫 문제의 칸), 창 안의 `data-autofocus`(찾기 칸·지금 항목·제목), 작은 폼의 첫 칸, 없으면
 * Radix 기본(첫 초점 갈 곳)
 */
function autoFocus(focus: string | undefined) {
  return (e: Event) => {
    const box = e.currentTarget as HTMLElement | null;
    const el =
      (focus ? box?.querySelector<HTMLElement>(`#${CSS.escape(focus)}`) : null) ??
      box?.querySelector<HTMLElement>("[data-autofocus]") ??
      box?.querySelector<HTMLElement>("[data-autofocus-first] :is(input, select, textarea)");
    if (el) {
      e.preventDefault();
      el.focus();
    }
  };
}

/**
 * 고르기 창 하나. `trigger`(단추 하나)를 누르면 `onOpenChange(true)`. `titleId`는 제목의 id(밖에서 초점을 주는 제목),
 * `sheetClassName`은 아래 서랍 꼴에만 더하는 이름이다.
 */
export function Picker({
  open,
  onOpenChange,
  title,
  trigger,
  children,
  wide = false,
  titleId,
  focusTitle = false,
  focus,
  returnFocus = true,
  sheetClassName,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  title: string;
  trigger: ReactElement;
  children: ReactNode;
  wide?: boolean | "xl";
  titleId?: string;
  /** 열 때 제목에 초점(설명을 먼저 읽게) */
  focusTitle?: boolean;
  /** 열 때 초점을 줄 칸 id(첫 문제의 칸) */
  focus?: string;
  /** 닫을 때 초점을 단추로 돌린다(다른 창으로 옮겨 가며 닫을 때는 아님 — 돌린 초점이 새 창을 닫지 않게) */
  returnFocus?: boolean;
  sheetClassName?: string;
}) {
  const { t } = useTranslation();
  const phone = usePhone();
  const auto = useId();
  const container = useContext(PickerContainer);
  const heading = titleId ?? auto;
  // 바깥을 눌러 닫으면 단추에 초점 테를 돌려 두지 않는다(`ui/popover`와 같음 — 그 조각을 가져오면 첫 화면 묶음이 나뉜다).
  const keep = (e: Event) => {
    if (!returnFocus) {
      e.preventDefault();
    }
  };
  const dismiss = useDismissFocus({ onCloseAutoFocus: keep });
  if (phone) {
    return (
      <Sheet open={open} onOpenChange={onOpenChange}>
        <SheetTrigger asChild>{trigger}</SheetTrigger>
        <SheetContent
          side="bottom"
          className={cn("cx-sheet", sheetClassName)}
          aria-describedby={undefined}
          onOpenAutoFocus={autoFocus(focus)}
          onCloseAutoFocus={keep}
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
    <Popover.Root open={open} onOpenChange={onOpenChange}>
      <Popover.Trigger asChild>{trigger}</Popover.Trigger>
      {/* 아주 넓은 창(`wide="xl"` — VM·노드 표)은 화면 맨 위 가운데에 붙인다. 패널 단추에 붙이면 단추가 화면 가운데쯤일 때
          위아래 어느 쪽도 낮아(1280×720에서 표 두 줄) 창 높이를 화면만큼 쓰게 위에서 연다. */}
      {wide === "xl" && (
        <Popover.Anchor aria-hidden className="pointer-events-none fixed top-0 left-1/2 size-0" />
      )}
      <Popover.Portal container={container ?? undefined}>
        <Popover.Content
          align={wide === "xl" ? "center" : "start"}
          sideOffset={wide === "xl" ? 12 : 6}
          collisionPadding={12}
          aria-labelledby={heading}
          className={cn("cx-pop", wide === "xl" ? "cx-pop-xl" : wide && "cx-pop-wide")}
          onOpenAutoFocus={autoFocus(focus)}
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
              aria-label={t("composer.pick.close")}
              onClick={() => onOpenChange(false)}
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
