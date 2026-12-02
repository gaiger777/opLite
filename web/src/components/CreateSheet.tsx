import { cn } from "cn";
import { useTranslation } from "react-i18next";

import { focusBack } from "@/components/focusBack";
import {
  focusFirstInput,
  type FormProps,
  SetupBanner,
  useFormSubmit,
} from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";

/**
 * 만들기·고치기의 옆 서랍(계획 85 틀 T3-B): 폭 560px·전체 높이, 머리(제목·한 줄 설명) + 스크롤하는 본문 + **아래 붙은 단추
 * 줄**(저장 단추가 칸을 덮지 않는다). 칸이 5~12개이거나 구획이 2~3개인 폼에 쓴다 — props는 `FormDialog`와 같아 그릇만
 * 바꿔 끼울 수 있다(`className`은 서랍 상자에). 본문의 구획은 `Section level={3}`으로 나눈다. 휴대폰은 전체 폭이다.
 */
export function CreateSheet({
  title,
  description,
  submitLabel,
  destructive = false,
  submitDisabled = false,
  returnFocus,
  className,
  onClose,
  onSubmit,
  children,
}: FormProps) {
  const { t } = useTranslation();
  const { setup, busy, error, close, submit } = useFormSubmit({ onClose, onSubmit });
  return (
    <Sheet open onOpenChange={(open) => !open && !busy && close()}>
      <SheetContent
        data-slot="create-sheet"
        className={cn("w-full gap-0 sm:max-w-[560px]", className)}
        {...(description ? {} : { "aria-describedby": undefined })}
        onCloseAutoFocus={(e) => focusBack(e, returnFocus)}
        onOpenAutoFocus={(e) => focusFirstInput(e)}
        // 끌어 놓기로 든 채 누른 Esc는 들기 취소다(조건 빌더) — 서랍을 닫지 않는다.
        onEscapeKeyDown={(e) => {
          if (document.documentElement.hasAttribute("data-dnd-held")) {
            e.preventDefault();
          }
        }}
      >
        <form noValidate onSubmit={(e) => void submit(e)} className="flex min-h-0 flex-1 flex-col">
          <div className="flex shrink-0 flex-col gap-1 border-b px-5 py-4 pr-12">
            {setup && <SetupBanner setup={setup} />}
            <SheetTitle className="text-base font-semibold">{title}</SheetTitle>
            {description && (
              <SheetDescription className="text-[13px]">{description}</SheetDescription>
            )}
          </div>
          <div
            data-slot="create-sheet-body"
            data-dnd-scroll=""
            className="min-h-0 flex-1 overflow-y-auto px-5 py-4"
          >
            {error && (
              <p role="alert" className="mb-4 text-sm text-destructive">
                {error}
              </p>
            )}
            <fieldset disabled={busy} className="flex min-w-0 flex-col gap-4">
              {children}
            </fieldset>
          </div>
          <div
            data-slot="create-sheet-footer"
            className="flex shrink-0 items-center justify-end gap-2 border-t bg-popover px-5 py-3"
          >
            <Button type="button" variant="outline" disabled={busy} onClick={close}>
              {t("common.cancel")}
            </Button>
            <Button
              type="submit"
              variant={destructive ? "destructive" : "default"}
              disabled={busy || submitDisabled}
            >
              {submitLabel}
            </Button>
          </div>
        </form>
      </SheetContent>
    </Sheet>
  );
}
