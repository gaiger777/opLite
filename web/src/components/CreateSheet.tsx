import { cn } from "cn";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { focusBack } from "@/components/focusBack";
import {
  FORM_GRID,
  focusFirstInput,
  type FormProps,
  SetupBanner,
  useFormSubmit,
} from "@/components/FormDialog";
import { Section } from "@/components/Section";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";

/**
 * 만들기·고치기의 옆 서랍(계획 85 틀 T3-B): 폭은 `lg` 단계(화면을 따라 560~768px)·전체 높이, 머리(제목·한 줄 설명) + 스크롤하는 본문 + **아래 붙은 단추
 * 줄**(저장 단추가 칸을 덮지 않는다, 보내기 오류는 그 줄 바로 위 — 스크롤 밖). 칸이 5~12개이거나 구획이 2~3개인 폼에 쓴다 — props는 `FormDialog`와 같아 그릇만
 * 바꿔 끼울 수 있다(`className`은 서랍 상자에). 본문의 구획은 `Section level={3}`으로 나눈다. 휴대폰은 전체 폭이다.
 */
export function CreateSheet({
  title,
  description,
  submitLabel,
  destructive = false,
  submitDisabled = false,
  returnFocus,
  size,
  className,
  dirty,
  onClose,
  onSubmit,
  children,
}: FormProps) {
  const { t } = useTranslation();
  const { setup, busy, error, close, submit, track, guard, requestClose, discard } = useFormSubmit({
    onClose,
    onSubmit,
    dirty,
  });
  return (
    <Sheet open onOpenChange={(open) => !open && !busy && requestClose()}>
      <SheetContent
        data-slot="create-sheet"
        // 대화상자의 단계 이름을 그대로 받는다(그릇만 바꿔 끼울 수 있게): 기본은 폼 서랍(`lg`), 표·비교가 있으면 `xl`,
        // 편집기가 두 칸으로 펴지면 `full`(경보 조건 빌더 — 계획 85-6)
        size={size === "xl" || size === "full" ? size : "lg"}
        className={cn("gap-0", className)}
        {...(description ? {} : { "aria-describedby": undefined })}
        onCloseAutoFocus={(e) => focusBack(e, returnFocus)}
        onOpenAutoFocus={(e) => focusFirstInput(e)}
        // 끌어 놓기로 든 채 누른 Esc는 들기 취소(조건 빌더). 바뀐 폼을 Esc·바깥 누름·×로 닫으면 버릴지 묻는다(`requestClose`).
        onEscapeKeyDown={guard}
      >
        <form
          noValidate
          onSubmit={(e) => void submit(e)}
          {...track}
          className="flex min-h-0 flex-1 flex-col"
        >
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
            className="@container min-h-0 flex-1 overflow-y-auto px-5 py-4"
          >
            <fieldset disabled={busy} className={FORM_GRID}>
              {children}
            </fieldset>
          </div>
          {/* 보내기 오류는 스크롤 밖에(본문을 내려 둔 채 저장해도 보인다) */}
          {error && (
            <p
              role="alert"
              className="shrink-0 border-t bg-danger-soft px-5 py-2 text-sm text-danger-fg"
            >
              {error}
            </p>
          )}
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
        {discard}
      </SheetContent>
    </Sheet>
  );
}

/**
 * 서랍 폼의 구획 하나(제목·한 줄 설명 + 칸): 안의 단순한 칸(`Field`)은 서랍 본문이 44rem을 넘으면 두 줄로 나란히, 그 밖의 것
 * (묶음·체크·표)은 줄 전체 — 서랍 본문의 `@container`를 따른다. 칸은 이 구획의 바로 아래 자식으로 둔다.
 */
export function FormSection({
  title,
  description,
  actions,
  children,
}: {
  title: string;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <Section title={title} description={description} actions={actions} level={3}>
      <div className={FORM_GRID}>{children}</div>
    </Section>
  );
}
